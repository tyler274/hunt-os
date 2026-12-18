"""Typed configuration, MCP wiring, and deny-by-default safety policies.

Supports hosted Gemini (AI Studio API key and Vertex AI Standard/Express) via
``LocalAgentConfig`` as well as on-device local execution via
``LiteRTAgentConfig`` and ``LocalOpenAIAgentConfig``.
"""

from __future__ import annotations

import os
from collections.abc import Awaitable, Callable, Sequence
from dataclasses import dataclass, field
from enum import Enum
from typing import Any, Literal, Union
from urllib.parse import urlparse


class ConfigValidationError(ValueError):
    """Raised when an orchestrator or safety policy invariant is violated."""


class SdkUnavailableError(RuntimeError):
    """Raised when live SDK execution is requested without google-antigravity installed."""


class ModelBackendKind(str, Enum):
    """Supported Google Antigravity SDK backend execution modes."""

    GEMINI_HOSTED = "gemini_hosted"
    VERTEX_STANDARD = "vertex_standard"
    VERTEX_EXPRESS = "vertex_express"
    LITERT_LOCAL = "litert_local"
    LOCAL_OPENAI = "local_openai"


READ_ONLY_MCP_TOOLS: tuple[str, ...] = (
    "list_opportunities",
    "get_opportunity",
    "check_company_policy",
    "check_recruiter_lock",
    "check_candidate_home_dedupe",
    "search_ats_openings",
    "verify_opening_liveness",
    "get_fact_graph",
    "verify_resume_pdf",
    "list_inbox_events",
    "reconcile_receipts",
    "get_interview_pack",
    "credential_status",
)

COORDINATION_MCP_TOOLS: tuple[str, ...] = (
    "board_join",
    "board_post",
    "board_read",
    "board_wait",
    "board_claim",
    "board_release",
    "board_status",
    "board_roster",
    "board_graph",
    "board_reap",
    "board_brief",
    "board_task",
    "board_overview",
    "board_monitor",
    "board_export",
)

# Local Work Style Assessment practice sessions: private local state, never outbound or exported.
PRACTICE_MCP_TOOLS: tuple[str, ...] = (
    "assessment_start_session",
    "assessment_submit_response",
    "assessment_get_report",
    "assessment_list_history",
)

CONFIRMATION_REQUIRED_MCP_TOOLS: tuple[str, ...] = (
    "upsert_opportunity",
    "compile_tailored_resume",
    "prepare_application_draft",
    "record_application_submission",
    "reconcile_email_event",
    "save_interview_pack",
    "send_outbound_message",
    # credential_get can return a career-site password (reveal=true); credential_create makes a
    # new login. Both always ask the operator first, and no default role enables them.
    "credential_get",
    "credential_create",
)

DEFAULT_DENIED_TOOLS: tuple[str, ...] = (
    "run_command",
    "bypass_captcha",
    "solve_captcha",
    "auto_submit_application",
)

ALL_DECLARED_MCP_TOOLS: frozenset[str] = frozenset(
    READ_ONLY_MCP_TOOLS
    + CONFIRMATION_REQUIRED_MCP_TOOLS
    + COORDINATION_MCP_TOOLS
    + PRACTICE_MCP_TOOLS
)

ApprovalHandler = Callable[[Any], Awaitable[bool]]


async def _fail_closed_approval_handler(_tool_call: Any) -> bool:
    """Default approval handler that fails closed until an interactive UI approves."""
    return False


def _validate_identifier(name: str, field_name: str) -> None:
    if not name or not name.isidentifier():
        raise ConfigValidationError(
            f"{field_name} must be a valid Python identifier for MCP compatibility; got {name!r}"
        )


@dataclass(frozen=True)
class GeminiHostedConfig:
    """Hosted Gemini API configuration backed by Google AI Studio."""

    model: str | None = None
    api_key: str | None = None
    kind: ModelBackendKind = field(default=ModelBackendKind.GEMINI_HOSTED, init=False)

    def __post_init__(self) -> None:
        if self.model is not None and not self.model.strip():
            raise ConfigValidationError("model must be non-empty when provided")
        if self.api_key is not None and not self.api_key.strip():
            raise ConfigValidationError("api_key must be non-empty when provided")


@dataclass(frozen=True)
class VertexStandardConfig:
    """Vertex AI Standard Mode configuration using Application Default Credentials."""

    project: str
    location: str
    model: str | None = None
    kind: ModelBackendKind = field(default=ModelBackendKind.VERTEX_STANDARD, init=False)

    def __post_init__(self) -> None:
        if not self.project.strip():
            raise ConfigValidationError("VertexStandardConfig.project must be non-empty")
        if not self.location.strip():
            raise ConfigValidationError("VertexStandardConfig.location must be non-empty")
        if self.model is not None and not self.model.strip():
            raise ConfigValidationError("model must be non-empty when provided")


