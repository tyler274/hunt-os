"""Bitwarden CLI (`bw`) Credential Vault Provider for HuntOS Apply Orchestration.

Strict zero-secret-persistence contract:
- NEVER stores plaintext passwords, master passwords, or `BW_SESSION` tokens in SQLite,
  `profile.local.json`, HTTP responses, or logs.
- Credentials live strictly inside Bitwarden and transiently in memory during an active
  Playwright form-fill step.
- Passes `BW_SESSION` only through the subprocess environment (never on CLI argv where it
  could appear in process listings), and pipes base64-encoded payloads via stdin on item
  creation rather than argv.
- All credential handle types implement redacting `__repr__` and `__str__` so secrets can
  never leak into Python tracebacks or logs.
- Dependency-free Python 3.11+ stdlib (`subprocess`, `json`, `urllib.parse`) with an
  injectable command runner for 100% deterministic offline unit tests.
"""

from __future__ import annotations

import json
import os
import subprocess
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from enum import Enum
from typing import Any
from urllib.parse import urlparse


DEFAULT_BW_BIN = "bw"
DEFAULT_BW_TIMEOUT_SECS = 15.0
DEFAULT_STATUS_TIMEOUT_SECS = 3.0
DEFAULT_FOLDER_NAME = "Job Applications"
UNLOCK_COMMAND_HINT = 'bw login && export BW_SESSION="$(bw unlock --raw)"'


class VaultStatus(str, Enum):
    """Non-secret Bitwarden CLI vault state returned by `bw status`."""

    UNAUTHENTICATED = "unauthenticated"
    LOCKED = "locked"
    UNLOCKED = "unlocked"
    UNAVAILABLE = "unavailable"


class BitwardenError(RuntimeError):
    """Base error for Bitwarden CLI operations (messages never contain secrets)."""


class BitwardenUnavailableError(BitwardenError):
    """Raised when `bw` CLI is missing, unreachable, or times out."""


class BitwardenLockedError(BitwardenError):
    """Raised when a credential read/write is attempted while the vault is locked or unauthenticated."""


@dataclass(frozen=True)
class CommandResult:
    """Normalized subprocess result for injectable `bw` execution."""

    returncode: int
    stdout: str = ""
    stderr: str = ""


CommandRunner = Callable[
    [Sequence[str], Mapping[str, str], str | None, float],
    CommandResult,
]


@dataclass(frozen=True)
class BitwardenStatus:
    """Non-secret status snapshot returned to CLI/HTTP layers."""

    installed: bool
    status: VaultStatus
    server_url: str | None = None
    hint: str = ""

    def to_public_dict(self) -> dict[str, Any]:
        return {
            "installed": self.installed,
            "status": self.status.value,
            "server_url": self.server_url,
            "hint": self.hint,
        }


@dataclass(frozen=True)
class PortalCredentialRef:
    """Non-secret metadata pointer to a matching Bitwarden login item."""

    item_id: str
    name: str
    username: str
    uris: tuple[str, ...] = ()

    def to_public_dict(self) -> dict[str, Any]:
        return {
            "item_id": self.item_id,
            "name": self.name,
            "username": self.username,
            "uris": list(self.uris),
        }


class TransientPortalCredential:
    """In-memory portal login handle with strictly redacting `__repr__` and `__str__`.

    Use `reveal_password()` ONLY at the immediate Playwright `fill_field` boundary.
    """

    __slots__ = ("ref", "_password")

    def __init__(self, ref: PortalCredentialRef, password: str) -> None:
        self.ref = ref
        self._password = password

    @property
    def item_id(self) -> str:
        return self.ref.item_id

    @property
    def name(self) -> str:
        return self.ref.name

    @property
    def username(self) -> str:
        return self.ref.username

    @property
    def uris(self) -> tuple[str, ...]:
        return self.ref.uris

    def reveal_password(self) -> str:
        """Returns the transient password strictly for immediate Playwright form fill."""
        return self._password

    def clear(self) -> None:
        """Clears the in-memory reference after form fill completes."""
        self._password = ""

    def __repr__(self) -> str:
        return (
            f"TransientPortalCredential(item_id={self.ref.item_id!r}, "
            f"name={self.ref.name!r}, username='[REDACTED]', password='[REDACTED]')"
        )

    def __str__(self) -> str:
        return repr(self)


