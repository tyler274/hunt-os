"""Offline unit tests for HuntOS Swarm Co-Pilot chat module."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
import unittest
import urllib.error
from pathlib import Path
from typing import Any

from hunt_orchestrator.swarm_chat import (
    DEFAULT_GEMINI_MODEL,
    SwarmChatUpstreamError,
    SwarmChatValidationError,
    main,
    parse_gemini_chat_response,
    redact_secrets,
    run_swarm_chat,
)


class _FakeHttpResponse:
    def __init__(self, body: bytes) -> None:
        self._body = body

    def read(self) -> bytes:
        return self._body

    def __enter__(self) -> _FakeHttpResponse:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> bool:
        return False


def _forbid_network(*_args: Any, **_kwargs: Any) -> Any:
    raise AssertionError("Network call must not occur in demo or fallback mode")


_SAMPLE_SUMMARY = {
    "total_records": 423,
    "submitted_total": 195,
    "interviews": 4,
    "queued": 187,
    "threads_count": 11,
    "practice_problems_count": 9,
}


class FallbackAndDemoModeTests(unittest.TestCase):
    def test_local_context_fallback_without_gemini_key_surfaces_exact_db_metrics(self) -> None:
        res = run_swarm_chat(
            {
                "message": "Summarize today's progress and next deadlines",
                "db_summary": _SAMPLE_SUMMARY,
                "recent_interviews": [
                    {"company": "Acme Silicon", "role": "Senior Rust Systems Engineer", "stage": "Technical Screen"}
                ],
                "recent_threads": [
                    {"company_slug": "acme-silicon", "counterpart_label": "Technical Recruiter", "channel": "email"}
                ],
                "demo_mode": False,
            },
            environ={},
            urlopen=_forbid_network,
        )
        data = res.to_dict()
        self.assertEqual(data["mode"], "local_context_fallback")
        self.assertIn("423 total tracked roles", data["reply"])
        self.assertIn("195 submitted", data["reply"])
        self.assertIn("4 active interviews", data["reply"])
        self.assertIn("187 queued", data["reply"])
        self.assertIn("Acme Silicon", data["reply"])
        self.assertIn("GEMINI_API_KEY", data["reply"])
        self.assertGreaterEqual(len(data["suggested_actions"]), 2)

    def test_demo_mode_returns_demo_fallback_with_zero_network_calls(self) -> None:
        res = run_swarm_chat(
            {
                "message": "Prep me for my next active interview",
                "db_summary": _SAMPLE_SUMMARY,
                "recent_interviews": ["Northstar Systems — Staff Infrastructure Engineer"],
                "recent_threads": [],
                "demo_mode": True,
            },
            environ={"GEMINI_API_KEY": "should-not-be-called-in-demo"},
            urlopen=_forbid_network,
        )
        data = res.to_dict()
        self.assertEqual(data["mode"], "demo_fallback")
        self.assertIn("Northstar Systems", data["reply"])
        self.assertIn("Practice Lab", data["reply"])
        self.assertGreaterEqual(len(data["suggested_actions"]), 2)

    def test_intent_specific_fallback_paths(self) -> None:
        queue_res = run_swarm_chat(
            {"message": "Prioritize highest-fit queued roles", "db_summary": _SAMPLE_SUMMARY},
            environ={},
            urlopen=_forbid_network,
        )
        self.assertIn("hunt check-policy", queue_res.reply)

        improve_res = run_swarm_chat(
            {"message": "Propose a PR improvement for swarm hub", "db_summary": _SAMPLE_SUMMARY},
            environ={},
            urlopen=_forbid_network,
        )
        self.assertIn("PR review", improve_res.reply)


class GeminiLiveAndRedactionTests(unittest.TestCase):
    def test_mocked_gemini_http_response_parsing_and_request_contract(self) -> None:
        captured: dict[str, Any] = {}
        model_json = {
            "reply": (
                "You have 4 active interviews out of 195 submitted roles. "
                "Prioritize your Acme Silicon technical screen prep pack before triaging the 187 queued roles."
            ),
            "suggested_actions": [
                "Open the Acme Silicon resume-bound Interview Pack",
                "Run a 20-minute Rust drill in Practice Lab",
                "Run `hunt check-policy` on top 5 queued systems roles",
            ],
        }
        envelope = {
            "candidates": [
                {
                    "content": {
                        "parts": [{"text": f"```json\n{json.dumps(model_json)}\n```"}]
                    }
                }
            ]
        }

        def fake_urlopen(req: Any, timeout: float = 0.0) -> _FakeHttpResponse:
            captured["url"] = req.full_url
            captured["method"] = req.get_method()
            captured["headers"] = dict(req.header_items())
            captured["body"] = json.loads(req.data.decode("utf-8"))
            captured["timeout"] = timeout
            return _FakeHttpResponse(json.dumps(envelope).encode("utf-8"))

        res = run_swarm_chat(
            {
                "message": "What should I focus on first today?",
                "db_summary": _SAMPLE_SUMMARY,
                "recent_interviews": ["Acme Silicon — Technical Screen"],
                "recent_threads": ["Acme Silicon — Recruiter"],
                "demo_mode": False,
            },
            environ={"GEMINI_API_KEY": "synthetic-gemini-secret-123"},
            urlopen=fake_urlopen,
        )

        self.assertEqual(res.mode, "gemini_live")
        self.assertIn("4 active interviews", res.reply)
        self.assertEqual(len(res.suggested_actions), 3)

        self.assertEqual(
            captured["url"],
            f"https://generativelanguage.googleapis.com/v1beta/models/{DEFAULT_GEMINI_MODEL}:generateContent",
        )
        self.assertNotIn("synthetic-gemini-secret-123", captured["url"])
        self.assertEqual(captured["method"], "POST")
        headers_lower = {k.lower(): v for k, v in captured["headers"].items()}
        self.assertEqual(headers_lower.get("x-goog-api-key"), "synthetic-gemini-secret-123")
        self.assertEqual(
            captured["body"]["generationConfig"]["responseMimeType"],
            "application/json",
        )
        user_prompt = captured["body"]["contents"][0]["parts"][0]["text"]
        self.assertIn('"total_records": 423', user_prompt)
        self.assertIn("Acme Silicon", user_prompt)

    def test_secret_redacting_error_handling_never_leaks_keys_or_csrf_tokens(self) -> None:
        api_key = "synthetic-gemini-key-xyz987"
        csrf_token = "synthetic-ag-csrf-token-555"

        def failing_urlerror(_req: Any, timeout: float = 0.0) -> Any:
            raise urllib.error.URLError(
                f"dial failed x-goog-api-key={api_key} csrf={csrf_token} ?key={api_key}"
            )

        with self.assertRaises(SwarmChatUpstreamError) as ctx:
            run_swarm_chat(
                {"message": "Status check", "db_summary": _SAMPLE_SUMMARY},
                environ={
                    "GEMINI_API_KEY": api_key,
                    "ANTIGRAVITY_CSRF_TOKEN": csrf_token,
                },
                urlopen=failing_urlerror,
            )

        err_msg = str(ctx.exception)
        self.assertNotIn(api_key, err_msg)
        self.assertNotIn(csrf_token, err_msg)
        self.assertIn("[REDACTED]", err_msg)

        # Also verify direct redaction helper on authorization headers & query params
        redacted = redact_secrets(
            f"Authorization: Bearer {api_key} https://example.test/api?token={csrf_token}",
            [api_key, csrf_token],
        )
        self.assertNotIn(api_key, redacted)
        self.assertNotIn(csrf_token, redacted)

    def test_malformed_gemini_responses_and_validation_errors_fail_closed(self) -> None:
        with self.assertRaises(SwarmChatValidationError):
            run_swarm_chat({"message": "   "}, environ={}, urlopen=_forbid_network)
        with self.assertRaises(SwarmChatValidationError):
            run_swarm_chat(
                {"message": "hello", "db_summary": {"total_records": -1}},
                environ={},
                urlopen=_forbid_network,
            )
        with self.assertRaises(SwarmChatValidationError):
            run_swarm_chat(
                {"message": "hello", "db_summary": _SAMPLE_SUMMARY},
                environ={"GEMINI_API_KEY": "k", "GEMINI_MODEL": "../bad/model"},
                urlopen=_forbid_network,
            )

        for bad_body in (
            b"not-json",
            json.dumps({"candidates": []}).encode("utf-8"),
            json.dumps(
                {"candidates": [{"content": {"parts": [{"text": "{}"}]}}]}
            ).encode("utf-8"),
        ):
            with self.assertRaises(SwarmChatUpstreamError):
                parse_gemini_chat_response(bad_body)


class CliRoundtripTests(unittest.TestCase):
    def test_cli_exit_codes_and_redacted_stderr(self) -> None:
        # 1. Demo CLI success -> exit 0
        out = io.StringIO()
        err = io.StringIO()
        rc = main(
            ["--demo"],
            stdin=io.StringIO(
                json.dumps({"message": "Summarize progress", "db_summary": _SAMPLE_SUMMARY})
            ),
            stdout=out,
            stderr=err,
            environ={},
            urlopen=_forbid_network,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(err.getvalue(), "")
        parsed = json.loads(out.getvalue())
        self.assertEqual(parsed["mode"], "demo_fallback")

        # 2. Empty message -> validation_error exit 2
        out_bad = io.StringIO()
        err_bad = io.StringIO()
        rc_bad = main(
            [],
            stdin=io.StringIO(json.dumps({"message": ""})),
            stdout=out_bad,
            stderr=err_bad,
            environ={},
            urlopen=_forbid_network,
        )
        self.assertEqual(rc_bad, 2)
        self.assertEqual(json.loads(err_bad.getvalue())["code"], "validation_error")

        # 3. Upstream HTTP error -> exit 1 with secret redacted
        secret = "synthetic-secret-cli-777"

        def fail_http(req: Any, timeout: float = 0.0) -> Any:
            raise urllib.error.HTTPError(
                url=req.full_url,
                code=502,
                msg=f"upstream rejected {secret}",
                hdrs=None,  # type: ignore[arg-type]
                fp=None,
            )

        out_up = io.StringIO()
        err_up = io.StringIO()
        rc_up = main(
            [],
            stdin=io.StringIO(
                json.dumps({"message": "Ping", "db_summary": _SAMPLE_SUMMARY})
            ),
            stdout=out_up,
            stderr=err_up,
            environ={"GEMINI_API_KEY": secret},
            urlopen=fail_http,
        )
        self.assertEqual(rc_up, 1)
        self.assertNotIn(secret, err_up.getvalue())
        self.assertEqual(json.loads(err_up.getvalue())["code"], "upstream_error")

    def test_python_module_subprocess_roundtrip(self) -> None:
        orchestrator_root = Path(__file__).resolve().parents[1]
        env = dict(os.environ)
        env["PYTHONPATH"] = str(orchestrator_root)
        env.pop("GEMINI_API_KEY", None)
        proc = subprocess.run(
            [sys.executable, "-m", "hunt_orchestrator.swarm_chat"],
            input=json.dumps(
                {
                    "message": "Summarize my active pipeline",
                    "db_summary": _SAMPLE_SUMMARY,
                    "recent_interviews": ["Example Labs — Systems Interview"],
                    "recent_threads": [],
                    "demo_mode": False,
                }
            ),
            text=True,
            capture_output=True,
            check=True,
            env=env,
            timeout=10,
        )
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["mode"], "local_context_fallback")
        self.assertIn("423 total tracked roles", payload["reply"])
        self.assertIn("Example Labs", payload["reply"])


if __name__ == "__main__":
    unittest.main()
