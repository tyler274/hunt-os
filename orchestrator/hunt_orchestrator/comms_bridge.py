"""Sanctioned Gmail CLI + LinkedIn Messaging reply bridge with tamper-evident approval gates."""

from __future__ import annotations

import hashlib
import hmac
import json
import os
import re
import subprocess
import urllib.error
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from email.utils import parseaddr
from enum import Enum
from typing import Any, Protocol
from urllib.parse import urlparse

from hunt_orchestrator.events import (
    EventStreamEmitter,
    PauseReason,
    SafetyGateEnforcer,
    ToolCallEvent,
    ToolResultEvent,
    utc_now_iso,
)

# Keep local-parts and domain separated so structured matching is explicit and zero-PII clean.
LINKEDIN_BRIDGE_DOMAIN = "linkedin.com"
_LINKEDIN_INMAIL_LOCAL_PARTS: frozenset[str] = frozenset(
    {"inmail-hit-reply", "hit-reply"}
)
_LINKEDIN_CHAT_LOCAL_PARTS: frozenset[str] = frozenset(
    {"messages-noreply", "messaging-digest-noreply"}
)
_LINKEDIN_THREAD_URL_RE = re.compile(
    r"https://(?:www\.)?linkedin\.com/messaging/thread/[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=%-]+"
)

_GREENHOUSE_CONTEXT_RE = re.compile(
    r"(?:greenhouse|security\s+code|verification\s+code|paste\s+this\s+code)",
    re.IGNORECASE,
)
_GREENHOUSE_CODE_RE = re.compile(
    r"(?:(?:security|verification)\s+code(?:\s+is)?[:\s]+|paste\s+this\s+code[^A-Za-z0-9]{1,20}|code[:\s]+)([A-Za-z0-9]{8})\b",
    re.IGNORECASE,
)
_STANDALONE_8CHAR_RE = re.compile(r"\b(?=[A-Za-z0-9]{8}\b)(?=[A-Za-z0-9]*\d)(?=[A-Za-z0-9]*[A-Za-z])[A-Za-z0-9]{8}\b")
_COMPANY_HINT_RE = re.compile(
    r"(?:\bfrom\s+|\bat\s+|\bwith\s+)([A-Z][A-Za-z0-9&.\- ]{1,36}?)(?:\s+(?:via|on|about|regarding|team|recruiting)\b|[.,!?;:]|$)"
)


class CommsBridgeError(RuntimeError):
    """Base error raised by the HuntOS communications bridge."""


class LinkedInAuthMissingError(CommsBridgeError):
    """Raised when the sanctioned LinkedIn OAuth token is unavailable (fail closed)."""


class ChannelKind(str, Enum):
    """Normalized recruiter communication channel."""

    EMAIL = "email"
    LINKEDIN_INMAIL = "linkedin_inmail"
    LINKEDIN_CHAT = "linkedin_chat"


class SecretProvider(Protocol):
    """Runtime-only secret boundary (env or OS keychain; never reads repository files)."""

    def get_secret(self, key: str) -> str | None:
        ...


class EnvSecretProvider:
    """Resolves credentials and account selectors from runtime environment or keychain hook."""

    def __init__(
        self,
        environ: Mapping[str, str] | None = None,
        *,
        keychain_lookup: Callable[[str], str | None] | None = None,
    ) -> None:
        self._environ = environ if environ is not None else os.environ
        self._keychain_lookup = keychain_lookup

    def get_secret(self, key: str) -> str | None:
        if not key or not key.strip():
            return None
        val = self._environ.get(key)
        if val is not None and val.strip():
            return val.strip()
        if self._keychain_lookup is not None:
            from_keychain = self._keychain_lookup(key)
            if from_keychain is not None and from_keychain.strip():
                return from_keychain.strip()
        return None

    def agy_account(self, override: str | None = None) -> str | None:
        if override is not None and override.strip():
            return override.strip()
        return self.get_secret("AGY_ACCOUNT")