@dataclass(frozen=True)
class VertexExpressConfig:
    """Vertex AI Express Mode configuration using an Express API key."""

    api_key: str
    model: str | None = None
    kind: ModelBackendKind = field(default=ModelBackendKind.VERTEX_EXPRESS, init=False)

    def __post_init__(self) -> None:
        if not self.api_key.strip():
            raise ConfigValidationError("VertexExpressConfig.api_key must be non-empty")
        if self.model is not None and not self.model.strip():
            raise ConfigValidationError("model must be non-empty when provided")


@dataclass(frozen=True)
class LiteRTLocalConfig:
    """Managed on-device LiteRT-LM model configuration (zero cloud credentials)."""

    model_path: str
    backend: Literal["gpu", "npu"] = "gpu"
    enable_speculative_decoding: bool = False
    cache_dir: str | None = None
    port: int = 0
    download_if_missing: bool = False
    kind: ModelBackendKind = field(default=ModelBackendKind.LITERT_LOCAL, init=False)

    def __post_init__(self) -> None:
        if not self.model_path.strip():
            raise ConfigValidationError("LiteRTLocalConfig.model_path must be non-empty")
        if self.backend not in ("gpu", "npu"):
            raise ConfigValidationError(
                f"LiteRTLocalConfig.backend must be 'gpu' or 'npu'; got {self.backend!r}"
            )
        if self.port < 0 or self.port > 65535:
            raise ConfigValidationError(f"LiteRTLocalConfig.port out of range: {self.port}")

    def resolved_model_path(self) -> str:
        """Expand user home prefixes since LiteRTAgentConfig requires absolute paths."""
        return os.path.abspath(os.path.expanduser(self.model_path))

    def resolved_cache_dir(self) -> str | None:
        if self.cache_dir is None:
            return None
        return os.path.abspath(os.path.expanduser(self.cache_dir))


@dataclass(frozen=True)
class LocalOpenAIConfig:
    """External local OpenAI-compatible server configuration (Ollama / LM Studio)."""

    model: str
    base_url: str = "http://localhost:11434/v1"
    lightweight: bool = True
    kind: ModelBackendKind = field(default=ModelBackendKind.LOCAL_OPENAI, init=False)

    def __post_init__(self) -> None:
        if not self.model.strip():
            raise ConfigValidationError("LocalOpenAIConfig.model must be non-empty")
        parsed = urlparse(self.base_url)
        if parsed.scheme not in ("http", "https") or not parsed.netloc:
            raise ConfigValidationError(
                f"LocalOpenAIConfig.base_url must be a valid HTTP(S) URL; got {self.base_url!r}"
            )


BackendConfig = Union[
    GeminiHostedConfig,
    VertexStandardConfig,
    VertexExpressConfig,
    LiteRTLocalConfig,
    LocalOpenAIConfig,
]


@dataclass(frozen=True)
class HuntMcpServerConfig:
    """Stdio MCP server wiring to the Rust ``hunt-mcp`` binary."""

    name: str = "hunt_mcp"
    command: str = "hunt-mcp"
    args: tuple[str, ...] = ("--stdio",)
    enabled_tools: tuple[str, ...] | None = None
    disabled_tools: tuple[str, ...] | None = None

    def __post_init__(self) -> None:
        _validate_identifier(self.name, "HuntMcpServerConfig.name")
        if not self.command.strip():
            raise ConfigValidationError("HuntMcpServerConfig.command must be non-empty")
        if self.enabled_tools is not None and self.disabled_tools is not None:
            raise ConfigValidationError(
                "HuntMcpServerConfig.enabled_tools and disabled_tools are mutually exclusive"
            )
        for tool in self.enabled_tools or ():
            _validate_identifier(tool, "enabled_tools entry")
        for tool in self.disabled_tools or ():
            _validate_identifier(tool, "disabled_tools entry")

    def with_enabled_tools(self, tools: Sequence[str]) -> HuntMcpServerConfig:
        """Return a scoped copy exposing only the specified allowlisted MCP tools."""
        return HuntMcpServerConfig(
            name=self.name,
            command=self.command,
            args=self.args,
            enabled_tools=tuple(tools),
            disabled_tools=None,
        )

    def to_sdk_server(self) -> Any:
        """Construct a ``google.antigravity.types.McpStdioServer`` instance."""
        try:
            from google.antigravity import types
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to build live MCP server configs."
            ) from exc

        kwargs: dict[str, Any] = {
            "name": self.name,
            "command": self.command,
            "args": list(self.args),
        }
        if self.enabled_tools is not None:
            kwargs["enabled_tools"] = list(self.enabled_tools)
        elif self.disabled_tools is not None:
            kwargs["disabled_tools"] = list(self.disabled_tools)
        return types.McpStdioServer(**kwargs)


