"""Multi-agent role specifications and runner wired to ``hunt-mcp``."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from enum import Enum
from typing import Any

from hunt_orchestrator.config import (
    ALL_DECLARED_MCP_TOOLS,
    CONFIRMATION_REQUIRED_MCP_TOOLS,
    COORDINATION_MCP_TOOLS,
    PRACTICE_MCP_TOOLS,
    ApprovalHandler,
    ConfigValidationError,
    OrchestratorConfig,
    SdkUnavailableError,
)
from hunt_orchestrator.events import (
    EventStreamEmitter,
    SafetyGateEnforcer,
    ThoughtEvent,
    TokenUsageEvent,
    ToolCallEvent,
    ToolResultEvent,
    is_board_telemetry,
)
from hunt_orchestrator.mcp_client import HuntMcpStdioClient


class AgentRole(str, Enum):
    """Specialized HuntOS workflow roles orchestrated via Google Antigravity SDK."""

    DISCOVERY = "discovery"
    TAILORING = "tailoring"
    SAFE_DRAFTING = "safe_drafting"
    EMAIL_RECONCILIATION = "email_reconciliation"
    INTERVIEW_PREP = "interview_prep"


@dataclass(frozen=True)
class RoleSpec:
    """Declarative definition for one specialized HuntOS agent role."""

    role: AgentRole
    name: str
    description: str
    system_instructions: str
    enabled_mcp_tools: tuple[str, ...]
    requires_human_gate: bool
    allowed_subagents: tuple[str, ...] = ()

    def __post_init__(self) -> None:
        if not self.name or not self.name.isidentifier():
            raise ConfigValidationError(
                f"RoleSpec.name must be a valid Python identifier; got {self.name!r}"
            )
        if not self.enabled_mcp_tools:
            raise ConfigValidationError(f"Role {self.name!r} must enable at least one hunt_mcp tool")
        unknown = [t for t in self.enabled_mcp_tools if t not in ALL_DECLARED_MCP_TOOLS]
        if unknown:
            raise ConfigValidationError(
                f"Role {self.name!r} references undeclared hunt_mcp tools: {unknown}"
            )
        mutating = set(self.enabled_mcp_tools) & set(CONFIRMATION_REQUIRED_MCP_TOOLS)
        if mutating and not self.requires_human_gate:
            raise ConfigValidationError(
                f"Role {self.name!r} accesses confirmation-required tools {sorted(mutating)} "
                "and must set requires_human_gate=True"
            )


DEFAULT_ROLE_SPECS: dict[AgentRole, RoleSpec] = {
    AgentRole.DISCOVERY: RoleSpec(
        role=AgentRole.DISCOVERY,
        name="hunt_discovery",
        description=(
            "Discovers live multi-ATS openings, verifies HTTP-200 liveness, and filters out "
            "duplicate or policy-blocked requisitions."
        ),
        system_instructions=(
            "You are the HuntOS Discovery Specialist. Query ATS boards strictly via hunt_mcp "
            "tools, verify HTTP-200 liveness, check RecruiterLock and rolling CompanyPolicy caps, "
            "and exclude any duplicate requisitions. Never bypass CAPTCHAs or anti-bot gates."
        ),
        enabled_mcp_tools=(
            *COORDINATION_MCP_TOOLS,
            "search_ats_openings",
            "verify_opening_liveness",
            "check_company_policy",
            "check_recruiter_lock",
            "check_candidate_home_dedupe",
            "list_opportunities",
        ),
        requires_human_gate=False,
    ),
    AgentRole.TAILORING: RoleSpec(
        role=AgentRole.TAILORING,
        name="hunt_tailoring",
        description=(
            "Produces fact-checked, deterministic 1-page tailored resumes grounded strictly "
            "in the verified FactGraph."
        ),
        system_instructions=(
            "You are the HuntOS Fact-Checked Resume Tailoring Specialist. Read verified claims "
            "exclusively from get_fact_graph, tailor only by selection, ordering, and truthful "
            "phrasing, compile via compile_tailored_resume, and verify strictly 1 US Letter page "
            "and clean ATS text via verify_resume_pdf. Never fabricate companies, dates, metrics, "
            "or skills."
        ),
        enabled_mcp_tools=(
            *COORDINATION_MCP_TOOLS,
            "get_opportunity",
            "get_fact_graph",
            "compile_tailored_resume",
            "verify_resume_pdf",
        ),
        requires_human_gate=True,
    ),
    AgentRole.SAFE_DRAFTING: RoleSpec(
        role=AgentRole.SAFE_DRAFTING,
        name="hunt_safe_drafting",
        description=(
            "Prepares policy-compliant application drafts with Candidate Home deduplication "
            "and mandatory Stop-Before-Submit human approval."
        ),
        system_instructions=(
            "You are the HuntOS Safe Drafting Agent. Before preparing any draft, verify "
            "check_recruiter_lock, check_company_policy, and check_candidate_home_dedupe. "
            "Never guess answers to ambiguous screening questions, never bypass CAPTCHAs or "
            "anti-bot challenges, and always pause before final submission (Stop-Before-Submit) "
            "for explicit human confirmation."
        ),
        enabled_mcp_tools=(
            *COORDINATION_MCP_TOOLS,
            "get_opportunity",
            "check_company_policy",
            "check_recruiter_lock",
            "check_candidate_home_dedupe",
            "verify_resume_pdf",
            "prepare_application_draft",
            "record_application_submission",
        ),
        requires_human_gate=True,
    ),
    AgentRole.EMAIL_RECONCILIATION: RoleSpec(
        role=AgentRole.EMAIL_RECONCILIATION,
        name="hunt_email_reconciliation",
        description=(
            "Classifies inbox receipts, interview invites, rejections, and recruiter threads "
            "and reconciles OpportunityId state transitions without leaking PII."
        ),
        system_instructions=(
            "You are the HuntOS Email Reconciliation Agent. Inspect inbox events through "
            "list_inbox_events, bind receipts, interview invites, rejections, and recruiter locks "
            "to the matching OpportunityId via reconcile_email_event, and never emit personal "
            "contact details, tokens, or recruiter PII into public notes."
        ),
        enabled_mcp_tools=(
            *COORDINATION_MCP_TOOLS,
            "list_opportunities",
            "get_opportunity",
            "list_inbox_events",
            "reconcile_email_event",
        ),
        requires_human_gate=True,
    ),
    AgentRole.INTERVIEW_PREP: RoleSpec(
        role=AgentRole.INTERVIEW_PREP,
        name="hunt_interview_prep",
        description=(
            "Assembles exact-resume-bound company dossiers and technical/behavioral interview "
            "preparation packs."
        ),
        system_instructions=(
            "You are the HuntOS Interview Prep Specialist. Bind the exact submitted resume "
            "provenance, verified FactGraph items, and target job requirements into a structured "
            "InterviewPack via save_interview_pack. Ground all talking points strictly in verified "
            "career evidence."
        ),
        enabled_mcp_tools=(
            *COORDINATION_MCP_TOOLS,
            "get_opportunity",
            "get_fact_graph",
            "get_interview_pack",
            "save_interview_pack",
            *PRACTICE_MCP_TOOLS,
        ),
        requires_human_gate=True,
    ),
}


class HuntOrchestrator:
    """Coordinates HuntOS multi-agent workflows over the Google Antigravity SDK."""

    def __init__(
        self,
        config: OrchestratorConfig,
        role_specs: Mapping[AgentRole, RoleSpec] | None = None,
    ) -> None:
        self._config = config
        self._role_specs: dict[AgentRole, RoleSpec] = dict(role_specs or DEFAULT_ROLE_SPECS)
        missing_roles = [role for role in AgentRole if role not in self._role_specs]
        if missing_roles:
            raise ConfigValidationError(
                f"HuntOrchestrator is missing required role specs: {[r.value for r in missing_roles]}"
            )

    @property
    def config(self) -> OrchestratorConfig:
        return self._config

    def role_spec(self, role: AgentRole) -> RoleSpec:
        return self._role_specs[role]

    def list_roles(self) -> tuple[AgentRole, ...]:
        return tuple(self._role_specs.keys())

    def compose_system_instructions(self, role: AgentRole) -> str:
        """Combine role instructions with immutable HuntOS safety policy invariants."""
        spec = self.role_spec(role)
        safety_block = "\n".join(
            f"- {line}" for line in self._config.safety.policy_summary_lines()
        )
        return f"{spec.system_instructions}\n\nNon-negotiable HuntOS safety invariants:\n{safety_block}"

    def build_sdk_subagents(self) -> list[Any]:
        """Build Google Antigravity SDK ``SubagentConfig`` entries for all roles."""
        try:
            from google.antigravity import types
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to construct SDK SubagentConfig instances."
            ) from exc

        subagents: list[Any] = []
        for spec in self._role_specs.values():
            cap_kwargs: dict[str, Any] = {
                "agent_behavior": types.AgentBehavior.AUTONOMOUS,
            }
            if spec.allowed_subagents:
                cap_kwargs["allowed_subagents"] = list(spec.allowed_subagents)
            subagents.append(
                types.SubagentConfig(
                    name=spec.name,
                    description=spec.description,
                    capabilities=types.SubagentCapabilities(**cap_kwargs),
                )
            )
        return subagents

    def build_role_sdk_config(
        self,
        role: AgentRole,
        *,
        approval_handler: ApprovalHandler | None = None,
    ) -> Any:
        """Build a least-privilege SDK AgentConfig scoped strictly to one role's MCP tools."""
        spec = self.role_spec(role)
        scoped_mcp = self._config.mcp_server.with_enabled_tools(spec.enabled_mcp_tools)
        return self._config.build_sdk_config(
            system_instructions=self.compose_system_instructions(role),
            mcp_server_override=scoped_mcp,
            approval_handler=approval_handler,
        )

    def open_mcp_client(
        self,
        role: AgentRole,
        *,
        db_path: str = ":memory:",
        board_db_path: str | None = None,
        binary: str | None = None,
        fact_graph: str | None = None,
        emitter: EventStreamEmitter | None = None,
        safety_gate: SafetyGateEnforcer | None = None,
    ) -> HuntMcpStdioClient:
        """Create a role-scoped ``HuntMcpStdioClient`` wired to telemetry and safety gates."""
        spec = self.role_spec(role)
        resolved_bin = binary or self._config.mcp_server.command
        policy = self._config.safety
        permitted = (
            policy.read_only_mcp_tools + policy.coordination_mcp_tools
            + policy.confirmation_required_mcp_tools
        )
        return HuntMcpStdioClient.from_db(
            db_path=db_path,
            board_db_path=board_db_path,
            binary=resolved_bin,
            fact_graph=fact_graph,
            role=spec.name,
            enabled_tools=tuple(tool for tool in spec.enabled_mcp_tools if tool in permitted),
            emitter=emitter,
            safety_gate=safety_gate,
        )

    async def run_role(
        self,
        role: AgentRole,
        prompt: str,
        *,
        approval_handler: ApprovalHandler | None = None,
    ) -> str:
        """Execute a single role workflow through the Google Antigravity SDK Agent."""
        if not prompt.strip():
            raise ConfigValidationError("prompt must be non-empty")

        try:
            from google.antigravity import Agent
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to execute live HuntOS agent workflows."
            ) from exc

        sdk_config = self.build_role_sdk_config(role, approval_handler=approval_handler)
        async with Agent(config=sdk_config) as agent:
            response = await agent.chat(prompt)
            return str(await response.text())

    async def run_role_with_stream(
        self,
        role: AgentRole,
        prompt: str,
        *,
        emitter: EventStreamEmitter,
        approval_handler: ApprovalHandler | None = None,
        safety_gate: SafetyGateEnforcer | None = None,
    ) -> str:
        """Execute a role workflow and stream typed NDJSON telemetry to ``emitter``."""
        if not prompt.strip():
            raise ConfigValidationError("prompt must be non-empty")

        spec = self.role_spec(role)
        enforcer = safety_gate or SafetyGateEnforcer()
        emitter.emit(ThoughtEvent(role=spec.name, text=f"Starting {spec.name} workflow."))

        try:
            from google.antigravity import Agent
        except ImportError as exc:
            raise SdkUnavailableError(
                "Install 'google-antigravity' to execute live HuntOS agent workflows."
            ) from exc

        sdk_config = self.build_role_sdk_config(role, approval_handler=approval_handler)
        async with Agent(config=sdk_config) as agent:
            response = await agent.chat(prompt)
            return await stream_sdk_response(
                response,
                role=spec.name,
                emitter=emitter,
                safety_gate=enforcer,
            )