@dataclass(frozen=True)
class SecurityCodeMatch:
    """Extracted ATS 2FA / security verification code with freshness bounds."""

    code: str
    received_at_epoch: int

    def is_fresh(self, now_epoch: int, max_age_seconds: int = 600) -> bool:
        if max_age_seconds < 0:
            return False
        age = now_epoch - self.received_at_epoch
        return 0 <= age <= max_age_seconds


@dataclass(frozen=True)
class InboundMessage:
    """Normalized inbound recruiter or ATS message."""

    message_id: str
    channel: ChannelKind
    sender_address: str
    sender_display_label: str
    reply_to: str | None
    in_reply_to: str | None
    references: tuple[str, ...]
    subject: str
    body: str
    received_at_epoch: int
    company_hint: str | None = None
    is_linkedin_email_bridge: bool = False
    linkedin_thread_url: str | None = None


def extract_linkedin_thread_url(text: str) -> str | None:
    """Extract a LinkedIn messaging thread URL when present in message body text."""
    match = _LINKEDIN_THREAD_URL_RE.search(text or "")
    if not match:
        return None
    cleaned = match.group(0).rstrip(".,;:)>]\"'")
    return cleaned or None


def _split_email_address(raw_header: str) -> tuple[str, str]:
    display, addr = parseaddr(raw_header or "")
    cleaned_addr = addr.strip().lower()
    cleaned_display = display.strip() or cleaned_addr
    return cleaned_display, cleaned_addr


def _parse_references(raw_refs: str | Sequence[str] | None) -> tuple[str, ...]:
    if raw_refs is None:
        return ()
    if isinstance(raw_refs, str):
        parts = [tok.strip() for tok in raw_refs.split() if tok.strip()]
        return tuple(parts)
    return tuple(str(tok).strip() for tok in raw_refs if str(tok).strip())


def _extract_company_hint(subject: str, body: str, sender_address: str) -> str | None:
    for text in (subject, body):
        match = _COMPANY_HINT_RE.search(text)
        if match:
            candidate = match.group(1).strip()
            if candidate and candidate.lower() not in {"linkedin", "inmail", "message"}:
                return candidate

    _, _, domain = sender_address.partition("@")
    root = domain.split(".")[0] if domain else ""
    if root and root not in {"gmail", "outlook", "yahoo", "icloud", "linkedin", "example"}:
        return root
    return None


def normalize_inbound_email(
    *,
    message_id: str,
    from_header: str,
    subject: str,
    body: str,
    received_at_epoch: int,
    reply_to_header: str | None = None,
    in_reply_to: str | None = None,
    references: str | Sequence[str] | None = None,
) -> InboundMessage:
    """Normalize an inbound email header/body bundle, detecting LinkedIn email-reply bridges."""
    sender_display, sender_addr = _split_email_address(from_header)
    local_part, _, domain = sender_addr.partition("@")

    reply_to: str | None = None
    if reply_to_header:
        _, parsed_reply = _split_email_address(reply_to_header)
        reply_to = parsed_reply or None

    is_linkedin_bridge = False
    if domain == LINKEDIN_BRIDGE_DOMAIN and local_part in _LINKEDIN_INMAIL_LOCAL_PARTS:
        channel = ChannelKind.LINKEDIN_INMAIL
        is_linkedin_bridge = True
    elif domain == LINKEDIN_BRIDGE_DOMAIN and local_part in _LINKEDIN_CHAT_LOCAL_PARTS:
        channel = ChannelKind.LINKEDIN_CHAT
        is_linkedin_bridge = True
    else:
        channel = ChannelKind.EMAIL

    # Check Reply-To as well in case LinkedIn notification routed via another alias.
    if not is_linkedin_bridge and reply_to:
        rt_local, _, rt_domain = reply_to.partition("@")
        if rt_domain == LINKEDIN_BRIDGE_DOMAIN and rt_local in _LINKEDIN_INMAIL_LOCAL_PARTS:
            channel = ChannelKind.LINKEDIN_INMAIL
            is_linkedin_bridge = True

    refs = _parse_references(references)
    cleaned_in_reply_to = in_reply_to.strip() if in_reply_to and in_reply_to.strip() else None
    if is_linkedin_bridge and reply_to is None:
        reply_to = sender_addr or None

    company_hint = _extract_company_hint(subject, body, sender_addr)
    linkedin_thread_url = extract_linkedin_thread_url(body)

    return InboundMessage(
        message_id=message_id.strip(),
        channel=channel,
        sender_address=sender_addr,
        sender_display_label=sender_display,
        reply_to=reply_to,
        in_reply_to=cleaned_in_reply_to,
        references=refs,
        subject=subject.strip(),
        body=body,
        received_at_epoch=received_at_epoch,
        company_hint=company_hint,
        is_linkedin_email_bridge=is_linkedin_bridge,
        linkedin_thread_url=linkedin_thread_url,
    )