def _default_subprocess_runner(
    args: Sequence[str],
    env: Mapping[str, str],
    input_text: str | None,
    timeout: float,
) -> CommandResult:
    try:
        completed = subprocess.run(
            list(args),
            input=input_text,
            capture_output=True,
            text=True,
            env=dict(env),
            timeout=timeout,
            check=False,
        )
        return CommandResult(
            returncode=completed.returncode,
            stdout=completed.stdout or "",
            stderr=completed.stderr or "",
        )
    except FileNotFoundError as exc:
        raise BitwardenUnavailableError("Bitwarden CLI (`bw`) is not installed on PATH.") from exc
    except subprocess.TimeoutExpired as exc:
        raise BitwardenUnavailableError(
            f"Bitwarden CLI command timed out after {timeout:.1f}s."
        ) from exc


def normalize_domain(domain_or_url: str) -> str:
    """Extracts a normalized lowercase hostname from a domain or URL."""
    raw = (domain_or_url or "").strip()
    if not raw:
        return ""
    candidate = raw if "://" in raw else f"https://{raw}"
    parsed = urlparse(candidate)
    host = (parsed.hostname or "").strip().lower()
    if host.startswith("www."):
        host = host[4:]
    return host


def _uri_matches_domain(uri: str, target_domain: str) -> bool:
    uri_host = normalize_domain(uri)
    if not uri_host or not target_domain:
        return False
    return (
        uri_host == target_domain
        or uri_host.endswith(f".{target_domain}")
        or target_domain.endswith(f".{uri_host}")
    )


def _sanitize_bw_error(stderr: str, *secrets: str) -> str:
    """Scrubs any sensitive strings from Bitwarden CLI error diagnostics."""
    cleaned = (stderr or "").strip()
    for secret in secrets:
        if secret and len(secret) >= 4:
            cleaned = cleaned.replace(secret, "[REDACTED]")
    if len(cleaned) > 200:
        cleaned = cleaned[:200] + "..."
    return cleaned or "Bitwarden CLI command failed"


def _status_hint(status: VaultStatus, installed: bool) -> str:
    if not installed or status == VaultStatus.UNAVAILABLE:
        return "Install Bitwarden CLI (`bw`) to enable Workday credential autofill."
    if status == VaultStatus.UNAUTHENTICATED:
        return f"Log in and unlock Bitwarden: {UNLOCK_COMMAND_HINT}"
    if status == VaultStatus.LOCKED:
        return 'Vault locked — run `export BW_SESSION="$(bw unlock --raw)"` in the server shell.'
    return "Bitwarden vault unlocked — ready for Workday credential lookup & account creation."