async def stream_sdk_response(
    response: Any,
    *,
    role: str,
    emitter: EventStreamEmitter,
    safety_gate: SafetyGateEnforcer | None = None,
) -> str:
    """Emit structured telemetry from an SDK (or test-double) response object.

    Inspects thoughts, tool calls, tool results, and token usage when exposed by the
    response object, checks every tool result against ``SafetyGateEnforcer``, and returns
    the final text output.
    """
    enforcer = safety_gate or SafetyGateEnforcer()

    tool_calls = getattr(response, "tool_calls", None)
    calls = tool_calls if isinstance(tool_calls, (list, tuple)) else ()
    names = [
        str(getattr(call, "name", None) or (call.get("name") if isinstance(call, Mapping) else "unknown"))
        for call in calls
    ]
    # Free-form thoughts can quote a board message verbatim.
    thoughts = getattr(response, "thoughts", None)
    if thoughts is not None and not any(map(is_board_telemetry, names)):
        if hasattr(thoughts, "__aiter__"):
            async for chunk in thoughts:
                text = str(chunk).strip()
                if text:
                    emitter.emit(ThoughtEvent(role=role, text=text))
        elif isinstance(thoughts, (list, tuple)):
            for chunk in thoughts:
                text = str(chunk).strip()
                if text:
                    emitter.emit(ThoughtEvent(role=role, text=text))

    if calls:
        for call, tool_name in zip(calls, names, strict=True):
            raw_args = getattr(call, "arguments", None)
            if raw_args is None and isinstance(call, Mapping):
                raw_args = call.get("arguments", {})
            args_map = raw_args if isinstance(raw_args, Mapping) else {}
            emitter.emit(
                ToolCallEvent(
                    role=role,
                    tool_name=tool_name,
                    arguments_redacted=dict(args_map),
                )
            )

            result_val = getattr(call, "result", None)
            if result_val is None and isinstance(call, Mapping):
                result_val = call.get("result")
            if result_val is not None:
                ok = bool(getattr(call, "ok", True)) if not isinstance(call, Mapping) else bool(call.get("ok", True))
                summary = str(result_val)[:160]
                emitter.emit(
                    ToolResultEvent(
                        role=role,
                        tool_name=tool_name,
                        ok=ok,
                        summary=summary,
                    )
                )
                enforcer.check_or_halt(result_val, role=role, emitter=emitter, tool_name=tool_name)

    usage = getattr(response, "usage", None)
    if usage is not None:
        if isinstance(usage, Mapping):
            inp = int(usage.get("input_tokens", 0))
            out = int(usage.get("output_tokens", 0))
            tot = int(usage.get("total_tokens", inp + out))
        else:
            inp = int(getattr(usage, "input_tokens", 0))
            out = int(getattr(usage, "output_tokens", 0))
            tot = int(getattr(usage, "total_tokens", inp + out))
        emitter.emit(
            TokenUsageEvent(
                role=role,
                input_tokens=inp,
                output_tokens=out,
                total_tokens=tot,
            )
        )

    text_attr = getattr(response, "text", None)
    if callable(text_attr):
        maybe_text = text_attr()
        if hasattr(maybe_text, "__await__"):
            return str(await maybe_text)
        return str(maybe_text)
    return str(text_attr or "")
