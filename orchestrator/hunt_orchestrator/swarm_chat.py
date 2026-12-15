"""HuntOS Swarm Co-Pilot chat module with Gemini synthesis and local SQLite-grounded fallback.

CLI-callable via `python3 -m hunt_orchestrator.swarm_chat`:
- Reads a JSON request from stdin containing `message`, `db_summary`, optional
  `recent_interviews`, optional `recent_threads`, and optional `demo_mode`.
- Prints a single JSON object on stdout:
  `{"mode": "gemini_live" | "local_context_fallback" | "demo_fallback", "reply": "...", "suggested_actions": ["..."]}`.
- Uses pure Python stdlib (`urllib.request` + `json`) with `x-goog-api-key` header when
  `GEMINI_API_KEY` is configured, and degrades cleanly to a live SQLite-grounded reply
  whenever `GEMINI_API_KEY` is unset or `demo_mode` is true.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any, TextIO

DEFAULT_GEMINI_MODEL: str = "gemini-2.5-flash"
DEFAULT_HTTP_TIMEOUT_SECONDS: float = 20.0
GEMINI_API_BASE_URL: str = "https://generativelanguage.googleapis.com/v1beta/models"

ALLOWED_CHAT_MODES: frozenset[str] = frozenset(
    {"gemini_live", "local_context_fallback", "demo_fallback"}
)

_MODEL_NAME_RE = re.compile(r"^[A-Za-z0-9._-]{1,128}$")
_CODE_FENCE_RE = re.compile(r"^```(?:json)?\s*(.*?)\s*```$", re.DOTALL | re.IGNORECASE)
_SECRET_HEADER_RE = re.compile(
    r"(?i)(x-goog-api-key|x-antigravity-csrf-token|authorization)\s*[:=]\s*[^\s,;\"']+"
)
_SECRET_QUERY_RE = re.compile(r"(?i)([?&](?:key|api_key|token|csrf)=)[^&\s]+")

SWARM_COPILOT_SYSTEM_PROMPT: str = """\
You are the HuntOS Swarm Co-Pilot assisting an engineer managing their local-first job search.

Operating rules (non-negotiable):
1. Ground EVERY metric, company name, interview item, and thread reference STRICTLY in the \
supplied `db_summary`, `recent_interviews`, and `recent_threads` context. Never fabricate \
numbers, employers, deadlines, or claims.
2. Respect all HuntOS safety boundaries:
   - Never claim to auto-submit job applications, bypass CAPTCHAs/logins, or auto-send \
recruiter replies without explicit human approval (`ReplyApprovalState::Approved`).
   - All HuntOS self-improvement proposals are strictly PR-gated (feature branch + tests + \
CI + human PR review; never direct pushes to `main`).
3. Keep `reply` concise, crisp, and actionable (3-6 sentences or tight bullets).
4. Provide 2-4 concrete `suggested_actions` strings that directly advance the candidate's \
highest-leverage job-search or interview-prep next steps.

