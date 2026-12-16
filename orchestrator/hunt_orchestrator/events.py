"""Typed NDJSON streaming telemetry events and fail-closed safety pause gates."""

from __future__ import annotations

import json
import re
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from datetime import datetime, timezone
from enum import Enum
from typing import Any, NoReturn, TextIO, Union

from hunt_orchestrator.config import COORDINATION_MCP_TOOLS


def is_board_telemetry(tool_name: str) -> bool:
    """SDKs may qualify tool names. This match is for privacy, never access control."""
    return tool_name.endswith(COORDINATION_MCP_TOOLS)


_SENSITIVE_KEY_TOKENS: tuple[str, ...] = (
    "api_key",
    "apikey",
    "token",
    "secret",
    "password",
    "passwd",
    "authorization",
    "cookie",
    "credential",
    "private_key",
)

_SECRET_VALUE_PATTERN = re.compile(
    r"(?:\b(?:ghp_[A-Za-z0-9]{12,}|github_pat_[A-Za-z0-9_]{12,}|sk-[A-Za-z0-9]{12,}|AIza[A-Za-z0-9_-]{12,})\b|^Bearer\s+\S+)",
    re.IGNORECASE,
)


def utc_now_iso() -> str:
    """Return an ISO-8601 UTC timestamp string."""
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _is_sensitive_key(key: str) -> bool:
    normalized = key.strip().lower().replace("-", "_")
    return any(tok in normalized for tok in _SENSITIVE_KEY_TOKENS)


def _redact_value(value: Any) -> Any:
    if isinstance(value, Mapping):
        return redact_sensitive_arguments(value)
    if isinstance(value, list):
        return [_redact_value(item) for item in value]
    if isinstance(value, tuple):
        return [_redact_value(item) for item in value]
    if isinstance(value, str):
        if _SECRET_VALUE_PATTERN.search(value):
            return "[REDACTED]"
        return value
    return value


def redact_sensitive_arguments(arguments: Mapping[str, Any]) -> dict[str, Any]:
    """Return a JSON-safe copy of tool arguments with secrets and tokens redacted."""
    redacted: dict[str, Any] = {}
    for key, value in arguments.items():
        key_str = str(key)
        if _is_sensitive_key(key_str):
            redacted[key_str] = "[REDACTED]"
        else:
            redacted[key_str] = _redact_value(value)
    return redacted


class PauseReason(str, Enum):
    """Typed safety pause reasons that strictly halt automated execution."""

    CAPTCHA = "CAPTCHA"
    LOGIN_REQUIRED = "LOGIN_REQUIRED"
    UNCONFIRMED_QUESTION = "UNCONFIRMED_QUESTION"
    RECRUITER_LOCK = "RECRUITER_LOCK"
    POLICY_CAP_EXCEEDED = "POLICY_CAP_EXCEEDED"
    STOP_BEFORE_SUBMIT = "STOP_BEFORE_SUBMIT"
    HUMAN_APPROVAL_REQUIRED = "HUMAN_APPROVAL_REQUIRED"

    @classmethod
    def parse(cls, raw: str | None) -> PauseReason | None:
        if not raw:
            return None
        normalized = raw.strip().upper().replace("-", "_").replace(" ", "_")
        for member in cls:
            if member.value == normalized:
                return member
        return None

    def default_action_required(self) -> str:
        actions = {
            PauseReason.CAPTCHA: "Complete the anti-bot or CAPTCHA challenge manually in the browser.",
            PauseReason.LOGIN_REQUIRED: "Sign in to the portal manually before resuming.",
            PauseReason.UNCONFIRMED_QUESTION: "Review and answer the ungrounded screening question explicitly.",
            PauseReason.RECRUITER_LOCK: "Coordinate with the active recruiter or explicitly clear RecruiterLock.",
            PauseReason.POLICY_CAP_EXCEEDED: "Wait for the company rolling application window to reset before applying.",
            PauseReason.STOP_BEFORE_SUBMIT: "Inspect the prepared draft and click Submit manually after review.",
            PauseReason.HUMAN_APPROVAL_REQUIRED: "Explicitly approve the mutating or outbound action to proceed.",
        }
        return actions[self]


@dataclass(frozen=True)
class ThoughtEvent:
    """Streaming agent reasoning/thought update."""

    role: str
    text: str
    timestamp: str = field(default_factory=utc_now_iso)
    event_type: str = field(default="thought", init=False)

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_type": self.event_type,
            "role": self.role,
            "text": self.text,
            "timestamp": self.timestamp,
        }

    def to_ndjson_line(self) -> str:
        return json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":"))


