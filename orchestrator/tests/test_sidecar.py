"""Unit and stdio integration tests for the HuntOS Antigravity SDK sidecar layer."""

from __future__ import annotations

import asyncio
import io
import json
import os
import sys
import tempfile
import unittest
from dataclasses import dataclass
from typing import Any
from unittest.mock import patch

from hunt_orchestrator.config import ALL_DECLARED_MCP_TOOLS
from hunt_orchestrator.mcp_client import McpProtocolError

from hunt_orchestrator import (
    EventStreamEmitter,
    HuntMcpStdioClient,
    PauseReason,
    SafetyGateEnforcer,
    SafetyPauseEvent,
    SafetyPauseHalted,
    ThoughtEvent,
    TokenUsageEvent,
    ToolCallEvent,
    ToolResultEvent,
    stream_sdk_response,
)

# Minimal newline-delimited JSON-RPC 2.0 MCP mock server executed in a real child process.
_MOCK_MCP_SERVER_SCRIPT = r"""
import json, sys

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "notifications/initialized":
        continue
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock-hunt-mcp", "version": "0.1.0"},
            },
        }
    elif method == "ping":
        resp = {"jsonrpc": "2.0", "id": req_id, "result": {}}
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "list_opportunities",
                        "description": "List opportunities",
                        "inputSchema": {"type": "object", "properties": {}},
                    },
                    {
                        "name": "upsert_opportunity",
                        "description": "Upsert opportunity (human approval required)",
                        "inputSchema": {"type": "object", "properties": {}},
                    },
                ]
            },
        }
    elif method == "tools/call":
        params = msg.get("params", {})
        name = params.get("name")
        args = params.get("arguments", {})
        if name == "list_opportunities":
            payload = {"status": "ok", "count": 2, "opportunities": ["opp-1", "opp-2"]}
        elif name == "upsert_opportunity" and not args.get("human_approved"):
            payload = {
                "status": "paused",
                "pause_reason": "HUMAN_APPROVAL_REQUIRED",
                "tool": name,
                "message": "Explicit human approval is required before mutating store",
            }
        else:
            payload = {"status": "ok", "tool": name, "accepted": True}
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": json.dumps(payload)}],
                "isError": False,
            },
        }
    else:
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"unknown method {method}"},
        }
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"""


@dataclass
class _FakeToolCall:
    name: str
    arguments: dict[str, Any]
    result: Any
    ok: bool = True


class _FakeSdkResponse:
    def __init__(
        self,
        *,
        thoughts: list[str],
        tool_calls: list[_FakeToolCall],
        usage: dict[str, int],
        final_text: str,
    ) -> None:
        self.thoughts = thoughts
        self.tool_calls = tool_calls
        self.usage = usage
        self._final_text = final_text

    async def text(self) -> str:
        return self._final_text