def build_reply_draft_from_inbound(
    inbound: InboundMessage,
    *,
    draft_id: str,
    body: str,
    company_slug: str | None = None,
    opportunity_id: str | None = None,
) -> ReplyDraft:
    """Create a properly threaded ``ReplyDraft`` targeting an inbound message."""
    recipient = inbound.reply_to or inbound.sender_address
    subject = inbound.subject if inbound.subject.lower().startswith("re:") else f"Re: {inbound.subject}"
    refs = list(inbound.references)
    if inbound.message_id and inbound.message_id not in refs:
        refs.append(inbound.message_id)
    return ReplyDraft(
        draft_id=draft_id,
        channel=inbound.channel,
        recipient=recipient,
        subject=subject,
        body=body,
        in_reply_to=inbound.message_id or inbound.in_reply_to,
        references=tuple(refs),
        thread_id=inbound.linkedin_thread_url,
        company_slug=company_slug,
        opportunity_id=opportunity_id,
    )


def extract_greenhouse_security_code(
    *,
    subject: str,
    body: str,
    received_at_epoch: int,
) -> SecurityCodeMatch | None:
    """Extract an 8-character alphanumeric Greenhouse application security code."""
    combined = f"{subject}\n{body}"
    if not _GREENHOUSE_CONTEXT_RE.search(combined):
        return None

    explicit = _GREENHOUSE_CODE_RE.search(combined)
    if explicit:
        return SecurityCodeMatch(code=explicit.group(1), received_at_epoch=received_at_epoch)

    standalone = _STANDALONE_8CHAR_RE.search(body)
    if standalone:
        return SecurityCodeMatch(code=standalone.group(0), received_at_epoch=received_at_epoch)
    return None


@dataclass(frozen=True)
class ReplyDraft:
    """Outbound reply draft bound to a channel and optional threading headers."""

    draft_id: str
    channel: ChannelKind
    recipient: str
    subject: str
    body: str
    in_reply_to: str | None = None
    references: tuple[str, ...] = ()
    thread_id: str | None = None
    company_slug: str | None = None
    opportunity_id: str | None = None

    def digest(self) -> str:
        """Return a tamper-evident SHA-256 hex digest of the exact outbound payload."""
        canonical = json.dumps(
            {
                "channel": self.channel.value,
                "recipient": self.recipient,
                "subject": self.subject,
                "body": self.body,
                "in_reply_to": self.in_reply_to,
                "references": list(self.references),
                "thread_id": self.thread_id,
            },
            sort_keys=True,
            separators=(",", ":"),
        )
        return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


@dataclass(frozen=True)
class ReplyApprovalToken:
    """Explicit human confirmation token bound to one exact ``ReplyDraft.digest()``."""

    approved: bool
    draft_digest: str
    approved_at: str
    approver_label: str = "human"

    @classmethod
    def approve_draft(
        cls,
        draft: ReplyDraft,
        *,
        approved_at: str | None = None,
        approver_label: str = "human",
    ) -> ReplyApprovalToken:
        return cls(
            approved=True,
            draft_digest=draft.digest(),
            approved_at=approved_at or utc_now_iso(),
            approver_label=approver_label,
        )


