"""Offline unit tests for HuntOS orchestrator config, MCP wiring, and safety invariants."""

from __future__ import annotations

import os
import unittest
from unittest.mock import Mock, patch

from hunt_orchestrator import (
    CONFIRMATION_REQUIRED_MCP_TOOLS,
    COORDINATION_MCP_TOOLS,
    McpClientError,
    PRACTICE_MCP_TOOLS,
    DEFAULT_ROLE_SPECS,
    READ_ONLY_MCP_TOOLS,
    AgentRole,
    ConfigValidationError,
    GeminiHostedConfig,
    HuntMcpServerConfig,
    HuntOrchestrator,
    LiteRTLocalConfig,
    LocalOpenAIConfig,
    ModelBackendKind,
    OrchestratorConfig,
    RoleSpec,
    SafetyPolicySpec,
    VertexExpressConfig,
    VertexStandardConfig,
)


class BoardPolicyTests(unittest.TestCase):
    def test_sdk_allows_only_reads_and_coordination_without_approval(self) -> None:
        hooks = Mock()
        server = object()
        with patch.dict("sys.modules", {"google.antigravity.hooks": hooks}):
            SafetyPolicySpec().to_sdk_policies(server)
        hooks.policy.allow.assert_called_once_with(
            server, list(READ_ONLY_MCP_TOOLS + COORDINATION_MCP_TOOLS + PRACTICE_MCP_TOOLS)
        )
        self.assertEqual(hooks.policy.ask_user.call_args.args, (server, list(CONFIRMATION_REQUIRED_MCP_TOOLS)))

    def test_coordination_is_exact_and_does_not_expand_discovery_permissions(self) -> None:
        expected = (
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
        self.assertCountEqual(COORDINATION_MCP_TOOLS, expected)
        self.assertEqual(SafetyPolicySpec().coordination_mcp_tools, COORDINATION_MCP_TOOLS)
        for spec in DEFAULT_ROLE_SPECS.values():
            self.assertTrue(set(expected).issubset(spec.enabled_mcp_tools))
            self.assertNotIn("send_outbound_message", spec.enabled_mcp_tools)
        discovery = DEFAULT_ROLE_SPECS[AgentRole.DISCOVERY]
        self.assertFalse(discovery.requires_human_gate)
        client = HuntOrchestrator(OrchestratorConfig(backend=GeminiHostedConfig())).open_mcp_client(
            AgentRole.DISCOVERY
        )
        for name in (*CONFIRMATION_REQUIRED_MCP_TOOLS, "board_delete", "board_*"):
            with self.subTest(name=name):
                with self.assertRaises(ConfigValidationError):
                    SafetyPolicySpec(coordination_mcp_tools=(name,))
                with self.assertRaisesRegex(McpClientError, "not enabled"):
                    client.call_tool(name, {"human_approved": True})


class PracticePolicyTests(unittest.TestCase):
    def test_assessment_tools_are_local_practice_and_cannot_be_reclassified(self) -> None:
        self.assertEqual(
            PRACTICE_MCP_TOOLS,
            (
                "assessment_start_session",
                "assessment_submit_response",
                "assessment_get_report",
                "assessment_list_history",
            ),
        )
        prep = DEFAULT_ROLE_SPECS[AgentRole.INTERVIEW_PREP]
        self.assertTrue(set(PRACTICE_MCP_TOOLS).issubset(prep.enabled_mcp_tools))
        for name in ("send_outbound_message", "board_post"):
            with self.subTest(name=name):
                with self.assertRaises(ConfigValidationError):
                    SafetyPolicySpec(practice_mcp_tools=(name,))
        with self.assertRaises(ConfigValidationError):
            SafetyPolicySpec(
                confirmation_required_mcp_tools=(
                    *CONFIRMATION_REQUIRED_MCP_TOOLS,
                    "assessment_submit_response",
                )
            )


class BackendConfigTests(unittest.TestCase):
    def test_hosted_gemini_defaults(self) -> None:
        cfg = GeminiHostedConfig()
        self.assertEqual(cfg.kind, ModelBackendKind.GEMINI_HOSTED)
        self.assertIsNone(cfg.api_key)

    def test_vertex_standard_and_express(self) -> None:
        std = VertexStandardConfig(project="demo-project", location="us-central1")
        self.assertEqual(std.kind, ModelBackendKind.VERTEX_STANDARD)
        with self.assertRaises(ConfigValidationError):
            VertexStandardConfig(project="", location="us-central1")

        exp = VertexExpressConfig(api_key="express-key-placeholder")
        self.assertEqual(exp.kind, ModelBackendKind.VERTEX_EXPRESS)
        with self.assertRaises(ConfigValidationError):
            VertexExpressConfig(api_key="   ")

    def test_litert_local_expands_home_and_validates_backend(self) -> None:
        cfg = LiteRTLocalConfig(
            model_path="~/.litert-lm/models/gemma4-26b/model.litertlm",
            backend="gpu",
            enable_speculative_decoding=True,
        )
        self.assertEqual(cfg.kind, ModelBackendKind.LITERT_LOCAL)
        resolved = cfg.resolved_model_path()
        self.assertTrue(os.path.isabs(resolved))
        self.assertNotIn("~", resolved)

        with self.assertRaises(ConfigValidationError):
            LiteRTLocalConfig(model_path="/tmp/model.litertlm", backend="cpu")  # type: ignore[arg-type]

    def test_local_openai_validates_url(self) -> None:
        cfg = LocalOpenAIConfig(model="gemma4:26b", base_url="http://localhost:11434/v1")
        self.assertEqual(cfg.kind, ModelBackendKind.LOCAL_OPENAI)
        with self.assertRaises(ConfigValidationError):
            LocalOpenAIConfig(model="gemma4:26b", base_url="ftp://localhost:11434/v1")


class McpAndSafetyPolicyTests(unittest.TestCase):
    def test_mcp_server_mutually_exclusive_filters_and_identifiers(self) -> None:
        server = HuntMcpServerConfig()
        scoped = server.with_enabled_tools(["list_opportunities", "check_recruiter_lock"])
        self.assertEqual(scoped.enabled_tools, ("list_opportunities", "check_recruiter_lock"))
        self.assertIsNone(scoped.disabled_tools)

        with self.assertRaises(ConfigValidationError):
            HuntMcpServerConfig(
                enabled_tools=("list_opportunities",),
                disabled_tools=("send_outbound_message",),
            )
        with self.assertRaises(ConfigValidationError):
            HuntMcpServerConfig(name="hunt-mcp")

    def test_safety_policy_invariants_cannot_be_weakened(self) -> None:
        default_policy = SafetyPolicySpec()
        self.assertTrue(default_policy.deny_by_default)
        self.assertIn("run_command", default_policy.denied_tools)
        self.assertIn("send_outbound_message", default_policy.confirmation_required_mcp_tools)

        for flag in (
            "deny_by_default",
            "forbid_captcha_bypass",
            "require_confirmation_for_outbound",
            "enforce_recruiter_lock",
            "enforce_rolling_company_caps",
            "stop_before_submit",
        ):
            with self.subTest(flag=flag):
                with self.assertRaises(ConfigValidationError):
                    SafetyPolicySpec(**{flag: False})

    def test_safety_policy_rejects_overlapping_tool_sets(self) -> None:
        with self.assertRaises(ConfigValidationError):
            SafetyPolicySpec(
                read_only_mcp_tools=("list_opportunities", "prepare_application_draft"),
                confirmation_required_mcp_tools=CONFIRMATION_REQUIRED_MCP_TOOLS,
            )
        with self.assertRaises(ConfigValidationError):
            SafetyPolicySpec(
                read_only_mcp_tools=READ_ONLY_MCP_TOOLS,
                confirmation_required_mcp_tools=("send_outbound_message",),
                denied_tools=("run_command", "list_opportunities"),
            )


class RunnerRoleTests(unittest.TestCase):
    def test_all_five_roles_are_registered_and_policy_grounded(self) -> None:
        orchestrator = HuntOrchestrator(OrchestratorConfig())
        self.assertEqual(
            set(orchestrator.list_roles()),
            {
                AgentRole.DISCOVERY,
                AgentRole.TAILORING,
                AgentRole.SAFE_DRAFTING,
                AgentRole.EMAIL_RECONCILIATION,
                AgentRole.INTERVIEW_PREP,
            },
        )

        # Discovery is strictly read-only; mutating roles require human confirmation gates.
        self.assertFalse(orchestrator.role_spec(AgentRole.DISCOVERY).requires_human_gate)
        for role in (
            AgentRole.TAILORING,
            AgentRole.SAFE_DRAFTING,
            AgentRole.EMAIL_RECONCILIATION,
            AgentRole.INTERVIEW_PREP,
        ):
            self.assertTrue(orchestrator.role_spec(role).requires_human_gate)

        draft_prompt = orchestrator.compose_system_instructions(AgentRole.SAFE_DRAFTING)
        self.assertIn("Stop-Before-Submit", draft_prompt)
        self.assertIn("RecruiterLock", draft_prompt)
        self.assertIn("CAPTCHA", draft_prompt)

    def test_role_spec_rejects_mutating_tools_without_human_gate(self) -> None:
        with self.assertRaises(ConfigValidationError):
            RoleSpec(
                role=AgentRole.SAFE_DRAFTING,
                name="unsafe_drafter",
                description="Invalid role missing human gate.",
                system_instructions="Draft applications.",
                enabled_mcp_tools=("prepare_application_draft",),
                requires_human_gate=False,
            )

    def test_orchestrator_rejects_incomplete_role_map(self) -> None:
        partial = {AgentRole.DISCOVERY: DEFAULT_ROLE_SPECS[AgentRole.DISCOVERY]}
        with self.assertRaises(ConfigValidationError):
            HuntOrchestrator(OrchestratorConfig(), role_specs=partial)


if __name__ == "__main__":
    unittest.main()
