"""Offline unit tests for HuntOS Accessible Tool-Calling Career Guide Harness."""

from __future__ import annotations

import io
import json
import unittest
from collections.abc import Mapping
from typing import Any

from hunt_orchestrator.career_guide import (
    CAREER_GUIDE_TOOLS,
    QUICK_START_PROMPTS,
    CareerGuideHarness,
    extract_citation_keys,
    main,
)


class CareerGuideHarnessTests(unittest.TestCase):
    def _sample_context(self) -> dict[str, Any]:
        return {
            "summary": {
                "submitted_total": 12,
                "queued": 4,
                "interviews": 2,
                "average_mastery_pct": 33,
                "total_modules": 6,
            },
            "deadlines": [
                {"title": "Clinic Coordinator Phone Screen", "due_at": "2026-12-20T15:00:00Z"}
            ],
            "modules": [
                {
                    "title": "Job Search & ATS Basics in Plain English",
                    "plain_english_summary": "How ATS portals read resumes.",
                    "track": "general_career",
                    "mastery_pct": 33,
                }
            ],
            "applications": [
                {"company": "Mercy Health", "role": "Front Desk Coordinator", "status": "queued"}
            ],
        }

    def test_tool_declarations_and_quick_start_prompts_are_well_formed(self) -> None:
        names = {t["name"] for t in CAREER_GUIDE_TOOLS}
        self.assertEqual(
            names,
            {
                "navigate_app",
                "search_workspace",
                "summarize_next_steps",
                "explain_concept",
                "create_study_guide",
                "prepare_application_checklist",
            },
        )
        self.assertGreaterEqual(len(QUICK_START_PROMPTS), 5)

    def test_walkthrough_and_next_steps_invoke_real_tools_and_navigation_actions(self) -> None:
        harness = CareerGuideHarness(context=self._sample_context(), env={})
        resp = harness.handle_message("Walk me through HuntOS — I have no tech background.")
        self.assertEqual(resp["mode"], "local_tool_harness")
        tool_names = [t["tool"] for t in resp["tool_calls"]]
        self.assertIn("summarize_next_steps", tool_names)
        tabs = [a["tab"] for a in resp["ui_actions"]]
        self.assertIn("prep", tabs)
        self.assertIn("ats-keywords", resp["citations_used"])
        self.assertIn("eeoc-rights", resp["citations_used"])

    def test_explain_concept_produces_verified_citations_for_non_stem_and_technical_topics(self) -> None:
        harness = CareerGuideHarness(context=self._sample_context(), env={})

        hipaa = harness.handle_message("Explain HIPAA minimum necessary in plain English")
        self.assertIn("hhs-hipaa", hipaa["citations_used"])
        self.assertEqual(hipaa["tool_calls"][0]["tool"], "explain_concept")

        gpu = harness.handle_message("Explain CUDA shared memory tiling")
        self.assertIn("cuda-memory", gpu["citations_used"])

    def test_create_study_guide_tailors_non_stem_professions_and_attaches_quiz(self) -> None:
        harness = CareerGuideHarness(context=self._sample_context(), env={})
        resp = harness.handle_message("Build a beginner study guide for a Medical Front Desk Coordinator role.")
        self.assertEqual(resp["tool_calls"][0]["tool"], "create_study_guide")
        created = resp["created_module"]
        self.assertIsNotNone(created)
        assert created is not None
        self.assertEqual(created["track"], "healthcare_ops")
        self.assertEqual(created["difficulty"], "beginner")
        self.assertEqual(len(created["quiz"]), 3)
        self.assertTrue(extract_citation_keys(created["body_markdown"]))
        self.assertTrue(any(a["tab"] == "prep" for a in resp["ui_actions"]))

        # Warehouse/logistics maps to trades_operations with OSHA citation
        wh_harness = CareerGuideHarness(context=self._sample_context(), env={})
        wh_resp = wh_harness.handle_message("Build a study guide for a Warehouse Logistics Coordinator")
        self.assertEqual(wh_resp["created_module"]["track"], "trades_operations")
        self.assertIn("osha-safety", extract_citation_keys(wh_resp["created_module"]["body_markdown"]))

    def test_gemini_live_tool_calling_loop_executes_function_calls_and_returns_cited_reply(self) -> None:
        calls_seen: list[dict[str, Any]] = []

        def fake_transport(
            url: str,
            headers: Mapping[str, str],
            body: bytes,
            timeout: float,
        ) -> tuple[int, bytes]:
            del url, timeout
            self.assertEqual(headers["x-goog-api-key"], "synthetic-gemini-key")
            payload = json.loads(body.decode("utf-8"))
            calls_seen.append(payload)
            if len(calls_seen) == 1:
                return (
                    200,
                    json.dumps(
                        {
                            "candidates": [
                                {
                                    "content": {
                                        "parts": [
                                            {
                                                "functionCall": {
                                                    "name": "summarize_next_steps",
                                                    "args": {},
                                                }
                                            },
                                            {
                                                "functionCall": {
                                                    "name": "navigate_app",
                                                    "args": {
                                                        "tab": "prep",
                                                        "reason": "Practice STAR stories before your phone screen.",
                                                    },
                                                }
                                            },
                                        ]
                                    }
                                }
                            ]
                        }
                    ).encode("utf-8"),
                )
            return (
                200,
                json.dumps(
                    {
                        "candidates": [
                            {
                                "content": {
                                    "parts": [
                                        {
                                            "text": (
                                                "You have 1 upcoming deadline! Open Interview Prep to "
                                                "practice STAR stories [cite:star-method]."
                                            )
                                        }
                                    ]
                                }
                            }
                        ]
                    }
                ).encode("utf-8"),
            )

        harness = CareerGuideHarness(
            context=self._sample_context(),
            env={"GEMINI_API_KEY": "synthetic-gemini-key"},
            http_transport=fake_transport,
        )
        resp = harness.handle_message("What should I do next?")
        self.assertEqual(resp["mode"], "gemini_tool_harness")
        self.assertEqual(len(calls_seen), 2)
        self.assertEqual([t["tool"] for t in resp["tool_calls"]], ["summarize_next_steps", "navigate_app"])
        self.assertEqual(resp["ui_actions"][0]["tab"], "prep")
        self.assertIn("star-method", resp["citations_used"])

    def test_cli_stdin_stdout_roundtrip(self) -> None:
        stdin = io.StringIO(
            json.dumps(
                {
                    "message": "Prepare an application checklist for Mercy Health",
                    "context": self._sample_context(),
                    "demo_mode": True,
                }
            )
        )
        stdout = io.StringIO()
        stderr = io.StringIO()
        rc = main(stdin=stdin, stdout=stdout, stderr=stderr)
        self.assertEqual(rc, 0, stderr.getvalue())
        parsed = json.loads(stdout.getvalue())
        self.assertEqual(parsed["mode"], "demo_tool_harness")
        self.assertEqual(parsed["tool_calls"][0]["tool"], "prepare_application_checklist")
        self.assertIn("ats-keywords", parsed["citations_used"])


if __name__ == "__main__":
    unittest.main()