@dataclass(frozen=True)
class DispatchReceipt:
    """Immutable receipt returned after an approved outbound reply is dispatched."""

    adapter: str
    channel: ChannelKind
    external_message_id: str
    sent_at: str
    draft_digest: str


class OutboundReplyAdapter(Protocol):
    """Protocol implemented by sanctioned outbound reply adapters."""

    adapter_name: str

    def supports(self, channel: ChannelKind) -> bool:
        ...

    def create_draft(self, draft: ReplyDraft) -> dict[str, Any]:
        ...

    def send_approved(self, draft: ReplyDraft) -> DispatchReceipt:
        ...


CommandRunner = Callable[[Sequence[str], Mapping[str, str]], tuple[int, str, str]]


def _default_command_runner(
    cmd: Sequence[str],
    env: Mapping[str, str],
) -> tuple[int, str, str]:
    completed = subprocess.run(
        list(cmd),
        env=dict(env),
        capture_output=True,
        text=True,
        check=False,
    )
    return completed.returncode, completed.stdout, completed.stderr


class GmailCliReplyBridge:
    """Sanctioned local ``gmail`` CLI bridge supporting ``AGY_ACCOUNT`` and RFC threading.

    Handles both direct recruiter emails and LinkedIn email-reply bridge replies
    (preserving ``In-Reply-To`` and ``References`` headers).
    """

    adapter_name = "gmail_cli_reply_bridge"

    def __init__(
        self,
        *,
        secrets: EnvSecretProvider | None = None,
        account: str | None = None,
        gmail_bin: str = "gmail",
        runner: CommandRunner | None = None,
    ) -> None:
        self._secrets = secrets or EnvSecretProvider()
        self._account_override = account
        self._gmail_bin = gmail_bin
        self._runner = runner or _default_command_runner

    def supports(self, channel: ChannelKind) -> bool:
        return channel in (
            ChannelKind.EMAIL,
            ChannelKind.LINKEDIN_INMAIL,
            ChannelKind.LINKEDIN_CHAT,
        )

    def _build_env(self) -> dict[str, str]:
        env = os.environ.copy()
        account = self._secrets.agy_account(self._account_override)
        if account:
            env["AGY_ACCOUNT"] = account
        return env

    def _run_gmail(self, args: Sequence[str]) -> str:
        cmd = [self._gmail_bin, *args]
        rc, stdout, stderr = self._runner(cmd, self._build_env())
        if rc != 0:
            raise CommsBridgeError(
                f"gmail CLI exited with code {rc} on {args[:2]!r}: {stderr.strip()}"
            )
        return stdout

    def search(self, query: str, *, max_results: int = 20) -> str:
        """Run ``gmail readonly search`` for inbox reconciliation."""
        if not query.strip():
            raise CommsBridgeError("search query must not be empty")
        return self._run_gmail(
            ["readonly", "search", "--query", query, "--max-results", str(max_results)]
        )

    def _compose_cli_args(self, subcommand: str, draft: ReplyDraft) -> list[str]:
        args = [
            "mutate",
            subcommand,
            "--to",
            draft.recipient,
            "--subject",
            draft.subject,
            "--body",
            draft.body,
        ]
        if draft.in_reply_to:
            args.extend(["--in-reply-to", draft.in_reply_to])
        if draft.references:
            args.extend(["--references", " ".join(draft.references)])
        if draft.thread_id:
            args.extend(["--thread-id", draft.thread_id])
        return args

    def create_draft(self, draft: ReplyDraft) -> dict[str, Any]:
        """Create a Gmail draft without dispatching outbound mail."""
        stdout = self._run_gmail(self._compose_cli_args("create-draft", draft))
        return {
            "status": "draft_created",
            "adapter": self.adapter_name,
            "draft_id": draft.draft_id,
            "draft_digest": draft.digest(),
            "raw_output": stdout.strip(),
        }

    def send_approved(self, draft: ReplyDraft) -> DispatchReceipt:
        """Dispatch an already-approved reply via ``gmail mutate send``."""
        stdout = self._run_gmail(self._compose_cli_args("send", draft))
        external_id = stdout.strip() or f"gmail-{draft.draft_id}"
        try:
            parsed = json.loads(stdout)
            if isinstance(parsed, dict) and parsed.get("id"):
                external_id = str(parsed["id"])
        except json.JSONDecodeError:
            pass
        return DispatchReceipt(
            adapter=self.adapter_name,
            channel=draft.channel,
            external_message_id=external_id,
            sent_at=utc_now_iso(),
            draft_digest=draft.digest(),
        )