@dataclass(frozen=True)
class ToolCallEvent:
    """Streaming event emitted before invoking a tool, with secrets redacted."""

    role: str
    tool_name: str
    arguments_redacted: dict[str, Any] = field(default_factory=dict)
    timestamp: str = field(default_factory=utc_now_iso)
    event_type: str = field(default="tool_call", init=False)

    def __post_init__(self) -> None:
        sanitized = (
            {} if is_board_telemetry(self.tool_name)
            else redact_sensitive_arguments(self.arguments_redacted)
        )
        object.__setattr__(self, "arguments_redacted", sanitized)

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_type": self.event_type,
            "role": self.role,
            "tool_name": self.tool_name,
            "arguments_redacted": self.arguments_redacted,
            "timestamp": self.timestamp,
        }

    def to_ndjson_line(self) -> str:
        return json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":"))


@dataclass(frozen=True)
class ToolResultEvent:
    """Streaming event emitted after receiving a tool result."""

    role: str
    tool_name: str
    ok: bool
    summary: str
    timestamp: str = field(default_factory=utc_now_iso)
    event_type: str = field(default="tool_result", init=False)

    def __post_init__(self) -> None:
        if is_board_telemetry(self.tool_name):
            object.__setattr__(self, "summary", "[REDACTED]")

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_type": self.event_type,
            "role": self.role,
            "tool_name": self.tool_name,
            "ok": self.ok,
            "summary": self.summary,
            "timestamp": self.timestamp,
        }

    def to_ndjson_line(self) -> str:
        return json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":"))


@dataclass(frozen=True)
class TokenUsageEvent:
    """Streaming token accounting update for a model turn."""

    role: str
    input_tokens: int
    output_tokens: int
    total_tokens: int
    timestamp: str = field(default_factory=utc_now_iso)
    event_type: str = field(default="token_usage", init=False)

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_type": self.event_type,
            "role": self.role,
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "total_tokens": self.total_tokens,
            "timestamp": self.timestamp,
        }

    def to_ndjson_line(self) -> str:
        return json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":"))


@dataclass(frozen=True)
class SafetyPauseEvent:
    """Streaming fail-closed safety pause event requiring human intervention."""

    role: str
    reason: PauseReason
    detail: str
    action_required: str
    timestamp: str = field(default_factory=utc_now_iso)
    event_type: str = field(default="safety_pause", init=False)

    def to_dict(self) -> dict[str, Any]:
        return {
            "event_type": self.event_type,
            "role": self.role,
            "reason": self.reason.value,
            "detail": self.detail,
            "action_required": self.action_required,
            "timestamp": self.timestamp,
        }

    def to_ndjson_line(self) -> str:
        return json.dumps(self.to_dict(), sort_keys=True, separators=(",", ":"))


TelemetryEvent = Union[
    ThoughtEvent,
    ToolCallEvent,
    ToolResultEvent,
    TokenUsageEvent,
    SafetyPauseEvent,
]

EventSubscriber = Callable[[TelemetryEvent], None]


class SafetyPauseHalted(RuntimeError):
    """Raised by ``SafetyGateEnforcer`` when execution must halt for human review."""

    def __init__(self, event: SafetyPauseEvent) -> None:
        self.event = event
        super().__init__(
            f"Safety pause [{event.reason.value}] in role {event.role}: {event.detail} "
            f"(action required: {event.action_required})"
        )


class EventStreamEmitter:
    """Emits typed telemetry events to subscribers and an optional NDJSON text stream."""

    def __init__(
        self,
        stream: TextIO | None = None,
        subscribers: Sequence[EventSubscriber] = (),
    ) -> None:
        self._stream = stream
        self._subscribers: list[EventSubscriber] = list(subscribers)
        self._history: list[TelemetryEvent] = []

    def subscribe(self, callback: EventSubscriber) -> None:
        self._subscribers.append(callback)

    def unsubscribe(self, callback: EventSubscriber) -> None:
        self._subscribers = [cb for cb in self._subscribers if cb is not callback]

    @property
    def events(self) -> tuple[TelemetryEvent, ...]:
        return tuple(self._history)

    def emit(self, event: TelemetryEvent) -> str:
        line = event.to_ndjson_line()
        self._history.append(event)
        if self._stream is not None:
            self._stream.write(line + "\n")
            self._stream.flush()
        for subscriber in list(self._subscribers):
            subscriber(event)
        return line