class SafetyGateEnforcerTests(unittest.TestCase):
    def test_enforcer_halts_fail_closed_on_every_pause_reason(self) -> None:
        enforcer = SafetyGateEnforcer()

        structured_cases: list[tuple[PauseReason, dict[str, Any]]] = [
            (
                PauseReason.CAPTCHA,
                {"status": "paused", "pause_reason": "CAPTCHA", "message": "Cloudflare Turnstile shown"},
            ),
            (
                PauseReason.LOGIN_REQUIRED,
                {"status": "paused", "pause_reason": "LOGIN_REQUIRED", "message": "Workday session expired"},
            ),
            (
                PauseReason.UNCONFIRMED_QUESTION,
                {
                    "status": "paused",
                    "pause_reason": "UNCONFIRMED_QUESTION",
                    "message": "Unknown visa sponsorship question",
                },
            ),
            (
                PauseReason.RECRUITER_LOCK,
                {
                    "status": "paused",
                    "pause_reason": "RECRUITER_LOCK",
                    "message": "Active warm agency lock on company",
                },
            ),
            (
                PauseReason.POLICY_CAP_EXCEEDED,
                {
                    "status": "paused",
                    "pause_reason": "POLICY_CAP_EXCEEDED",
                    "message": "Rolling 30-day cap reached (3/3)",
                },
            ),
            (
                PauseReason.STOP_BEFORE_SUBMIT,
                {
                    "status": "paused",
                    "pause_reason": "STOP_BEFORE_SUBMIT",
                    "message": "Draft filled and ready for human click",
                },
            ),
            (
                PauseReason.HUMAN_APPROVAL_REQUIRED,
                {
                    "status": "paused",
                    "pause_reason": "HUMAN_APPROVAL_REQUIRED",
                    "message": "Mutating tool requires explicit approval",
                },
            ),
        ]

        for expected_reason, payload in structured_cases:
            with self.subTest(reason=expected_reason.value):
                buf = io.StringIO()
                emitter = EventStreamEmitter(stream=buf)
                with self.assertRaises(SafetyPauseHalted) as ctx:
                    enforcer.check_or_halt(payload, role="hunt_safe_drafting", emitter=emitter)
                self.assertEqual(ctx.exception.event.reason, expected_reason)
                lines = [json.loads(line) for line in buf.getvalue().splitlines() if line.strip()]
                self.assertEqual(len(lines), 1)
                self.assertEqual(lines[0]["event_type"], "safety_pause")
                self.assertEqual(lines[0]["reason"], expected_reason.value)
                self.assertTrue(lines[0]["action_required"])

    def test_enforcer_detects_browser_text_signals_and_ignores_benign_payloads(self) -> None:
        enforcer = SafetyGateEnforcer()

        with self.assertRaises(SafetyPauseHalted) as ctx:
            enforcer.check_or_halt(
                {"browser_signal": "Page blocked by hCaptcha verify you are human challenge"},
                role="hunt_safe_drafting",
            )
        self.assertEqual(ctx.exception.event.reason, PauseReason.CAPTCHA)

        # Benign payload must not trigger a pause.
        enforcer.check_or_halt(
            {"status": "ok", "count": 5, "message": "Discovered 5 verified openings"},
            role="hunt_discovery",
        )


class EventStreamEmitterTests(unittest.TestCase):
    def test_streams_ordered_ndjson_and_redacts_secrets(self) -> None:
        buf = io.StringIO()
        received: list[Any] = []
        emitter = EventStreamEmitter(stream=buf, subscribers=[received.append])

        synthetic_secret = "sk-" + "0123456789abcdefghij"
        events = [
            ThoughtEvent(role="hunt_discovery", text="Checking ATS boards"),
            ToolCallEvent(
                role="hunt_discovery",
                tool_name="search_ats_openings",
                arguments_redacted={
                    "board": "example",
                    "api_key": "should-not-leak",
                    "nested": {"authorization": "Bearer secret-header", "raw": synthetic_secret},
                },
            ),
            ToolResultEvent(
                role="hunt_discovery",
                tool_name="search_ats_openings",
                ok=True,
                summary="Found 3 openings",
            ),
            TokenUsageEvent(
                role="hunt_discovery",
                input_tokens=420,
                output_tokens=115,
                total_tokens=535,
            ),
            SafetyPauseEvent(
                role="hunt_safe_drafting",
                reason=PauseReason.STOP_BEFORE_SUBMIT,
                detail="Draft complete; awaiting manual review",
                action_required="Review fields and submit manually",
            ),
        ]

        for event in events:
            emitter.emit(event)

        self.assertEqual(len(received), 5)
        raw_lines = [line for line in buf.getvalue().splitlines() if line.strip()]
        self.assertEqual(len(raw_lines), 5)
        parsed = [json.loads(line) for line in raw_lines]

        self.assertEqual(
            [item["event_type"] for item in parsed],
            ["thought", "tool_call", "tool_result", "token_usage", "safety_pause"],
        )

        # Verify secret redaction in serialized NDJSON.
        serialized = buf.getvalue()
        self.assertNotIn("should-not-leak", serialized)
        self.assertNotIn("secret-header", serialized)
        self.assertNotIn(synthetic_secret, serialized)
        self.assertEqual(parsed[1]["arguments_redacted"]["api_key"], "[REDACTED]")
        self.assertEqual(parsed[1]["arguments_redacted"]["nested"]["authorization"], "[REDACTED]")
        self.assertEqual(parsed[1]["arguments_redacted"]["nested"]["raw"], "[REDACTED]")
        self.assertEqual(parsed[3]["total_tokens"], 535)
        self.assertEqual(parsed[4]["reason"], "STOP_BEFORE_SUBMIT")

    def test_stream_sdk_response_emits_telemetry_and_halts_on_pause(self) -> None:
        buf = io.StringIO()
        emitter = EventStreamEmitter(stream=buf)
        ok_response = _FakeSdkResponse(
            thoughts=["Checking company policy", "Evaluating openings"],
            tool_calls=[
                _FakeToolCall(
                    name="check_company_policy",
                    arguments={"company": "nvidia"},
                    result={"status": "allow"},
                )
            ],
            usage={"input_tokens": 100, "output_tokens": 40, "total_tokens": 140},
            final_text="Ready to proceed.",
        )

        text = asyncio.run(
            stream_sdk_response(ok_response, role="hunt_discovery", emitter=emitter)
        )
        self.assertEqual(text, "Ready to proceed.")
        types = [json.loads(line)["event_type"] for line in buf.getvalue().splitlines() if line.strip()]
        self.assertEqual(types, ["thought", "thought", "tool_call", "tool_result", "token_usage"])

        # Tool result carrying a safety pause must halt before returning.
        paused_buf = io.StringIO()
        paused_emitter = EventStreamEmitter(stream=paused_buf)
        paused_response = _FakeSdkResponse(
            thoughts=["Attempting draft"],
            tool_calls=[
                _FakeToolCall(
                    name="prepare_application_draft",
                    arguments={"company": "tower-research-capital"},
                    result={
                        "status": "paused",
                        "pause_reason": "RECRUITER_LOCK",
                        "message": "Warm agency recruiter lock active",
                    },
                )
            ],
            usage={"input_tokens": 50, "output_tokens": 10, "total_tokens": 60},
            final_text="Should not be reached",
        )
        with self.assertRaises(SafetyPauseHalted) as ctx:
            asyncio.run(
                stream_sdk_response(
                    paused_response,
                    role="hunt_safe_drafting",
                    emitter=paused_emitter,
                )
            )
        self.assertEqual(ctx.exception.event.reason, PauseReason.RECRUITER_LOCK)