HttpPostFn = Callable[[str, Mapping[str, str], Mapping[str, Any]], tuple[int, dict[str, Any]]]


def _default_https_post(
    url: str,
    headers: Mapping[str, str],
    payload: Mapping[str, Any],
) -> tuple[int, dict[str, Any]]:
    body = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(url, data=body, headers=dict(headers), method="POST")
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            raw = resp.read().decode("utf-8")
            parsed = json.loads(raw) if raw.strip() else {}
            return int(resp.status), parsed if isinstance(parsed, dict) else {"raw": parsed}
    except urllib.error.HTTPError as exc:
        raise CommsBridgeError(f"LinkedIn API HTTP {exc.code}: {exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise CommsBridgeError(f"LinkedIn API transport error: {exc.reason}") from exc


class LinkedInMessagingApiAdapter:
    """Sanctioned HTTPS-only OAuth/partner LinkedIn Messaging REST client.

    Never scrapes pages or bypasses anti-bot protections. Fails closed when the
    OAuth token is absent and recommends falling back to ``GmailCliReplyBridge``.
    """

    adapter_name = "linkedin_messaging_api"

    def __init__(
        self,
        *,
        secrets: SecretProvider | None = None,
        token_env_key: str = "LINKEDIN_OAUTH_TOKEN",
        endpoint_url: str = "https://api.linkedin.com/v2/messages",
        http_post: HttpPostFn | None = None,
    ) -> None:
        parsed = urlparse(endpoint_url)
        if parsed.scheme != "https" or not parsed.netloc:
            raise CommsBridgeError(
                f"LinkedInMessagingApiAdapter requires an HTTPS endpoint URL; got {endpoint_url!r}"
            )
        self._secrets: SecretProvider = secrets or EnvSecretProvider()
        self._token_env_key = token_env_key
        self._endpoint_url = endpoint_url
        self._http_post = http_post or _default_https_post

    def supports(self, channel: ChannelKind) -> bool:
        return channel in (ChannelKind.LINKEDIN_INMAIL, ChannelKind.LINKEDIN_CHAT)

    def _require_oauth_token(self) -> str:
        token = self._secrets.get_secret(self._token_env_key)
        if not token:
            raise LinkedInAuthMissingError(
                f"Missing {self._token_env_key}; LinkedIn Messaging API cannot dispatch without "
                "sanctioned OAuth credentials. Fall back to GmailCliReplyBridge (email-reply bridge)."
            )
        return token

    def create_draft(self, draft: ReplyDraft) -> dict[str, Any]:
        """Stage a local draft record without invoking outbound LinkedIn APIs."""
        return {
            "status": "draft_staged",
            "adapter": self.adapter_name,
            "draft_id": draft.draft_id,
            "draft_digest": draft.digest(),
            "channel": draft.channel.value,
        }

    def send_approved(self, draft: ReplyDraft) -> DispatchReceipt:
        """Send an approved LinkedIn message via sanctioned OAuth REST API."""
        if not self.supports(draft.channel):
            raise CommsBridgeError(
                f"{self.adapter_name} does not support channel {draft.channel.value!r}"
            )
        token = self._require_oauth_token()
        headers = {
            "Authorization": f"Bearer {token}",
            "Content-Type": "application/json",
            "X-Restli-Protocol-Version": "2.0.0",
        }
        payload: dict[str, Any] = {
            "channel": draft.channel.value,
            "recipient": draft.recipient,
            "subject": draft.subject,
            "body": draft.body,
        }
        if draft.thread_id:
            payload["thread_id"] = draft.thread_id

        status, response = self._http_post(self._endpoint_url, headers, payload)
        if status < 200 or status >= 300:
            raise CommsBridgeError(f"LinkedIn Messaging API returned status {status}: {response}")

        external_id = str(response.get("id") or f"li-{draft.draft_id}")
        return DispatchReceipt(
            adapter=self.adapter_name,
            channel=draft.channel,
            external_message_id=external_id,
            sent_at=utc_now_iso(),
            draft_digest=draft.digest(),
        )


@dataclass
class GatedReplyDispatcher:
    """Enforces mandatory human confirmation and tamper-evident digest binding before send."""

    adapter: OutboundReplyAdapter
    role: str = "hunt_email_reconciliation"
    safety_gate: SafetyGateEnforcer = field(default_factory=SafetyGateEnforcer)

    def create_draft(
        self,
        draft: ReplyDraft,
        *,
        emitter: EventStreamEmitter | None = None,
    ) -> dict[str, Any]:
        """Create/stage a reply draft (zero outbound transmission)."""
        if not draft.recipient.strip() or not draft.body.strip():
            raise CommsBridgeError("ReplyDraft requires non-empty recipient and body")
        if emitter is not None:
            emitter.emit(
                ToolCallEvent(
                    role=self.role,
                    tool_name="create_reply_draft",
                    arguments_redacted={
                        "adapter": self.adapter.adapter_name,
                        "channel": draft.channel.value,
                        "draft_id": draft.draft_id,
                    },
                )
            )
        result = self.adapter.create_draft(draft)
        if emitter is not None:
            emitter.emit(
                ToolResultEvent(
                    role=self.role,
                    tool_name="create_reply_draft",
                    ok=True,
                    summary=f"draft={draft.draft_id} staged via {self.adapter.adapter_name}",
                )
            )
        return result

    def dispatch_reply(
        self,
        draft: ReplyDraft,
        approval_token: ReplyApprovalToken | None,
        *,
        emitter: EventStreamEmitter | None = None,
    ) -> DispatchReceipt:
        """Verify tamper-evident ``ReplyApprovalToken`` and dispatch, or halt fail-closed."""
        expected_digest = draft.digest()

        if approval_token is None or not approval_token.approved:
            self.safety_gate.halt(
                PauseReason.HUMAN_APPROVAL_REQUIRED,
                role=self.role,
                detail=(
                    f"Refused outbound dispatch for draft {draft.draft_id!r} via "
                    f"{self.adapter.adapter_name}: missing explicit human approval."
                ),
                action_required="Inspect the reply draft and issue a verified ReplyApprovalToken.",
                emitter=emitter,
            )

        if not approval_token.approved_at.strip() or not hmac.compare_digest(
            approval_token.draft_digest, expected_digest
        ):
            self.safety_gate.halt(
                PauseReason.HUMAN_APPROVAL_REQUIRED,
                role=self.role,
                detail=(
                    f"Refused outbound dispatch for draft {draft.draft_id!r}: approval token "
                    "digest does not match current draft contents (draft was modified after approval)."
                ),
                action_required="Re-review the modified draft and generate a fresh ReplyApprovalToken.",
                emitter=emitter,
            )

        if emitter is not None:
            emitter.emit(
                ToolCallEvent(
                    role=self.role,
                    tool_name="send_outbound_message",
                    arguments_redacted={
                        "adapter": self.adapter.adapter_name,
                        "channel": draft.channel.value,
                        "draft_id": draft.draft_id,
                        "draft_digest": expected_digest,
                    },
                )
            )

        receipt = self.adapter.send_approved(draft)
        if emitter is not None:
            emitter.emit(
                ToolResultEvent(
                    role=self.role,
                    tool_name="send_outbound_message",
                    ok=True,
                    summary=(
                        f"dispatched via {receipt.adapter} "
                        f"(external_id={receipt.external_message_id})"
                    ),
                )
            )
        return receipt