@dataclass(frozen=True)
class SafetyPolicySpec:
    """Declarative HuntOS safety policy specification.

    All core guardrails are fail-closed and cannot be disabled through config.
    """

    deny_by_default: bool = True
    forbid_captcha_bypass: bool = True
    require_confirmation_for_outbound: bool = True
    enforce_recruiter_lock: bool = True
    enforce_rolling_company_caps: bool = True
    stop_before_submit: bool = True
    read_only_mcp_tools: tuple[str, ...] = READ_ONLY_MCP_TOOLS
    confirmation_required_mcp_tools: tuple[str, ...] = CONFIRMATION_REQUIRED_MCP_TOOLS
    denied_tools: tuple[str, ...] = DEFAULT_DENIED_TOOLS
    coordination_mcp_tools: tuple[str, ...] = COORDINATION_MCP_TOOLS
    practice_mcp_tools: tuple[str, ...] = PRACTICE_MCP_TOOLS

    def __post_init__(self) -> None:
        if not self.deny_by_default:
            raise ConfigValidationError("SafetyPolicySpec.deny_by_default cannot be disabled")
        if not self.forbid_captcha_bypass:
            raise ConfigValidationError("SafetyPolicySpec.forbid_captcha_bypass cannot be disabled")
        if not self.require_confirmation_for_outbound:
            raise ConfigValidationError(
                "SafetyPolicySpec.require_confirmation_for_outbound cannot be disabled"
            )
        if not self.enforce_recruiter_lock:
            raise ConfigValidationError(
                "SafetyPolicySpec.enforce_recruiter_lock cannot be disabled"
            )
        if not self.enforce_rolling_company_caps:
            raise ConfigValidationError(
                "SafetyPolicySpec.enforce_rolling_company_caps cannot be disabled"
            )
        if not self.stop_before_submit:
            raise ConfigValidationError("SafetyPolicySpec.stop_before_submit cannot be disabled")

        for tool in self.read_only_mcp_tools:
            _validate_identifier(tool, "read_only_mcp_tools entry")
        for tool in self.confirmation_required_mcp_tools:
            _validate_identifier(tool, "confirmation_required_mcp_tools entry")
        for tool in self.denied_tools:
            _validate_identifier(tool, "denied_tools entry")

        read_set = set(self.read_only_mcp_tools)
        confirm_set = set(self.confirmation_required_mcp_tools)
        denied_set = set(self.denied_tools)

        coordination = set(self.coordination_mcp_tools)
        if not coordination.issubset(COORDINATION_MCP_TOOLS):
            raise ConfigValidationError("Only declared board tools can be coordination tools")
        if not read_set.issubset(READ_ONLY_MCP_TOOLS):
            raise ConfigValidationError("Only declared read-only tools can run as read-only")
        practice = set(self.practice_mcp_tools)
        if not practice.issubset(PRACTICE_MCP_TOOLS):
            raise ConfigValidationError("Only declared assessment tools can be practice tools")
        if practice & (confirm_set | denied_set):
            raise ConfigValidationError("Practice tools cannot also require approval or be denied")
        if coordination & (confirm_set | denied_set):
            raise ConfigValidationError("Coordination tools cannot also require approval or be denied")
        if read_set & confirm_set:
            raise ConfigValidationError(
                f"Tools cannot be both read-only and confirmation-required: {sorted(read_set & confirm_set)}"
            )
        if (read_set | confirm_set) & denied_set:
            overlap = sorted((read_set | confirm_set) & denied_set)
            raise ConfigValidationError(f"Denied tools overlap allowed/ask sets: {overlap}")
        if "send_outbound_message" not in confirm_set and "send_outbound_message" not in denied_set:
            raise ConfigValidationError(
                "send_outbound_message must be in confirmation_required_mcp_tools or denied_tools"
            )

    def policy_summary_lines(self) -> tuple[str, ...]:
        """Human- and prompt-readable summary of enforced safety invariants."""
        return (
            "Default-deny tool execution: only explicitly allowlisted hunt_mcp tools may run.",
            "Never bypass, solve, compute, or circumvent CAPTCHAs, proof-of-work, or anti-bot gates.",
            "Enforce RecruiterLock exclusivity and rolling CompanyPolicy application caps before drafting.",
            "Always pause before final submission (Stop-Before-Submit) and require explicit user confirmation before any outbound action.",
            "Never fabricate career facts, metrics, dates, or credentials outside the verified FactGraph.",
        )

    def to_sdk_policies(
        self,
        sdk_mcp_server: Any,
        approval_handler: ApprovalHandler | None = None,
    ) -> list[Any]:
        """Translate this policy spec into Google Antigravity SDK policy rules."""
        try:
            from google.antigravity.hooks import policy
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to build live SDK safety policies."
            ) from exc

        handler = approval_handler or _fail_closed_approval_handler
        rules: list[Any] = [policy.deny_all()]
        for tool_name in self.denied_tools:
            rules.append(policy.deny(tool_name))
        allowed = self.read_only_mcp_tools + self.coordination_mcp_tools + self.practice_mcp_tools
        if allowed:
            rules.append(policy.allow(sdk_mcp_server, list(allowed)))
        if self.confirmation_required_mcp_tools:
            rules.append(
                policy.ask_user(
                    sdk_mcp_server,
                    list(self.confirmation_required_mcp_tools),
                    handler=handler,
                )
            )
        return rules