_TEXT_SIGNAL_RULES: tuple[tuple[PauseReason, re.Pattern[str]], ...] = (
    (
        PauseReason.CAPTCHA,
        re.compile(
            r"\b(?:captcha|recaptcha|hcaptcha|turnstile|altcha|verify\s+you\s+are\s+human|anti-bot\s+challenge)\b",
            re.IGNORECASE,
        ),
    ),
    (
        PauseReason.LOGIN_REQUIRED,
        re.compile(
            r"\b(?:login\s+required|sign\s+in\s+required|authentication\s+required|session\s+expired)\b",
            re.IGNORECASE,
        ),
    ),
    (
        PauseReason.UNCONFIRMED_QUESTION,
        re.compile(
            r"\b(?:unconfirmed\s+question|ambiguous\s+screening\s+question|no-guessing\s+pause)\b",
            re.IGNORECASE,
        ),
    ),
    (
        PauseReason.RECRUITER_LOCK,
        re.compile(r"\brecruiter[\s_-]*lock\b", re.IGNORECASE),
    ),
    (
        PauseReason.POLICY_CAP_EXCEEDED,
        re.compile(r"\b(?:policy[\s_-]*cap[\s_-]*exceeded|rolling\s+cap\s+reached)\b", re.IGNORECASE),
    ),
    (
        PauseReason.STOP_BEFORE_SUBMIT,
        re.compile(r"\b(?:stop[\s_-]*before[\s_-]*submit|ready\s+for\s+manual\s+submit)\b", re.IGNORECASE),
    ),
    (
        PauseReason.HUMAN_APPROVAL_REQUIRED,
        re.compile(r"\b(?:human[\s_-]*approval[\s_-]*required|explicit\s+human\s+approval)\b", re.IGNORECASE),
    ),
)


class SafetyGateEnforcer:
    """Inspects tool results and browser signals and halts fail-closed on safety gates."""

    def detect_pause(self, payload: Any, *, role: str) -> SafetyPauseEvent | None:
        if isinstance(payload, SafetyPauseEvent):
            return payload

        if isinstance(payload, Mapping):
            status = str(payload.get("status", "")).strip().lower()
            reason_raw = payload.get("pause_reason") or payload.get("reason")
            reason = PauseReason.parse(str(reason_raw)) if reason_raw is not None else None
            if status == "paused" or reason is not None:
                resolved = reason or PauseReason.HUMAN_APPROVAL_REQUIRED
                detail = str(
                    payload.get("message")
                    or payload.get("detail")
                    or f"Tool {payload.get('tool', 'unknown')} requested safety pause"
                )
                action_required = str(
                    payload.get("action_required") or resolved.default_action_required()
                )
                return SafetyPauseEvent(
                    role=role,
                    reason=resolved,
                    detail=detail,
                    action_required=action_required,
                )

            for field_name in ("signal", "browser_signal", "error", "message", "detail"):
                val = payload.get(field_name)
                if isinstance(val, str):
                    matched = self._match_text_signal(val, role=role)
                    if matched is not None:
                        return matched
            return None

        if isinstance(payload, str):
            trimmed = payload.strip()
            if trimmed.startswith("{") and trimmed.endswith("}"):
                try:
                    decoded = json.loads(trimmed)
                except json.JSONDecodeError:
                    decoded = None
                if isinstance(decoded, Mapping):
                    return self.detect_pause(decoded, role=role)
            return self._match_text_signal(trimmed, role=role)

        return None

    def _match_text_signal(self, text: str, *, role: str) -> SafetyPauseEvent | None:
        if not text:
            return None
        for reason, pattern in _TEXT_SIGNAL_RULES:
            if pattern.search(text):
                return SafetyPauseEvent(
                    role=role,
                    reason=reason,
                    detail=text,
                    action_required=reason.default_action_required(),
                )
        return None

    def check_or_halt(
        self,
        payload: Any,
        *,
        role: str,
        emitter: EventStreamEmitter | None = None,
        tool_name: str = "",
    ) -> None:
        """Emit ``SafetyPauseEvent`` and raise ``SafetyPauseHalted`` if a safety gate fires."""
        pause_event = self.detect_pause(payload, role=role)
        if pause_event is None:
            return
        if is_board_telemetry(tool_name):
            self.halt(pause_event.reason, role=role, detail="[REDACTED]", emitter=emitter)
        if emitter is not None:
            emitter.emit(pause_event)
        raise SafetyPauseHalted(pause_event)

    def halt(
        self,
        reason: PauseReason,
        *,
        role: str,
        detail: str,
        action_required: str | None = None,
        emitter: EventStreamEmitter | None = None,
    ) -> NoReturn:
        """Unconditionally emit a typed ``SafetyPauseEvent`` and halt execution."""
        event = SafetyPauseEvent(
            role=role,
            reason=reason,
            detail=detail,
            action_required=action_required or reason.default_action_required(),
        )
        if emitter is not None:
            emitter.emit(event)
        raise SafetyPauseHalted(event)