class BitwardenVault:
    """Dependency-free subprocess wrapper around the local Bitwarden CLI (`bw`)."""

    def __init__(
        self,
        *,
        bw_bin: str = DEFAULT_BW_BIN,
        env: Mapping[str, str] | None = None,
        runner: CommandRunner | None = None,
        timeout_secs: float = DEFAULT_BW_TIMEOUT_SECS,
        status_timeout_secs: float = DEFAULT_STATUS_TIMEOUT_SECS,
    ) -> None:
        self._bw_bin = bw_bin
        self._env = env
        self._runner: CommandRunner = runner if runner is not None else _default_subprocess_runner
        self._timeout_secs = timeout_secs
        self._status_timeout_secs = status_timeout_secs

    def _effective_env(self) -> dict[str, str]:
        return dict(self._env) if self._env is not None else dict(os.environ)

    def _has_session_token(self) -> bool:
        return bool(self._effective_env().get("BW_SESSION", "").strip())

    def _run_bw(
        self,
        bw_args: Sequence[str],
        *,
        input_text: str | None = None,
        timeout: float | None = None,
    ) -> CommandResult:
        env = self._effective_env()
        args = [self._bw_bin, *bw_args]
        effective_timeout = timeout if timeout is not None else self._timeout_secs
        return self._runner(args, env, input_text, effective_timeout)

    def status(self) -> BitwardenStatus:
        """Queries `bw status` and returns strictly non-secret vault availability metadata."""
        try:
            res = self._run_bw(["status"], timeout=self._status_timeout_secs)
        except BitwardenUnavailableError as exc:
            installed = "not installed" not in str(exc).lower()
            return BitwardenStatus(
                installed=installed,
                status=VaultStatus.UNAVAILABLE,
                server_url=None,
                hint=_status_hint(VaultStatus.UNAVAILABLE, installed),
            )

        raw_out = res.stdout.strip()
        if not raw_out:
            return BitwardenStatus(
                installed=True,
                status=VaultStatus.UNAVAILABLE,
                server_url=None,
                hint=_status_hint(VaultStatus.UNAVAILABLE, True),
            )

        try:
            payload = json.loads(raw_out)
        except json.JSONDecodeError:
            return BitwardenStatus(
                installed=True,
                status=VaultStatus.UNAVAILABLE,
                server_url=None,
                hint=_status_hint(VaultStatus.UNAVAILABLE, True),
            )

        if not isinstance(payload, Mapping):
            return BitwardenStatus(
                installed=True,
                status=VaultStatus.UNAVAILABLE,
                server_url=None,
                hint=_status_hint(VaultStatus.UNAVAILABLE, True),
            )

        raw_status = str(payload.get("status", "") or "").strip().lower()
        try:
            vault_status = VaultStatus(raw_status)
        except ValueError:
            vault_status = VaultStatus.UNAVAILABLE

        raw_server = payload.get("serverUrl")
        server_url = (
            str(raw_server).strip()
            if isinstance(raw_server, str) and raw_server.strip()
            else ("https://vault.bitwarden.com" if vault_status != VaultStatus.UNAVAILABLE else None)
        )
        return BitwardenStatus(
            installed=True,
            status=vault_status,
            server_url=server_url,
            hint=_status_hint(vault_status, True),
        )

    def _require_unlocked_session(self) -> None:
        if not self._has_session_token():
            raise BitwardenLockedError(
                "BW_SESSION environment variable is not set; unlock Bitwarden before accessing credentials."
            )
        st = self.status()
        if not st.installed or st.status == VaultStatus.UNAVAILABLE:
            raise BitwardenUnavailableError(st.hint)
        if st.status != VaultStatus.UNLOCKED:
            raise BitwardenLockedError(st.hint)

    def find_login(
        self,
        domain: str,
        email: str | None = None,
    ) -> PortalCredentialRef | None:
        """Finds a matching Bitwarden login item for `domain` (without returning the password).

        Requires an unlocked vault and `BW_SESSION` in the process environment.
        """
        target_domain = normalize_domain(domain)
        if not target_domain:
            return None
        self._require_unlocked_session()

        res = self._run_bw(["list", "items", "--url", target_domain])
        if res.returncode != 0:
            session_val = self._effective_env().get("BW_SESSION", "")
            raise BitwardenError(_sanitize_bw_error(res.stderr, session_val))

        try:
            items = json.loads(res.stdout or "[]")
        except json.JSONDecodeError as exc:
            raise BitwardenError("Bitwarden CLI returned malformed JSON for `bw list items`.") from exc
        if not isinstance(items, list):
            return None

        desired_email = (email or "").strip().lower()
        candidates: list[PortalCredentialRef] = []
        for item in items:
            if not isinstance(item, Mapping):
                continue
            # Bitwarden item type 1 == Login
            if int(item.get("type", 0) or 0) != 1:
                continue
            login = item.get("login")
            if not isinstance(login, Mapping):
                continue
            item_id = str(item.get("id", "") or "").strip()
            if not item_id:
                continue
            name = str(item.get("name", "") or "").strip()
            username = str(login.get("username", "") or "").strip()
            raw_uris = login.get("uris") or []
            uris = tuple(
                str(entry.get("uri", "") or "").strip()
                for entry in raw_uris
                if isinstance(entry, Mapping) and str(entry.get("uri", "") or "").strip()
            )
            if uris and not any(_uri_matches_domain(u, target_domain) for u in uris):
                continue
            ref = PortalCredentialRef(
                item_id=item_id,
                name=name,
                username=username,
                uris=uris,
            )
            if desired_email:
                if username.lower() == desired_email:
                    return ref
            else:
                candidates.append(ref)

        return candidates[0] if candidates else None

    def get_password(self, item_id: str) -> str:
        """Fetches the password for `item_id` strictly in memory for Playwright fill.

        NEVER log, print, or serialize the return value of this method.
        """
        cleaned_id = (item_id or "").strip()
        if not cleaned_id:
            raise BitwardenError("Bitwarden item_id must be non-empty.")
        self._require_unlocked_session()

        res = self._run_bw(["get", "password", cleaned_id])
        if res.returncode != 0:
            session_val = self._effective_env().get("BW_SESSION", "")
            raise BitwardenError(_sanitize_bw_error(res.stderr, session_val))
        password = res.stdout.rstrip("\r\n")
        if not password:
            raise BitwardenError(f"Bitwarden login item '{cleaned_id}' has an empty password.")
        return password

    def _resolve_or_create_folder(self, folder_name: str) -> str | None:
        cleaned = (folder_name or "").strip()
        if not cleaned:
            return None

        list_res = self._run_bw(["list", "folders", "--search", cleaned])
        if list_res.returncode == 0 and list_res.stdout.strip():
            try:
                folders = json.loads(list_res.stdout)
            except json.JSONDecodeError:
                folders = []
            if isinstance(folders, list):
                for folder in folders:
                    if not isinstance(folder, Mapping):
                        continue
                    fname = str(folder.get("name", "") or "").strip()
                    fid = str(folder.get("id", "") or "").strip()
                    if fid and fname.lower() == cleaned.lower():
                        return fid

        folder_json = json.dumps({"name": cleaned})
        enc_res = self._run_bw(["encode"], input_text=folder_json)
        if enc_res.returncode != 0 or not enc_res.stdout.strip():
            return None
        create_res = self._run_bw(["create", "folder"], input_text=enc_res.stdout.strip())
        if create_res.returncode != 0 or not create_res.stdout.strip():
            return None
        try:
            created = json.loads(create_res.stdout)
        except json.JSONDecodeError:
            return None
        if isinstance(created, Mapping):
            fid = str(created.get("id", "") or "").strip()
            return fid or None
        return None

    def create_login(
        self,
        name: str,
        url: str,
        username: str,
        *,
        folder_name: str = DEFAULT_FOLDER_NAME,
    ) -> TransientPortalCredential:
        """Generates a strong Workday-compliant password, saves the login in Bitwarden, and syncs.

        Uses:
        1. `bw generate -ulns --length 24 --minNumber 2 --minSpecial 2`
        2. `bw encode` (JSON piped on stdin)
        3. `bw create item` (encoded payload piped on stdin — never on argv)
        4. `bw sync`
        Returns a `TransientPortalCredential` whose `__repr__`/`__str__` redact all secrets.
        """
        cleaned_name = (name or "").strip()
        cleaned_url = (url or "").strip()
        cleaned_user = (username or "").strip()
        if not cleaned_name or not cleaned_url or not cleaned_user:
            raise BitwardenError("create_login requires non-empty name, url, and username.")

        self._require_unlocked_session()
        session_val = self._effective_env().get("BW_SESSION", "")

        gen_res = self._run_bw(
            ["generate", "-ulns", "--length", "24", "--minNumber", "2", "--minSpecial", "2"]
        )
        if gen_res.returncode != 0:
            raise BitwardenError(_sanitize_bw_error(gen_res.stderr, session_val))
        generated_password = gen_res.stdout.strip()
        if len(generated_password) < 12:
            raise BitwardenError("Bitwarden CLI returned an unexpectedly short generated password.")

        folder_id = self._resolve_or_create_folder(folder_name)
        item_payload: dict[str, Any] = {
            "type": 1,
            "name": cleaned_name,
            "folderId": folder_id,
            "notes": "Created by HuntOS native apply orchestrator.",
            "login": {
                "username": cleaned_user,
                "password": generated_password,
                "uris": [{"match": None, "uri": cleaned_url}],
            },
        }

        enc_res = self._run_bw(["encode"], input_text=json.dumps(item_payload))
        if enc_res.returncode != 0 or not enc_res.stdout.strip():
            raise BitwardenError(
                _sanitize_bw_error(enc_res.stderr, session_val, generated_password)
            )
        encoded_item = enc_res.stdout.strip()

        create_res = self._run_bw(["create", "item"], input_text=encoded_item)
        if create_res.returncode != 0:
            raise BitwardenError(
                _sanitize_bw_error(create_res.stderr, session_val, generated_password)
            )

        try:
            created = json.loads(create_res.stdout)
        except json.JSONDecodeError as exc:
            raise BitwardenError(
                "Bitwarden CLI returned malformed JSON for `bw create item`."
            ) from exc
        if not isinstance(created, Mapping) or not str(created.get("id", "") or "").strip():
            raise BitwardenError("Bitwarden CLI `bw create item` response missing item id.")

        # Sync vault so the newly created credential is durable across devices immediately.
        sync_res = self._run_bw(["sync"])
        if sync_res.returncode != 0:
            raise BitwardenError(
                _sanitize_bw_error(sync_res.stderr, session_val, generated_password)
            )

        ref = PortalCredentialRef(
            item_id=str(created["id"]).strip(),
            name=str(created.get("name", cleaned_name) or cleaned_name).strip(),
            username=cleaned_user,
            uris=(cleaned_url,),
        )
        return TransientPortalCredential(ref=ref, password=generated_password)