@dataclass(frozen=True)
class OrchestratorConfig:
    """Top-level configuration for the HuntOS Antigravity SDK sidecar."""

    backend: BackendConfig = field(default_factory=GeminiHostedConfig)
    mcp_server: HuntMcpServerConfig = field(default_factory=HuntMcpServerConfig)
    safety: SafetyPolicySpec = field(default_factory=SafetyPolicySpec)
    workspaces: tuple[str, ...] = ()
    max_subagent_depth: int = 2

    def __post_init__(self) -> None:
        if self.max_subagent_depth < 1 or self.max_subagent_depth > 4:
            raise ConfigValidationError(
                f"max_subagent_depth must be between 1 and 4; got {self.max_subagent_depth}"
            )

    def build_sdk_config(
        self,
        *,
        system_instructions: str,
        mcp_server_override: HuntMcpServerConfig | None = None,
        subagents: Sequence[Any] = (),
        allowed_subagents: Sequence[str] | None = None,
        approval_handler: ApprovalHandler | None = None,
    ) -> Any:
        """Build a concrete Google Antigravity SDK AgentConfig for the selected backend."""
        try:
            from google.antigravity import (
                LiteRTAgentConfig,
                LocalAgentConfig,
                LocalOpenAIAgentConfig,
                types,
            )
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to instantiate SDK agent configurations."
            ) from exc

        effective_mcp = mcp_server_override or self.mcp_server
        sdk_mcp = effective_mcp.to_sdk_server()
        sdk_policies = self.safety.to_sdk_policies(sdk_mcp, approval_handler=approval_handler)

        capabilities_kwargs: dict[str, Any] = {
            "enable_subagents": bool(subagents),
            "max_subagent_depth": self.max_subagent_depth,
        }
        if allowed_subagents is not None:
            capabilities_kwargs["allowed_subagents"] = list(allowed_subagents)

        common_kwargs: dict[str, Any] = {
            "system_instructions": system_instructions,
            "mcp_servers": [sdk_mcp],
            "policies": sdk_policies,
            "capabilities": types.CapabilitiesConfig(**capabilities_kwargs),
        }
        if subagents:
            common_kwargs["subagents"] = list(subagents)
        if self.workspaces:
            common_kwargs["workspaces"] = list(self.workspaces)

        backend = self.backend
        if isinstance(backend, GeminiHostedConfig):
            if backend.model is not None:
                common_kwargs["model"] = backend.model
            if backend.api_key is not None:
                common_kwargs["api_key"] = backend.api_key
            return LocalAgentConfig(**common_kwargs)

        if isinstance(backend, VertexStandardConfig):
            common_kwargs["vertex"] = True
            common_kwargs["project"] = backend.project
            common_kwargs["location"] = backend.location
            if backend.model is not None:
                common_kwargs["model"] = backend.model
            return LocalAgentConfig(**common_kwargs)

        if isinstance(backend, VertexExpressConfig):
            common_kwargs["vertex"] = True
            common_kwargs["api_key"] = backend.api_key
            if backend.model is not None:
                common_kwargs["model"] = backend.model
            return LocalAgentConfig(**common_kwargs)

        if isinstance(backend, LiteRTLocalConfig):
            litert_kwargs: dict[str, Any] = {
                "model_path": backend.resolved_model_path(),
                "backend": backend.backend,
                "enable_speculative_decoding": backend.enable_speculative_decoding,
                "port": backend.port,
                "download_if_missing": backend.download_if_missing,
                **common_kwargs,
            }
            cache_dir = backend.resolved_cache_dir()
            if cache_dir is not None:
                litert_kwargs["cache_dir"] = cache_dir
            return LiteRTAgentConfig(**litert_kwargs)

        if isinstance(backend, LocalOpenAIConfig):
            cfg = LocalOpenAIAgentConfig(
                model=backend.model,
                base_url=backend.base_url,
                **common_kwargs,
            )
            return cfg.lightweight() if backend.lightweight else cfg

        raise ConfigValidationError(f"Unsupported backend config: {type(backend).__name__}")