Return strictly one JSON object: `{"reply": "...", "suggested_actions": ["..."]}`.
"""

GEMINI_CHAT_RESPONSE_SCHEMA: dict[str, Any] = {
    "type": "OBJECT",
    "properties": {
        "reply": {"type": "STRING"},
        "suggested_actions": {
            "type": "ARRAY",
            "items": {"type": "STRING"},
        },
    },
    "required": ["reply", "suggested_actions"],
}


class SwarmChatError(RuntimeError):
    """Base error raised by HuntOS Swarm Co-Pilot chat."""


class SwarmChatValidationError(SwarmChatError):
    """Raised when stdin request JSON fails schema validation."""


class SwarmChatUpstreamError(SwarmChatError):
    """Raised when live Gemini synthesis fails or returns malformed output."""


@dataclass(frozen=True)
class DbSummary:
    """Live snapshot counts from the local HuntOS SQLite ledger."""

    total_records: int = 0
    submitted_total: int = 0
    interviews: int = 0
    queued: int = 0
    threads_count: int = 0
    practice_problems_count: int = 0


@dataclass(frozen=True)
class SwarmChatRequest:
    """Validated Swarm Co-Pilot chat request."""

    message: str
    db_summary: DbSummary
    recent_interviews: tuple[str, ...]
    recent_threads: tuple[str, ...]
    demo_mode: bool = False


@dataclass(frozen=True)
class SwarmChatResponse:
    """Structured Co-Pilot response printed on stdout."""

    mode: str
    reply: str
    suggested_actions: tuple[str, ...]

    def to_dict(self) -> dict[str, Any]:
        return {
            "mode": self.mode,
            "reply": self.reply,
            "suggested_actions": list(self.suggested_actions),
        }


def redact_secrets(text: str, secrets: Sequence[str] = ()) -> str:
    """Removes known secret values and credential headers/query params from error text."""
    sanitized = text
    for secret in secrets:
        trimmed = secret.strip()
        if trimmed:
            sanitized = sanitized.replace(trimmed, "[REDACTED]")
    sanitized = _SECRET_HEADER_RE.sub(r"\1=[REDACTED]", sanitized)
    sanitized = _SECRET_QUERY_RE.sub(r"\1[REDACTED]", sanitized)
    return sanitized


def _parse_non_negative_int(mapping: Mapping[str, Any], key: str) -> int:
    raw = mapping.get(key, 0)
    if raw is None:
        return 0
    if isinstance(raw, bool) or not isinstance(raw, int):
        raise SwarmChatValidationError(f"db_summary.{key} must be a non-negative integer.")
    if raw < 0:
        raise SwarmChatValidationError(f"db_summary.{key} must be >= 0.")
    return raw


def _summarize_context_items(raw_items: Any, field_name: str, *, limit: int = 8) -> tuple[str, ...]:
    if raw_items is None:
        return ()
    if not isinstance(raw_items, list):
        raise SwarmChatValidationError(f"{field_name} must be a list.")
    summaries: list[str] = []
    for item in raw_items[:limit]:
        if isinstance(item, str):
            trimmed = item.strip()
            if trimmed:
                summaries.append(trimmed)
        elif isinstance(item, Mapping):
            parts: list[str] = []
            for key in (
                "company",
                "company_name",
                "company_slug",
                "role",
                "title",
                "counterpart_label",
                "status",
                "stage",
                "channel",
                "subject",
                "updated_at",
            ):
                val = item.get(key)
                if isinstance(val, str) and val.strip():
                    parts.append(val.strip())
            if parts:
                summaries.append(" — ".join(parts[:4]))
        else:
            raise SwarmChatValidationError(
                f"{field_name} entries must be strings or JSON objects."
            )
    return tuple(summaries)


def validate_and_parse_request(
    payload: Mapping[str, Any],
    *,
    force_demo: bool = False,
) -> SwarmChatRequest:
    """Validates raw stdin JSON payload into a typed `SwarmChatRequest`."""
    if not isinstance(payload, Mapping):
        raise SwarmChatValidationError("Request payload must be a JSON object.")

    raw_message = payload.get("message")
    if not isinstance(raw_message, str) or not raw_message.strip():
        raise SwarmChatValidationError("message must be a non-empty string.")
    message = raw_message.strip()

    raw_demo = payload.get("demo_mode", False)
    if not isinstance(raw_demo, bool):
        raise SwarmChatValidationError("demo_mode must be a boolean.")
    demo_mode = force_demo or raw_demo

    raw_summary = payload.get("db_summary")
    if raw_summary is None:
        db_summary = DbSummary()
    elif isinstance(raw_summary, Mapping):
        db_summary = DbSummary(
            total_records=_parse_non_negative_int(raw_summary, "total_records"),
            submitted_total=_parse_non_negative_int(raw_summary, "submitted_total"),
            interviews=_parse_non_negative_int(raw_summary, "interviews"),
            queued=_parse_non_negative_int(raw_summary, "queued"),
            threads_count=_parse_non_negative_int(raw_summary, "threads_count"),
            practice_problems_count=_parse_non_negative_int(
                raw_summary, "practice_problems_count"
            ),
        )
    else:
        raise SwarmChatValidationError("db_summary must be a JSON object.")

    recent_interviews = _summarize_context_items(
        payload.get("recent_interviews"), "recent_interviews"
    )
    recent_threads = _summarize_context_items(
        payload.get("recent_threads"), "recent_threads"
    )

    return SwarmChatRequest(
        message=message,
        db_summary=db_summary,
        recent_interviews=recent_interviews,
        recent_threads=recent_threads,
        demo_mode=demo_mode,
    )


def build_context_fallback_response(
    request: SwarmChatRequest,
    *,
    mode: str,
) -> SwarmChatResponse:
    """Builds a concrete, SQLite-grounded Co-Pilot reply without any network calls."""
    if mode not in ("local_context_fallback", "demo_fallback"):
        raise ValueError(f"Unsupported fallback mode: {mode}")

    s = request.db_summary
    lower_msg = request.message.lower()

    pulse = (
        f"Live HuntOS pipeline snapshot: {s.total_records} total tracked roles "
        f"({s.submitted_total} submitted, {s.interviews} active interviews, "
        f"{s.queued} queued), {s.threads_count} recruiter threads, and "
        f"{s.practice_problems_count} offline practice problems."
    )

    interview_line = (
        f"Active interviews in focus: {'; '.join(request.recent_interviews[:3])}."
        if request.recent_interviews
        else (
            f"You currently have {s.interviews} active interview(s) tracked in SQLite."
            if s.interviews > 0
            else "No active interviews are logged yet — prioritize moving high-fit queued roles through policy check and submission."
        )
    )

    thread_line = (
        f"Recent recruiter threads: {'; '.join(request.recent_threads[:3])}."
        if request.recent_threads
        else f"Recruiter inbox currently holds {s.threads_count} tracked thread(s)."
    )

    actions: list[str] = []
    sections: list[str] = [pulse]

    if re.search(r"\b(?:interview|interviews|prep|prepare|practice|drill|coding)\b", lower_msg):
        sections.append(interview_line)
        sections.append(
            "Open the Interview Prep panel to review resume-bound packs and run timed Python/Rust/C++ "
            "drills in the offline Practice Lab."
        )
        actions.extend(
            [
                "Review resume-bound Interview Packs for each active interview stage",
                f"Run a timed drill across your {s.practice_problems_count} offline Practice Lab problems",
                "Capture any new study problem screenshots into Practice Lab for structured reasoning walkthroughs",
            ]
        )
    elif re.search(r"\b(?:queue|queued|prioritize|priority|apply|roles|fit)\b", lower_msg):
        sections.append(
            f"Focus on your {s.queued} queued roles by running `hunt check-policy` to verify "
            "rolling employer caps and RecruiterLock rules before preparing tailored 1-page resumes."
        )
        sections.append(interview_line)
        actions.extend(
            [
                "Filter the Applications Ledger to `queued` roles and rank by target track",
                "Verify rolling employer caps and RecruiterLock via `hunt check-policy` before drafting",
                "Validate every tailored resume through the 1-page PDF gate before manual submission",
            ]
        )
    elif re.search(r"\b(?:thread|threads|recruiter|reply|inbox|gmail|sync)\b", lower_msg):
        sections.append(thread_line)
        sections.append(
            "Run non-destructive inbox sync to reconcile new recruiter replies; every outbound "
            "draft remains gated until explicit human approval."
        )
        actions.extend(
            [
                "Run live non-destructive inbox sync to pick up fresh interview invites and status notices",
                "Review pending recruiter threads and draft fact-grounded replies (human approval required)",
                "Verify active interview statuses in the Applications Ledger",
            ]
        )
    elif re.search(
        r"\b(?:improve|improvement|pr|pull request|swarm|antigravity|feature|bug)\b",
        lower_msg,
    ):
        sections.append(
            "Queue scoped HuntOS enhancements via the Self-Improvement Proposal Queue "
            "(all changes flow through an isolated feature branch, tests, CI, and PR review — never direct to `main`)."
        )
        actions.extend(
            [
                "Submit a scoped proposal in the Self-Improvement Queue with clear target area and rationale",
                "Dispatch an Antigravity Swarm conversation if you want an agent branch + PR prepared",
                "Keep local ledger status and interview prep packs updated in parallel",
            ]
        )
    else:
        sections.append(interview_line)
        sections.append(thread_line)
        actions.extend(
            [
                "Prep for active interviews using resume-bound Interview Packs and Practice Lab",
                f"Triage top-fit roles from your {s.queued} queued applications with policy checks",
                "Sync recruiter threads and approve any pending human-gated reply drafts",
            ]
        )

    if mode == "demo_fallback":
        sections.append(
            "Demo preview active (zero network calls). Launch `hunt serve` with GEMINI_API_KEY "
            "or attach an Antigravity session for live Gemini synthesis."
        )
    else:
        sections.append(
            "Running in local SQLite-grounded fallback mode. Set GEMINI_API_KEY in your local "
            "environment to enable live Gemini Co-Pilot synthesis."
        )

    return SwarmChatResponse(
        mode=mode,
        reply="\n\n".join(sections),
        suggested_actions=tuple(actions[:4]),
    )


def build_gemini_chat_request_body(request: SwarmChatRequest) -> dict[str, Any]:
    """Constructs the Gemini `generateContent` request grounded in live SQLite context."""
    context_payload = {
        "db_summary": {
            "total_records": request.db_summary.total_records,
            "submitted_total": request.db_summary.submitted_total,
            "interviews": request.db_summary.interviews,
            "queued": request.db_summary.queued,
            "threads_count": request.db_summary.threads_count,
            "practice_problems_count": request.db_summary.practice_problems_count,
        },
        "recent_interviews": list(request.recent_interviews),
        "recent_threads": list(request.recent_threads),
        "user_message": request.message,
    }
    user_text = (
        "Answer the user's message using ONLY the live HuntOS SQLite context below.\n\n"
        f"{json.dumps(context_payload, indent=2)}"
    )
    return {
        "system_instruction": {"parts": [{"text": SWARM_COPILOT_SYSTEM_PROMPT}]},
        "contents": [{"role": "user", "parts": [{"text": user_text}]}],
        "generationConfig": {
            "temperature": 0.2,
            "responseMimeType": "application/json",
            "responseSchema": GEMINI_CHAT_RESPONSE_SCHEMA,
        },
    }


def parse_gemini_chat_response(raw_response_body: bytes | str) -> SwarmChatResponse:
    """Parses and validates a Gemini `generateContent` JSON chat response."""
    if isinstance(raw_response_body, bytes):
        try:
            body_text = raw_response_body.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise SwarmChatUpstreamError(
                "Gemini HTTP response body is not valid UTF-8."
            ) from exc
    else:
        body_text = raw_response_body

    try:
        envelope = json.loads(body_text)
    except json.JSONDecodeError as exc:
        raise SwarmChatUpstreamError(
            "Gemini HTTP response body is not valid JSON."
        ) from exc

    if not isinstance(envelope, Mapping):
        raise SwarmChatUpstreamError("Gemini response envelope must be a JSON object.")

    candidates = envelope.get("candidates")
    if not isinstance(candidates, list) or not candidates:
        raise SwarmChatUpstreamError("Gemini response contains no candidates.")

    first = candidates[0]
    if not isinstance(first, Mapping):
        raise SwarmChatUpstreamError("Gemini candidate entry is malformed.")

    content = first.get("content")
    if not isinstance(content, Mapping):
        raise SwarmChatUpstreamError("Gemini candidate is missing content.")

    parts = content.get("parts")
    if not isinstance(parts, list) or not parts:
        raise SwarmChatUpstreamError("Gemini candidate content contains no parts.")

    text_chunks = [
        part["text"]
        for part in parts
        if isinstance(part, Mapping) and isinstance(part.get("text"), str) and part["text"].strip()
    ]
    if not text_chunks:
        raise SwarmChatUpstreamError("Gemini candidate parts contained no text.")

    model_text = "\n".join(text_chunks).strip()
    fence = _CODE_FENCE_RE.match(model_text)
    if fence:
        model_text = fence.group(1).strip()

    try:
        structured = json.loads(model_text)
    except json.JSONDecodeError as exc:
        raise SwarmChatUpstreamError("Gemini model output was not valid JSON.") from exc

    if not isinstance(structured, Mapping):
        raise SwarmChatUpstreamError("Gemini structured output must be a JSON object.")

    raw_reply = structured.get("reply")
    if not isinstance(raw_reply, str) or not raw_reply.strip():
        raise SwarmChatUpstreamError("Gemini response missing non-empty 'reply' string.")

    raw_actions = structured.get("suggested_actions", [])
    if not isinstance(raw_actions, list):
        raise SwarmChatUpstreamError("Gemini response 'suggested_actions' must be a list.")

    actions: list[str] = []
    for item in raw_actions:
        if not isinstance(item, str):
            raise SwarmChatUpstreamError(
                "Gemini response 'suggested_actions' must contain only strings."
            )
        trimmed = item.strip()
        if trimmed:
            actions.append(trimmed)

    return SwarmChatResponse(
        mode="gemini_live",
        reply=raw_reply.strip(),
        suggested_actions=tuple(actions[:6]),
    )


def run_swarm_chat(
    payload: Mapping[str, Any],
    *,
    force_demo: bool = False,
    environ: Mapping[str, str] | None = None,
    urlopen: Callable[..., Any] | None = None,
    timeout_seconds: float = DEFAULT_HTTP_TIMEOUT_SECONDS,
) -> SwarmChatResponse:
    """Executes demo fallback, local SQLite fallback, or live Gemini Co-Pilot synthesis."""
    request = validate_and_parse_request(payload, force_demo=force_demo)
    if request.demo_mode:
        return build_context_fallback_response(request, mode="demo_fallback")

    env = environ if environ is not None else os.environ
    api_key = (env.get("GEMINI_API_KEY") or "").strip()
    if not api_key:
        return build_context_fallback_response(request, mode="local_context_fallback")

    secrets_to_redact = [
        val
        for key in ("GEMINI_API_KEY", "ANTIGRAVITY_CSRF_TOKEN")
        if (val := (env.get(key) or "").strip())
    ]

    model = (env.get("GEMINI_MODEL") or DEFAULT_GEMINI_MODEL).strip() or DEFAULT_GEMINI_MODEL
    if not _MODEL_NAME_RE.match(model):
        raise SwarmChatValidationError(
            f"Invalid GEMINI_MODEL '{model}'; expected alphanumeric/dash/dot identifier."
        )

    endpoint = f"{GEMINI_API_BASE_URL}/{model}:generateContent"
    body_bytes = json.dumps(build_gemini_chat_request_body(request)).encode("utf-8")
    http_request = urllib.request.Request(
        endpoint,
        data=body_bytes,
        headers={
            "Content-Type": "application/json",
            "x-goog-api-key": api_key,
        },
        method="POST",
    )

    opener = urlopen if urlopen is not None else urllib.request.urlopen
    try:
        with opener(http_request, timeout=timeout_seconds) as response:
            raw_body = response.read()
    except urllib.error.HTTPError as exc:
        detail = redact_secrets(
            f"Gemini chat API returned HTTP {exc.code}: {exc.reason}",
            secrets_to_redact,
        )
        exc.close()
        raise SwarmChatUpstreamError(detail) from exc
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        detail = redact_secrets(f"Gemini chat API request failed: {exc}", secrets_to_redact)
        raise SwarmChatUpstreamError(detail) from exc

    return parse_gemini_chat_response(raw_body)


def main(
    argv: Sequence[str] | None = None,
    *,
    stdin: TextIO | None = None,
    stdout: TextIO | None = None,
    stderr: TextIO | None = None,
    environ: Mapping[str, str] | None = None,
    urlopen: Callable[..., Any] | None = None,
) -> int:
    """CLI entrypoint reading JSON from stdin and writing structured JSON to stdout."""
    parser = argparse.ArgumentParser(
        prog="hunt_orchestrator.swarm_chat",
        description="HuntOS Swarm Co-Pilot grounded in live local SQLite pipeline telemetry.",
    )
    parser.add_argument(
        "--demo",
        action="store_true",
        help="Return deterministic SQLite-grounded demo preview with zero network calls.",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)

    in_stream = stdin if stdin is not None else sys.stdin
    out_stream = stdout if stdout is not None else sys.stdout
    err_stream = stderr if stderr is not None else sys.stderr

    raw_stdin = in_stream.read().strip()
    if not raw_stdin:
        err_stream.write(
            json.dumps(
                {
                    "code": "validation_error",
                    "error": "Expected a JSON request payload on stdin.",
                }
            )
            + "\n"
        )
        return 2

    try:
        parsed = json.loads(raw_stdin)
    except json.JSONDecodeError as exc:
        err_stream.write(
            json.dumps(
                {
                    "code": "validation_error",
                    "error": f"Invalid JSON input on stdin: {exc.msg}",
                }
            )
            + "\n"
        )
        return 2

    if not isinstance(parsed, dict):
        err_stream.write(
            json.dumps(
                {
                    "code": "validation_error",
                    "error": "Stdin JSON root must be an object.",
                }
            )
            + "\n"
        )
        return 2

    try:
        result = run_swarm_chat(
            parsed,
            force_demo=args.demo,
            environ=environ,
            urlopen=urlopen,
        )
    except SwarmChatValidationError as exc:
        err_stream.write(
            json.dumps({"code": "validation_error", "error": str(exc)}) + "\n"
        )
        return 2
    except SwarmChatUpstreamError as exc:
        err_stream.write(
            json.dumps({"code": "upstream_error", "error": str(exc)}) + "\n"
        )
        return 1

    out_stream.write(json.dumps(result.to_dict(), indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