class HuntMcpStdioClientTests(unittest.TestCase):
    def test_stdio_client_roundtrip_pause_enforcement_and_clean_exit(self) -> None:
        buf = io.StringIO()
        emitter = EventStreamEmitter(stream=buf)
        client = HuntMcpStdioClient(
            [sys.executable, "-u", "-c", _MOCK_MCP_SERVER_SCRIPT],
            role="hunt_safe_drafting",
            emitter=emitter,
        )

        with client:
            proc = client.process
            self.assertIsNotNone(proc)
            self.assertIsNotNone(client.server_info)
            assert client.server_info is not None
            self.assertEqual(client.server_info["name"], "mock-hunt-mcp")

            self.assertEqual(client.ping(), {})

            tools = client.list_tools()
            self.assertEqual([t.name for t in tools], ["list_opportunities", "upsert_opportunity"])

            listed = client.call_tool("list_opportunities", {})
            self.assertTrue(listed.ok)
            self.assertEqual(listed.payload["count"], 2)

            # Unapproved mutating call returns paused -> SafetyGateEnforcer halts!
            with self.assertRaises(SafetyPauseHalted) as ctx:
                client.call_tool("upsert_opportunity", {"id": "opp-3"})
            self.assertEqual(ctx.exception.event.reason, PauseReason.HUMAN_APPROVAL_REQUIRED)

            # Approved mutating call succeeds cleanly.
            approved = client.call_tool(
                "upsert_opportunity", {"id": "opp-3", "human_approved": True}
            )
            self.assertTrue(approved.ok)
            self.assertTrue(approved.payload["accepted"])

        # Child process must be cleanly terminated with zero leak.
        assert proc is not None
        self.assertIsNotNone(proc.poll())

        event_types = [
            json.loads(line)["event_type"] for line in buf.getvalue().splitlines() if line.strip()
        ]
        self.assertEqual(
            event_types,
            [
                "tool_call",
                "tool_result",
                "tool_call",
                "tool_result",
                "safety_pause",
                "tool_call",
                "tool_result",
            ],
        )

    def test_board_telemetry_omits_private_inputs_results_and_errors(self) -> None:
        private = "private-board-canary"
        buf = io.StringIO()
        emitter = EventStreamEmitter(stream=buf)
        client = HuntMcpStdioClient.from_db(emitter=emitter)
        raw = {"content": [{"type": "text", "text": private}], "isError": True}
        with patch.object(client, "_request", return_value=raw):
            result = client.call_tool("board_post", {"body": private, "topic": private})
            self.assertTrue(result.is_error)
            self.assertEqual(result.text, private)
        with patch.object(client, "_request", side_effect=McpProtocolError(private)):
            with self.assertRaises(McpProtocolError) as error:
                client.call_tool("board_status")
            self.assertNotIn(private, str(error.exception))
        response = _FakeSdkResponse(
            thoughts=[private], usage={}, final_text="done",
            tool_calls=[
                _FakeToolCall("board_read", {}, {"messages": [{"body": private}]}),
                _FakeToolCall("mcp__hunt_mcp__board_claim", {"note": private},
                              {"status": "paused", "message": private, "action_required": private}, False),
            ],
        )
        with self.assertRaises(SafetyPauseHalted) as pause:
            asyncio.run(stream_sdk_response(response, role="test", emitter=emitter))
        self.assertNotIn(private, str(pause.exception))
        self.assertNotIn(private, buf.getvalue())
        self.assertNotIn(private, repr(emitter.events))
        self.assertIn("board_read", buf.getvalue())

    def test_live_rust_hunt_mcp_binary_when_env_set(self) -> None:
        hunt_mcp_bin = os.environ.get("HUNT_MCP_BIN")
        if not hunt_mcp_bin:
            self.skipTest("Set HUNT_MCP_BIN to run live Rust hunt-mcp stdio integration check")

        buf = io.StringIO()
        emitter = EventStreamEmitter(stream=buf)
        with tempfile.TemporaryDirectory(prefix="hunt-mcp-py-e2e-") as tmp_dir:
            db_path = os.path.join(tmp_dir, "hunt.db")
            with HuntMcpStdioClient.from_db(
                db_path=db_path,
                binary=hunt_mcp_bin,
                board_db_path=os.path.join(tmp_dir, "board.db"),
                role="hunt_safe_drafting",
                emitter=emitter,
            ) as client:
                self.assertEqual(client.ping(), {})
                tools = client.list_tools()
                tool_names = [t.name for t in tools]
                self.assertEqual(len(tool_names), len(ALL_DECLARED_MCP_TOOLS))
                self.assertCountEqual(tool_names, ALL_DECLARED_MCP_TOOLS)
                self.assertTrue(all(name.isidentifier() for name in tool_names))

                for agent in ("sender", "reader"):
                    self.assertTrue(client.call_tool("board_join", {
                        "agent": agent, "harness": "python", "role": "test",
                    }).ok)
                private = "local-only-message"
                self.assertTrue(client.call_tool("board_post", {
                    "from": "sender", "topic": "test", "body": private,
                }).ok)
                messages = client.call_tool("board_read", {"agent": "reader"})
                self.assertEqual(messages.payload["messages"][0]["body"], private)
                claim = {"agent": "reader", "resources": ["task:test"]}
                self.assertTrue(client.call_tool("board_claim", {**claim, "note": private}).ok)
                self.assertEqual(client.call_tool("board_status").payload["claims"][0]["note"], private)
                self.assertTrue(client.call_tool("board_release", claim).ok)
                self.assertNotIn(private, buf.getvalue())

                sample_opp = {
                    "id": "nvidia-jr2029015",
                    "company": "NVIDIA",
                    "role": "Senior Compiler Engineer",
                    "reqId": "JR2029015",
                    "ats": "Workday",
                    "track": "GPU & Silicon",
                    "location": "Santa Clara, CA",
                    "remoteEligible": True,
                    "compensation": "$157.5k-$299k",
                    "resume": "resume-nvidia-gpu-cuda.pdf",
                    "url": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite",
                    "wave": "NVIDIA Wave 1",
                    "status": "queued",
                    "appliedDate": None,
                    "submittedVia": "pending",
                    "notes": "Live Python-to-Rust MCP stdio check",
                }

                with self.assertRaises(SafetyPauseHalted) as ctx:
                    client.call_tool("upsert_opportunity", {"opportunity": sample_opp})
                self.assertEqual(ctx.exception.event.reason, PauseReason.HUMAN_APPROVAL_REQUIRED)

                approved = client.call_tool(
                    "upsert_opportunity",
                    {"opportunity": sample_opp, "human_approved": True},
                )
                self.assertTrue(approved.ok)

                listed = client.call_tool("list_opportunities", {})
                self.assertTrue(listed.ok)


if __name__ == "__main__":
    unittest.main()
