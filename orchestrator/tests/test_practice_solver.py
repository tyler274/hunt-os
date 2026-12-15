"""Offline unit tests for HuntOS multimodal practice screenshot analyzer & reasoning solver."""

from __future__ import annotations

import base64
import io
import json
import os
import subprocess
import sys
import unittest
import urllib.error
from pathlib import Path
from typing import Any

from hunt_orchestrator.practice_solver import (
    DEFAULT_GEMINI_MODEL,
    MAX_IMAGE_BYTES,
    UNCONFIGURED_NOTE,
    PracticeSolverUpstreamError,
    PracticeSolverValidationError,
    main,
    parse_gemini_http_response,
    solve_practice_problem,
    validate_and_parse_request,
)

# Minimal valid 1x1 PNG header bytes (base64-encoded) for offline MIME/multimodal tests.
_TINY_PNG_BYTES = (
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01"
    b"\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cc`\x00\x00"
    b"\x00\x02\x00\x01H\xaf\xa4q\x00\x00\x00\x00IEND\xaeB`\x82"
)
_TINY_PNG_B64 = base64.b64encode(_TINY_PNG_BYTES).decode("ascii")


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
    raise AssertionError("Network call must not be attempted in demo or unconfigured mode")


class ValidationTests(unittest.TestCase):
    def test_rejects_disallowed_mime_types(self) -> None:
        for bad_mime in ("application/pdf", "image/svg+xml", "image/gif", "text/plain"):
            with self.subTest(mime=bad_mime):
                with self.assertRaises(PracticeSolverValidationError):
                    validate_and_parse_request(
                        {
                            "image_base64": _TINY_PNG_B64,
                            "mime_type": bad_mime,
                            "language": "python",
                        }
                    )

    def test_rejects_oversized_image_payload(self) -> None:
        oversized_raw = b"\x00" * (MAX_IMAGE_BYTES + 1)
        oversized_b64 = base64.b64encode(oversized_raw).decode("ascii")
        with self.assertRaisesRegex(PracticeSolverValidationError, "8 MiB"):
            validate_and_parse_request(
                {
                    "image_base64": oversized_b64,
                    "mime_type": "image/png",
                    "language": "rust",
                }
            )

    def test_rejects_invalid_base64_and_missing_mime_and_empty_request(self) -> None:
        with self.assertRaises(PracticeSolverValidationError):
            validate_and_parse_request(
                {
                    "image_base64": "!!!not-valid-base64!!!",
                    "mime_type": "image/png",
                    "language": "python",
                }
            )
        with self.assertRaises(PracticeSolverValidationError):
            validate_and_parse_request(
                {
                    "image_base64": _TINY_PNG_B64,
                    "language": "python",
                }
            )
        with self.assertRaises(PracticeSolverValidationError):
            validate_and_parse_request({"language": "python", "demo_mode": False})
        with self.assertRaises(PracticeSolverValidationError):
            validate_and_parse_request(
                {"problem_text": "Two Sum", "language": "haskell"}
            )

    def test_accepts_allowlisted_mimes_and_data_uri(self) -> None:
        for mime in ("image/png", "image/jpeg", "image/webp"):
            req = validate_and_parse_request(
                {
                    "image_base64": _TINY_PNG_B64,
                    "mime_type": mime,
                    "language": "cpp",
                }
            )
            self.assertEqual(req.mime_type, mime)
            self.assertEqual(req.image_base64, _TINY_PNG_B64)
            self.assertEqual(req.language, "cpp")

        data_uri_req = validate_and_parse_request(
            {
                "image_base64": f"data:image/png;base64,{_TINY_PNG_B64}",
                "language": "rust",
            }
        )
        self.assertEqual(data_uri_req.mime_type, "image/png")
        self.assertEqual(data_uri_req.image_base64, _TINY_PNG_B64)

        with self.assertRaises(PracticeSolverValidationError):
            validate_and_parse_request(
                {
                    "image_base64": f"data:image/jpeg;base64,{_TINY_PNG_B64}",
                    "mime_type": "image/png",
                    "language": "python",
                }
            )


class DemoModeTests(unittest.TestCase):
    def test_demo_mode_returns_structured_walkthrough_for_python_rust_and_cpp(self) -> None:
        expected_markers = {
            "python": "from collections import deque",
            "rust": "use std::collections::VecDeque;",
            "cpp": "#include <deque>",
        }
        for lang, marker in expected_markers.items():
            with self.subTest(language=lang):
                res = solve_practice_problem(
                    {"language": lang, "demo_mode": True},
                    urlopen=_forbid_network,
                    environ={},
                )
                data = res.to_dict()
                self.assertEqual(data["mode"], "demo_fallback")
                self.assertEqual(data["difficulty"], "hard")
                self.assertEqual(data["category"], "arrays")
                self.assertEqual(data["time_complexity"], "O(n)")
                self.assertEqual(data["space_complexity"], "O(k)")
                self.assertGreaterEqual(len(data["reasoning_steps"]), 3)
                self.assertGreaterEqual(len(data["edge_cases"]), 3)
                self.assertIn(marker, data["solution_code"])
                self.assertEqual(len(data["suggested_test_cases"]), 3)

    def test_demo_python_solution_executes_and_passes_all_suggested_test_cases(self) -> None:
        res = solve_practice_problem(
            {"language": "python", "demo_mode": True},
            urlopen=_forbid_network,
            environ={},
        )
        for tc in res.suggested_test_cases:
            with self.subTest(label=tc.label):
                proc = subprocess.run(
                    [sys.executable, "-c", res.solution_code],
                    input=tc.input,
                    text=True,
                    capture_output=True,
                    check=True,
                    timeout=5,
                )
                self.assertEqual(proc.stdout.strip(), tc.expected_output)


class UnconfiguredModeTests(unittest.TestCase):
    def test_live_mode_without_gemini_api_key_degrades_cleanly_to_unconfigured(self) -> None:
        res = solve_practice_problem(
            {
                "image_base64": _TINY_PNG_B64,
                "mime_type": "image/png",
                "problem_text": "Given a DAG, return lexicographically smallest topological order.",
                "language": "rust",
                "demo_mode": False,
            },
            environ={},
            urlopen=_forbid_network,
        )
        data = res.to_dict()
        self.assertEqual(data["mode"], "unconfigured")
        self.assertEqual(data["note"], UNCONFIGURED_NOTE)
        self.assertIn("topological order", data["problem_summary"])
        self.assertEqual(data["solution_code"], "")
        self.assertEqual(data["suggested_test_cases"], [])


class GeminiMultimodalHttpTests(unittest.TestCase):
    def test_mocked_gemini_multimodal_request_and_json_extraction(self) -> None:
        captured: dict[str, Any] = {}
        gemini_payload = {
            "title": "Course Schedule II (Topological Sort)",
            "difficulty": "medium",
            "category": "graphs",
            "problem_summary": "Find a valid topological ordering of n courses given prerequisite pairs.",
            "reasoning_steps": [
                "Step 1: Naive DFS per node re-explores subgraphs; track indegrees instead.",
                "Step 2: Push all zero-indegree nodes into a queue (Kahn's algorithm).",
                "Step 3: Pop nodes, append to order, decrement neighbor indegrees, detect cycles if len(order) < n.",
            ],
            "time_complexity": "O(V + E)",
            "space_complexity": "O(V + E)",
            "edge_cases": ["Cycle present", "Disconnected components", "Zero prerequisites"],
            "solution_code": "print('0 1 2')\n",
            "suggested_test_cases": [
                {"label": "Sample 1", "input": "3 2\n1 0\n2 1\n", "expected_output": "0 1 2"},
                {"label": "Cycle", "input": "2 2\n0 1\n1 0\n", "expected_output": "IMPOSSIBLE"},
            ],
        }
        envelope = {
            "candidates": [
                {
                    "content": {
                        "parts": [
                            {"text": f"```json\n{json.dumps(gemini_payload)}\n```"}
                        ]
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

        res = solve_practice_problem(
            {
                "image_base64": _TINY_PNG_B64,
                "mime_type": "image/png",
                "problem_text": "Return topological order or IMPOSSIBLE.",
                "language": "python",
                "demo_mode": False,
            },
            environ={"GEMINI_API_KEY": "synthetic-test-key-000"},
            urlopen=fake_urlopen,
        )

        self.assertEqual(res.mode, "gemini_multimodal")
        self.assertEqual(res.title, "Course Schedule II (Topological Sort)")
        self.assertEqual(res.difficulty, "medium")
        self.assertEqual(res.category, "graphs")
        self.assertEqual(res.time_complexity, "O(V + E)")
        self.assertEqual(res.space_complexity, "O(V + E)")
        self.assertEqual(len(res.reasoning_steps), 3)
        self.assertEqual(len(res.suggested_test_cases), 2)
        self.assertEqual(res.suggested_test_cases[1].expected_output, "IMPOSSIBLE")

        # Verify request wire format: API key in header (never in URL), inline_data + JSON MIME.
        self.assertEqual(
            captured["url"],
            f"https://generativelanguage.googleapis.com/v1beta/models/{DEFAULT_GEMINI_MODEL}:generateContent",
        )
        self.assertNotIn("synthetic-test-key-000", captured["url"])
        self.assertEqual(captured["method"], "POST")
        header_lookup = {k.lower(): v for k, v in captured["headers"].items()}
        self.assertEqual(header_lookup.get("x-goog-api-key"), "synthetic-test-key-000")
        self.assertEqual(
            captured["body"]["generationConfig"]["responseMimeType"],
            "application/json",
        )
        user_parts = captured["body"]["contents"][0]["parts"]
        self.assertEqual(user_parts[1]["inline_data"]["mime_type"], "image/png")
        self.assertEqual(user_parts[1]["inline_data"]["data"], _TINY_PNG_B64)

    def test_malformed_gemini_responses_raise_upstream_error(self) -> None:
        bad_bodies: list[tuple[str, bytes]] = [
            ("invalid_json", b"not-json"),
            ("empty_candidates", json.dumps({"candidates": []}).encode("utf-8")),
            (
                "non_json_model_text",
                json.dumps(
                    {"candidates": [{"content": {"parts": [{"text": "plain text, not json"}]}}]}
                ).encode("utf-8"),
            ),
            (
                "missing_solution_code",
                json.dumps(
                    {
                        "candidates": [
                            {
                                "content": {
                                    "parts": [
                                        {
                                            "text": json.dumps(
                                                {
                                                    "title": "Broken",
                                                    "difficulty": "easy",
                                                    "category": "arrays",
                                                    "problem_summary": "Missing code",
                                                    "reasoning_steps": ["Step 1"],
                                                    "time_complexity": "O(n)",
                                                    "space_complexity": "O(1)",
                                                    "edge_cases": [],
                                                    "suggested_test_cases": [],
                                                }
                                            )
                                        }
                                    ]
                                }
                            }
                        ]
                    }
                ).encode("utf-8"),
            ),
            (
                "invalid_difficulty_enum",
                json.dumps(
                    {
                        "candidates": [
                            {
                                "content": {
                                    "parts": [
                                        {
                                            "text": json.dumps(
                                                {
                                                    "title": "Broken",
                                                    "difficulty": "impossible",
                                                    "category": "arrays",
                                                    "problem_summary": "Summary",
                                                    "reasoning_steps": ["Step 1"],
                                                    "time_complexity": "O(n)",
                                                    "space_complexity": "O(1)",
                                                    "edge_cases": [],
                                                    "solution_code": "pass",
                                                    "suggested_test_cases": [],
                                                }
                                            )
                                        }
                                    ]
                                }
                            }
                        ]
                    }
                ).encode("utf-8"),
            ),
        ]
        for label, body in bad_bodies:
            with self.subTest(case=label):
                with self.assertRaises(PracticeSolverUpstreamError):
                    parse_gemini_http_response(body)

    def test_http_error_does_not_leak_api_key(self) -> None:
        secret = "synthetic-secret-key-999"

        def failing_urlopen(req: Any, timeout: float = 0.0) -> Any:
            raise urllib.error.HTTPError(
                url=req.full_url,
                code=503,
                msg="Service Unavailable",
                hdrs=None,  # type: ignore[arg-type]
                fp=None,
            )

        with self.assertRaises(PracticeSolverUpstreamError) as ctx:
            solve_practice_problem(
                {"problem_text": "Invert a binary tree", "language": "python"},
                environ={"GEMINI_API_KEY": secret},
                urlopen=failing_urlopen,
            )
        self.assertIn("HTTP 503", str(ctx.exception))
        self.assertNotIn(secret, str(ctx.exception))


class CliRoundtripTests(unittest.TestCase):
    def test_main_cli_demo_and_validation_exit_codes(self) -> None:
        out = io.StringIO()
        err = io.StringIO()
        rc = main(
            ["--demo"],
            stdin=io.StringIO(json.dumps({"language": "rust"})),
            stdout=out,
            stderr=err,
            environ={},
            urlopen=_forbid_network,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(err.getvalue(), "")
        parsed = json.loads(out.getvalue())
        self.assertEqual(parsed["mode"], "demo_fallback")
        self.assertIn("VecDeque", parsed["solution_code"])

        # Validation error -> exit code 2
        out_bad = io.StringIO()
        err_bad = io.StringIO()
        rc_bad = main(
            [],
            stdin=io.StringIO(
                json.dumps({"image_base64": _TINY_PNG_B64, "mime_type": "image/bmp"})
            ),
            stdout=out_bad,
            stderr=err_bad,
            environ={},
            urlopen=_forbid_network,
        )
        self.assertEqual(rc_bad, 2)
        self.assertEqual(out_bad.getvalue(), "")
        self.assertEqual(json.loads(err_bad.getvalue())["code"], "validation_error")

    def test_python_module_invocation_stdin_stdout(self) -> None:
        orchestrator_root = Path(__file__).resolve().parents[1]
        env = dict(os.environ)
        env["PYTHONPATH"] = str(orchestrator_root)
        env.pop("GEMINI_API_KEY", None)
        proc = subprocess.run(
            [sys.executable, "-m", "hunt_orchestrator.practice_solver"],
            input=json.dumps({"problem_text": "Two Sum", "language": "cpp", "demo_mode": False}),
            text=True,
            capture_output=True,
            check=True,
            env=env,
            timeout=10,
        )
        payload = json.loads(proc.stdout)
        self.assertEqual(payload["mode"], "unconfigured")
        self.assertEqual(payload["note"], UNCONFIGURED_NOTE)


if __name__ == "__main__":
    unittest.main()
