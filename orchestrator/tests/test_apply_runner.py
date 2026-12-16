"""Offline unit tests for HuntOS Native Browser Apply Orchestrator Engine."""

from __future__ import annotations

import io
import json
import os
import sqlite3
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

try:
    from hunt_orchestrator import apply_runner as ar
except ImportError:  # Standalone staging execution inside scratch/pr23-apply/
    import apply_runner as ar  # type: ignore[no-redef]


_ONE_PAGE_PDF = (
    b"%PDF-1.4\n"
    b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n"
    b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n"
    b"3 0 obj << /Type /Page /Parent 2 0 R >> endobj\n"
    b"%%EOF\n"
)

_TWO_PAGE_PDF = (
    b"%PDF-1.4\n"
    b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n"
    b"2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n"
    b"3 0 obj << /Type /Page /Parent 2 0 R >> endobj\n"
    b"4 0 obj << /Type /Page /Parent 2 0 R >> endobj\n"
    b"%%EOF\n"
)


class _FakeBrowserDriver:
    """Deterministic in-memory browser driver for offline safety-invariant verification."""

    def __init__(
        self,
        *,
        initial_page: ar.PageSnapshot,
        after_submit: ar.PageSnapshot | None = None,
        after_code: ar.PageSnapshot | None = None,
    ) -> None:
        self.initial_page = initial_page
        self.after_submit = after_submit or initial_page
        self.after_code = after_code or self.after_submit
        self.visited_urls: list[str] = []
        self.filled: list[tuple[str, str]] = []
        self.attached: list[tuple[str, str]] = []
        self.codes_entered: list[tuple[str, str]] = []
        self.submitted_count = 0
        self.closed = False

    def goto(self, url: str) -> ar.PageSnapshot:
        self.visited_urls.append(url)
        return self.initial_page

    def fill_field(self, field: ar.FormField, value: str) -> None:
        self.filled.append((field.field_id, value))

    def attach_file(self, field: ar.FormField, file_path: Path) -> None:
        self.attached.append((field.field_id, file_path.name))

    def enter_security_code(self, selector: str, code: str) -> ar.PageSnapshot:
        self.codes_entered.append((selector, code))
        return self.after_code

    def submit_form(self, submit_selector: str | None) -> ar.PageSnapshot:
        self.submitted_count += 1
        return self.after_submit

    def close(self) -> None:
        self.closed = True


def _seed_test_db(db_path: Path) -> None:
    conn = sqlite3.connect(str(db_path))
    conn.executescript(
        """
        CREATE TABLE opportunities (
            id TEXT PRIMARY KEY,
            company_slug TEXT NOT NULL,
            company_name TEXT NOT NULL,
            role TEXT NOT NULL,
            req_id TEXT NOT NULL,
            ats TEXT NOT NULL,
            track TEXT NOT NULL,
            kind_json TEXT NOT NULL,
            location TEXT NOT NULL,
            remote_eligible INTEGER NOT NULL,
            resume TEXT NOT NULL,
            url TEXT NOT NULL,
            wave TEXT NOT NULL,
            status TEXT NOT NULL,
            applied_date TEXT,
            submitted_via TEXT NOT NULL,
            notes TEXT NOT NULL
        );

        CREATE TABLE candidate_answers (
            id TEXT PRIMARY KEY,
            category TEXT NOT NULL,
            question_pattern TEXT NOT NULL,
            answer_text TEXT NOT NULL,
            status TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            hit_count INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        """
    )
    ar.ensure_apply_tables(conn)

    conn.execute(
        """
        INSERT INTO opportunities VALUES (
            'opp-acme-gh', 'acme-systems', 'Acme Systems', 'Senior Rust Systems Engineer',
            'GH-9001', 'greenhouse', 'rust_systems', '{"kind":"full_time"}',
            'Remote US', 1, 'resume-rust.pdf',
            'https://job-boards.greenhouse.io/acmesystems/jobs/9001',
            'wave-1', 'queued', NULL, 'none', ''
        )
        """
    )
    conn.execute(
        """
        INSERT INTO opportunities VALUES (
            'opp-nimbus-ashby', 'nimbus-ai', 'Nimbus AI', 'Staff Systems Engineer',
            'ASH-404', 'ashby', 'rust_systems', '{"kind":"full_time"}',
            'San Francisco, CA', 0, 'resume-rust.pdf',
            'https://jobs.ashbyhq.com/nimbus/404',
            'wave-1', 'ready_to_submit', '2026-12-10', 'none', ''
        )
        """
    )

    conn.execute(
        """
        INSERT INTO candidate_answers VALUES (
            'ans-work-auth', 'compliance',
            'Are you legally authorized to work in the United States?',
            'Yes', 'verified', '', 2, '2026-12-15T00:00:00Z'
        )
        """
    )
    conn.execute(
        """
        INSERT INTO candidate_answers VALUES (
            'ans-unverified-draft', 'motivation',
            'What is your favorite Rust crate?',
            'Should never be used while needs_input', 'needs_input', '', 0, '2026-12-15T00:00:00Z'
        )
        """
    )
    conn.commit()
    conn.close()


def _insert_run_and_item(
    db_path: Path,
    *,
    run_id: str,
    item_id: str,
    opportunity_id: str,
    ats: str,
    apply_url: str,
    resume_path: str = "resume-rust.pdf",
    mode: str = "submit_verified",
) -> None:
    conn = sqlite3.connect(str(db_path))
    now = ar.utc_now_iso()
    conn.execute(
        """
        INSERT OR IGNORE INTO apply_runs
            (id, mode, status, total_items, confirmed_count, paused_count, failed_count, created_at, updated_at)
        VALUES (?, ?, 'queued', 1, 0, 0, 0, ?, ?)
        """,
        (run_id, mode, now, now),
    )
    conn.execute(
        """
        INSERT INTO apply_run_items
            (id, run_id, opportunity_id, ats, apply_url, resume_path, status,
             missing_questions_json, provided_code, confirmation_url, last_message, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, 'queued', '[]', NULL, NULL, '', ?)
        """,
        (item_id, run_id, opportunity_id, ats, apply_url, resume_path, now),
    )
    conn.commit()
    conn.close()


_SYNTH_ADDRESS = " ".join(("742", "Evergreen", "Synthetic", "Ln"))


def _sample_profile_dict() -> dict[str, str]:
    return {
        "first_name": "Alex",
        "last_name": "Example",
        "email": "candidate.synthetic@example.test",
        "phone": "555-019-2834",
        "location": "Phoenix, AZ",
        "linkedin_url": "https://linkedin.example.test/in/alex-example",
        "address": _SYNTH_ADDRESS,
    }


def _standard_gh_fields(extra_fields: tuple[ar.FormField, ...] = ()) -> tuple[ar.FormField, ...]:
    base = (
        ar.FormField("first_name", "first_name", "First Name", "text", required=True),
        ar.FormField("last_name", "last_name", "Last Name", "text", required=True),
        ar.FormField("email", "email", "Email", "email", required=True),
        ar.FormField("phone", "phone", "Phone", "tel", required=True),
        ar.FormField("resume", "resume", "Resume/CV", "file", required=True),
        ar.FormField(
            "q_work_auth",
            "work_auth",
            "Are you legally authorized to work in the United States?",
            "select",
            required=True,
            options=("Yes", "No"),
        ),
    )
    return base + extra_fields


class ApplyRunnerTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.db_path = self.root / "hunt.db"
        self.resume_dir = self.root / "resumes"
        self.resume_dir.mkdir()
        (self.resume_dir / "resume-rust.pdf").write_bytes(_ONE_PAGE_PDF)
        (self.resume_dir / "resume-two-pages.pdf").write_bytes(_TWO_PAGE_PDF)

        self.profile_path = self.root / "profile.local.json"
        self.profile_path.write_text(json.dumps(_sample_profile_dict()), encoding="utf-8")
        _seed_test_db(self.db_path)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _query_one(self, sql: str, params: tuple[Any, ...]) -> sqlite3.Row:
        conn = sqlite3.connect(str(self.db_path))
        conn.row_factory = sqlite3.Row
        try:
            row = conn.execute(sql, params).fetchone()
            assert row is not None
            return row
        finally:
            conn.close()

    def test_dry_run_preflight_validates_adapter_and_one_page_pdf_without_playwright(self) -> None:
        _insert_run_and_item(
            self.db_path,
            run_id="run-dry-1",
            item_id="item-dry-ok",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
            resume_path="resume-rust.pdf",
            mode="dry_run",
        )
        _insert_run_and_item(
            self.db_path,
            run_id="run-dry-1",
            item_id="item-dry-2page",
            opportunity_id="opp-nimbus-ashby",
            ats="ashby",
            apply_url="https://jobs.ashbyhq.com/nimbus/404",
            resume_path="resume-two-pages.pdf",
            mode="dry_run",
        )

        out = io.StringIO()
        err = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-dry-1",
                "--mode",
                "dry_run",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            stderr=err,
        )
        self.assertEqual(rc, 0, err.getvalue())
        events = [json.loads(line) for line in out.getvalue().splitlines() if line.strip()]
        event_names = [e["event"] for e in events]
        self.assertEqual(event_names[0], "preflight")
        self.assertEqual(event_names[-1], "run_completed")

        ok_row = self._query_one("SELECT status, last_message FROM apply_run_items WHERE id = ?", ("item-dry-ok",))
        self.assertEqual(ok_row["status"], "dry_run_ready")
        self.assertIn("greenhouse", ok_row["last_message"])

        bad_row = self._query_one("SELECT status, last_message FROM apply_run_items WHERE id = ?", ("item-dry-2page",))
        self.assertEqual(bad_row["status"], "failed")
        self.assertIn("1-page gate", bad_row["last_message"])

    def test_preflight_blocked_and_cancelled_items_never_reach_the_browser(self) -> None:
        for item_id, opp_id in (("item-blocked", "opp-acme-gh"), ("item-cancelled", "opp-nimbus-ashby")):
            _insert_run_and_item(
                self.db_path,
                run_id="run-gated",
                item_id=item_id,
                opportunity_id=opp_id,
                ats="greenhouse",
                apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
            )
        conn = sqlite3.connect(str(self.db_path))
        conn.execute(
            "UPDATE apply_run_items SET status = 'preflight_blocked', last_message = 'Pre-flight policy block' WHERE id = 'item-blocked'"
        )
        conn.execute("UPDATE apply_run_items SET status = 'cancelled' WHERE id = 'item-cancelled'")
        conn.commit()
        conn.close()

        def no_browser() -> ar.BrowserDriver:
            raise AssertionError("gated items must never open a browser")

        repo = ar.ApplyRunRepository(self.db_path)
        try:
            summary = ar.ApplyOrchestrator(
                repo,
                ar.CandidateProfile.from_dict(_sample_profile_dict()),
                mode=ar.ApplyMode.SUBMIT_VERIFIED,
                resume_dir=self.resume_dir,
                driver_factory=no_browser,
                stdout=io.StringIO(),
            ).run("run-gated")
        finally:
            repo.close()

        self.assertEqual(summary["confirmed"], 0)
        self.assertEqual(summary["failed"], 1)
        blocked = self._query_one("SELECT status, last_message FROM apply_run_items WHERE id = ?", ("item-blocked",))
        self.assertEqual(blocked["status"], "preflight_blocked")
        self.assertEqual(blocked["last_message"], "Pre-flight policy block")
        cancelled = self._query_one("SELECT status FROM apply_run_items WHERE id = ?", ("item-cancelled",))
        self.assertEqual(cancelled["status"], "cancelled")

    def test_answer_vault_matching_and_needs_input_pause_captures_exact_missing_questions(self) -> None:
        _insert_run_and_item(
            self.db_path,
            run_id="run-needs-input",
            item_id="item-ni-1",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
        )
        custom_unanswered = ar.FormField(
            field_id="q_fav_crate",
            name="question_fav_crate",
            label="What is your favorite Rust crate?",
            field_type="textarea",
            required=True,
        )
        driver = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
                title="Apply - Acme Systems",
                fields=_standard_gh_fields((custom_unanswered,)),
            )
        )

        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-needs-input",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            driver_factory=lambda: driver,
        )
        self.assertEqual(rc, 0)
        # Must NEVER submit when a required custom field is unverified/unmatched!
        self.assertEqual(driver.submitted_count, 0)
        self.assertTrue(driver.closed)
        self.assertIn(("q_work_auth", "Yes"), driver.filled)
        self.assertEqual(driver.attached, [("resume", "resume-rust.pdf")])

        row = self._query_one(
            "SELECT status, missing_questions_json FROM apply_run_items WHERE id = ?",
            ("item-ni-1",),
        )
        self.assertEqual(row["status"], "needs_input")
        missing = json.loads(row["missing_questions_json"])
        self.assertEqual(len(missing), 1)
        self.assertEqual(missing[0]["field_id"], "q_fav_crate")
        self.assertEqual(missing[0]["label"], "What is your favorite Rust crate?")
        self.assertEqual(missing[0]["ats"], "greenhouse")

        # Verified answer hit_count incremented; opportunity remains queued.
        ans_row = self._query_one("SELECT hit_count FROM candidate_answers WHERE id = ?", ("ans-work-auth",))
        self.assertEqual(ans_row["hit_count"], 3)
        opp_row = self._query_one("SELECT status FROM opportunities WHERE id = ?", ("opp-acme-gh",))
        self.assertEqual(opp_row["status"], "queued")

    @unittest.skipUnless(os.environ.get("HUNT_OS_SHELL_PROFILE") == "apply", "requires nix develop .#apply")
    def test_chromium_stops_before_actions_on_late_challenge(self) -> None:
        driver = ar.PlaywrightBrowserDriver(headless=True)
        self.addCleanup(driver.close)
        page = driver.goto("data:text/html,<input id=test required><button type=submit>Apply</button>")
        field = page.fields[0]
        driver.fill_field(field, "sample")
        driver._page.evaluate("""() => {
            document.body.append(document.createTextNode('x'.repeat(20000)));
            const widget = document.createElement('div');
            widget.className = 'cf-turnstile';
            document.body.append(widget);
        }""")
        with self.assertRaises(ar.HumanVerificationRequired):
            driver.fill_field(field, "changed")
        with self.assertRaises(ar.HumanVerificationRequired):
            driver.submit_form(None)
        self.assertEqual(driver._page.locator("#test").input_value(), "sample")

    @unittest.skipUnless(os.environ.get("HUNT_OS_SHELL_PROFILE") == "apply", "requires nix develop .#apply")
    def test_chromium_checks_verification_at_submit_dispatch(self) -> None:
        driver = ar.PlaywrightBrowserDriver(headless=True, timeout_ms=2500)
        self.addCleanup(driver.close)
        driver._context.set_offline(True)
        page = driver._page
        for timing, prompt, expected in (
            ("ready", "Enter your verification code", ar.ItemStatus.CODE_REQUIRED),
            ("waiting", "Verify you are human", ar.ItemStatus.BOT_CHECK),
            ("waiting", "Enter your verification code", ar.ItemStatus.CODE_REQUIRED),
            ("disabled", "Verify you are human", ar.ItemStatus.BOT_CHECK),
            ("pointerdown", "Verify you are human", ar.ItemStatus.BOT_CHECK),
            ("ready", "", None),
        ):
            with self.subTest(timing=timing, prompt=prompt):
                driver.goto("data:text/html,<form><button type=submit disabled>Apply</button></form>")
                page.evaluate("""([timing, prompt]) => {
                    window.actions = [];
                    const button = document.querySelector('button');
                    button.addEventListener('click', () => actions.push('click'));
                    document.querySelector('form').onsubmit = e => {
                        e.preventDefault(); actions.push('submit');
                    };
                    const reveal = () => {
                        document.body.append(prompt);
                        button.disabled = false;
                    };
                    if (timing === 'disabled') setTimeout(() => document.body.append(prompt), 400);
                    else if (timing === 'waiting') setTimeout(reveal, 400);
                    else if (timing === 'pointerdown') {
                        button.disabled = false;
                        button.addEventListener('pointerdown', reveal);
                    } else reveal();
                }""", [timing, prompt])
                if expected is None:
                    driver.submit_form(None)
                    self.assertEqual(page.evaluate("actions"), ["click", "submit"])
                else:
                    with self.assertRaises(ar.HumanVerificationRequired) as caught:
                        driver.submit_form(None)
                    self.assertEqual(page.evaluate("actions"), [])
                    self.assertEqual(caught.exception.status, expected)

    @unittest.skipUnless(os.environ.get("HUNT_OS_SHELL_PROFILE") == "apply", "requires nix develop .#apply")
    def test_chromium_code_entry_only_allows_the_explicit_code_action(self) -> None:
        driver = ar.PlaywrightBrowserDriver(headless=True, timeout_ms=4000)
        self.addCleanup(driver.close)
        driver._context.set_offline(True)
        driver.goto("data:text/html,<form>Enter your verification code<input name=verification_code>"
                    "<button type=submit>Verify</button></form>")
        page = driver._page
        page.evaluate("""() => {
            window.submissions = 0;
            document.querySelector('form').onsubmit = e => { e.preventDefault(); submissions++; };
        }""")
        driver.enter_security_code("input", "sample")
        self.assertEqual(page.evaluate("submissions"), 1)
        with self.assertRaises(ar.SecurityCodeRequired):
            driver.submit_form(None)
        page.evaluate("document.body.append('Verify you are human')")
        with self.assertRaises(ar.HumanVerificationRequired) as caught:
            driver.enter_security_code("input", "other")
        self.assertEqual(caught.exception.status, ar.ItemStatus.BOT_CHECK)
        self.assertEqual(page.locator("input").input_value(), "sample")
        self.assertEqual(page.evaluate("submissions"), 1)

    @unittest.skipUnless(os.environ.get("HUNT_OS_SHELL_PROFILE") == "apply", "requires nix develop .#apply")
    def test_chromium_code_input_replacement_pauses_without_pressing_enter(self) -> None:
        driver = ar.PlaywrightBrowserDriver(headless=True, timeout_ms=4000)
        self.addCleanup(driver.close)
        driver._context.set_offline(True)
        driver.goto("data:text/html,<form><input name=verification_code><button>Verify</button></form>")
        page = driver._page
        page.evaluate("""() => {
            window.actions = [];
            const field = document.querySelector('input');
            field.oninput = () => {
                const replacement = field.cloneNode();
                replacement.value = field.value;
                field.replaceWith(replacement);
                replacement.focus();
                actions.push('replaced');
            };
            for (const type of ['keydown', 'click', 'submit']) {
                document.addEventListener(type, e => { e.preventDefault(); actions.push(type); });
            }
        }""")
        with self.assertRaises(ar.SecurityCodeRequired):
            driver.enter_security_code("input", "sample")
        self.assertEqual(page.evaluate("actions"), ["replaced"])

    def test_code_prompt_during_submit_pauses_without_confirmation(self) -> None:
        class CodePromptDriver(_FakeBrowserDriver):
            def submit_form(self, submit_selector: str | None) -> ar.PageSnapshot:
                raise ar.SecurityCodeRequired("Verification code required before proceeding.")

        url = "https://job-boards.greenhouse.io/acmesystems/jobs/9001"
        _insert_run_and_item(
            self.db_path, run_id="late-code", item_id="late-code-item", opportunity_id="opp-acme-gh",
            ats="greenhouse", apply_url=url,
        )
        driver = CodePromptDriver(initial_page=ar.PageSnapshot(url=url, fields=_standard_gh_fields()))
        out = io.StringIO()
        rc = ar.main(
            ["--db", str(self.db_path), "--run-id", "late-code", "--mode", "submit_verified",
             "--profile", str(self.profile_path), "--resume-dir", str(self.resume_dir)],
            stdout=out, driver_factory=lambda: driver,
        )
        self.assertEqual(rc, 0)
        row = self._query_one("SELECT status FROM apply_run_items WHERE id = ?", ("late-code-item",))
        self.assertEqual(row["status"], "code_required")
        opp = self._query_one("SELECT status FROM opportunities WHERE id = ?", ("opp-acme-gh",))
        self.assertEqual(opp["status"], "queued")
        self.assertEqual(json.loads(out.getvalue().splitlines()[-1])["confirmed"], 0)

    def test_challenge_during_fill_pauses_without_submitting(self) -> None:
        class ChallengedDriver(_FakeBrowserDriver):
            def fill_field(self, field: ar.FormField, value: str) -> None:
                raise ar.HumanVerificationRequired("Human verification required")

        url = "https://job-boards.greenhouse.io/acmesystems/jobs/9001"
        _insert_run_and_item(
            self.db_path, run_id="late", item_id="late-item", opportunity_id="opp-acme-gh",
            ats="greenhouse", apply_url=url,
        )
        driver = ChallengedDriver(initial_page=ar.PageSnapshot(url=url, fields=_standard_gh_fields()))
        out = io.StringIO()
        rc = ar.main(
            ["--db", str(self.db_path), "--run-id", "late", "--mode", "submit_verified",
             "--profile", str(self.profile_path), "--resume-dir", str(self.resume_dir)],
            stdout=out, driver_factory=lambda: driver,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(driver.submitted_count, 0)
        events = [json.loads(line) for line in out.getvalue().splitlines()]
        self.assertTrue(any(event["event"] == "item_paused" and event["status"] == "bot_check" for event in events))
        self.assertEqual(events[-1]["paused"], 1)
        self.assertEqual(events[-1]["confirmed"], 0)

    def test_bot_check_halts_fail_closed_and_never_submits(self) -> None:
        _insert_run_and_item(
            self.db_path,
            run_id="run-bot-1",
            item_id="item-bot-1",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
        )
        driver = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
                title="Just a moment...",
                body_text="Please verify you are human to continue.",
                html_snippet='<div class="cf-turnstile" data-sitekey="abc"></div>',
                fields=_standard_gh_fields(),
            )
        )

        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-bot-1",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            driver_factory=lambda: driver,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(driver.filled, [])
        self.assertEqual(driver.submitted_count, 0)

        row = self._query_one("SELECT status, last_message FROM apply_run_items WHERE id = ?", ("item-bot-1",))
        self.assertEqual(row["status"], "bot_check")
        self.assertIn("Human verification required — never bypassed", row["last_message"])

        opp_row = self._query_one("SELECT status FROM opportunities WHERE id = ?", ("opp-acme-gh",))
        self.assertEqual(opp_row["status"], "queued")

    def test_code_required_pause_and_resume_with_provide_code_confirms_submission(self) -> None:
        _insert_run_and_item(
            self.db_path,
            run_id="run-code-1",
            item_id="item-code-1",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
        )
        code_prompt_page = ar.PageSnapshot(
            url="https://job-boards.greenhouse.io/acmesystems/jobs/9001#verify",
            title="Verify Email",
            body_text="Enter the 8-character security code sent to your email address.",
            security_code_selector="#security_code",
        )
        confirm_page = ar.PageSnapshot(
            url="https://job-boards.greenhouse.io/acmesystems/jobs/9001/confirmation",
            title="Application Confirmed",
            body_text="Thank you for applying to Acme Systems!",
        )

        # Pass 1: hits security code prompt after submit -> pauses as code_required
        driver1 = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
                fields=_standard_gh_fields(),
            ),
            after_submit=code_prompt_page,
        )
        out1 = io.StringIO()
        rc1 = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-code-1",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out1,
            driver_factory=lambda: driver1,
        )
        self.assertEqual(rc1, 0)
        row1 = self._query_one("SELECT status FROM apply_run_items WHERE id = ?", ("item-code-1",))
        self.assertEqual(row1["status"], "code_required")
        opp1 = self._query_one("SELECT status FROM opportunities WHERE id = ?", ("opp-acme-gh",))
        self.assertEqual(opp1["status"], "queued")

        # Pass 2: resume with --provide-code item-code-1 A7K9P2M4 -> confirmed + submitted
        driver2 = _FakeBrowserDriver(
            initial_page=code_prompt_page,
            after_code=confirm_page,
        )
        out2 = io.StringIO()
        rc2 = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-code-1",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
                "--provide-code",
                "item-code-1",
                "A7K9P2M4",
            ],
            stdout=out2,
            driver_factory=lambda: driver2,
        )
        self.assertEqual(rc2, 0)
        self.assertEqual(driver2.codes_entered, [("#security_code", "A7K9P2M4")])

        row2 = self._query_one(
            "SELECT status, confirmation_url, provided_code FROM apply_run_items WHERE id = ?",
            ("item-code-1",),
        )
        self.assertEqual(row2["status"], "confirmed")
        self.assertEqual(row2["confirmation_url"], confirm_page.url)
        self.assertIsNone(row2["provided_code"])

        opp2 = self._query_one(
            "SELECT status, applied_date FROM opportunities WHERE id = ?",
            ("opp-acme-gh",),
        )
        self.assertEqual(opp2["status"], "submitted")
        self.assertTrue(bool(opp2["applied_date"]))

    def test_submit_verified_confirmation_dates_draft_on_campaign_day_and_draft_only_stops(self) -> None:
        # 1. draft_only stops before Submit
        _insert_run_and_item(
            self.db_path,
            run_id="run-draft-1",
            item_id="item-draft-1",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
            mode="draft_only",
        )
        draft_driver = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
                fields=_standard_gh_fields(),
            )
        )
        out_draft = io.StringIO()
        rc_draft = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-draft-1",
                "--mode",
                "draft_only",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out_draft,
            driver_factory=lambda: draft_driver,
        )
        self.assertEqual(rc_draft, 0)
        self.assertEqual(draft_driver.submitted_count, 0)
        draft_row = self._query_one("SELECT status FROM apply_run_items WHERE id = ?", ("item-draft-1",))
        self.assertEqual(draft_row["status"], "draft_ready")

        # 2. submit_verified on Ashby replaces the stale draft date ('2026-12-10') with today
        _insert_run_and_item(
            self.db_path,
            run_id="run-sub-1",
            item_id="item-sub-ashby",
            opportunity_id="opp-nimbus-ashby",
            ats="ashby",
            apply_url="https://jobs.ashbyhq.com/nimbus/404",
            mode="submit_verified",
        )
        sub_driver = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://jobs.ashbyhq.com/nimbus/404",
                fields=_standard_gh_fields(),
            ),
            after_submit=ar.PageSnapshot(
                url="https://jobs.ashbyhq.com/nimbus/404/confirmation",
                title="Submitted",
                body_text="Your application has been received.",
            ),
        )
        out_sub = io.StringIO()
        rc_sub = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-sub-1",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out_sub,
            driver_factory=lambda: sub_driver,
        )
        self.assertEqual(rc_sub, 0)
        self.assertEqual(sub_driver.submitted_count, 1)

        item_row = self._query_one("SELECT status FROM apply_run_items WHERE id = ?", ("item-sub-ashby",))
        self.assertEqual(item_row["status"], "confirmed")

        opp_row = self._query_one(
            "SELECT status, applied_date FROM opportunities WHERE id = ?",
            ("opp-nimbus-ashby",),
        )
        self.assertEqual(opp_row["status"], "submitted")
        self.assertEqual(opp_row["applied_date"], ar.campaign_today_iso())

    def test_campaign_day_follows_america_phoenix(self) -> None:
        late_evening = datetime(2026, 12, 16, 6, 59, tzinfo=timezone.utc)
        midnight = datetime(2026, 12, 16, 7, 0, tzinfo=timezone.utc)
        self.assertEqual(ar.campaign_today_iso(late_evening), "2026-12-15")
        self.assertEqual(ar.campaign_today_iso(midnight), "2026-12-16")

    def test_mark_submitted_keeps_existing_submission_date(self) -> None:
        conn = sqlite3.connect(str(self.db_path))
        conn.execute(
            "UPDATE opportunities SET status = 'submitted', applied_date = '2026-12-10' WHERE id = ?",
            ("opp-nimbus-ashby",),
        )
        conn.commit()
        conn.close()
        repo = ar.ApplyRunRepository(self.db_path)
        repo.mark_opportunity_submitted("opp-nimbus-ashby", today="2026-12-15")
        repo.mark_opportunity_submitted("opp-acme-gh", today="2026-12-15")
        repo.close()
        self.assertEqual(
            self._query_one("SELECT applied_date FROM opportunities WHERE id = ?", ("opp-nimbus-ashby",))[0],
            "2026-12-10",
        )
        self.assertEqual(
            self._query_one("SELECT applied_date FROM opportunities WHERE id = ?", ("opp-acme-gh",))[0],
            "2026-12-15",
        )

    def test_zero_pii_redaction_in_ndjson_events_and_sqlite_messages(self) -> None:
        _insert_run_and_item(
            self.db_path,
            run_id="run-pii-1",
            item_id="item-pii-1",
            opportunity_id="opp-acme-gh",
            ats="greenhouse",
            apply_url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
        )
        leaky_field = ar.FormField(
            field_id="q_leaky",
            name="q_leaky",
            label=f"Confirm details for candidate.synthetic@example.test or 555-019-2834 at {_SYNTH_ADDRESS}?",
            field_type="text",
            required=True,
        )
        driver = _FakeBrowserDriver(
            initial_page=ar.PageSnapshot(
                url="https://job-boards.greenhouse.io/acmesystems/jobs/9001",
                fields=_standard_gh_fields((leaky_field,)),
            )
        )
        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-pii-1",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            driver_factory=lambda: driver,
        )
        self.assertEqual(rc, 0)
        stdout_text = out.getvalue()
        row = self._query_one("SELECT last_message FROM apply_run_items WHERE id = ?", ("item-pii-1",))

        for secret in (
            "candidate.synthetic@example.test",
            "555-019-2834",
            _SYNTH_ADDRESS,
        ):
            self.assertNotIn(secret, row["last_message"])
            self.assertNotIn(secret, stdout_text)

    def test_workday_and_icims_url_resolution_and_dry_run_preflight(self) -> None:
        for url in (
            "https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/job/123",
            "https://intel.wd1.myworkdayjobs.com/External/job/456",
            "https://nvidia.wd5.myworkdayjobs.com/NVIDIAExternalCareerSite/job/789",
            "https://careers.amd.com/careers-home/jobs/12345",
        ):
            adapter = ar.resolve_adapter("", url)
            self.assertIsNotNone(adapter, f"Expected WorkdayAdapter for {url}")
            assert adapter is not None
            self.assertEqual(adapter.ats_name, ar.ATS_WORKDAY)

        icims_adapter = ar.resolve_adapter("", "https://careers-acme.icims.com/jobs/42/job")
        self.assertIsNotNone(icims_adapter)
        assert icims_adapter is not None
        self.assertEqual(icims_adapter.ats_name, ar.ATS_ICIMS)

    def test_workday_existing_bitwarden_login_fills_form_stops_before_submit_and_never_leaks_secret(
        self,
    ) -> None:
        from hunt_orchestrator.bitwarden import BitwardenVault
        from tests.test_bitwarden import _FakeBwRunner

        pw_secret = "W0rkd@y#ExistingSecret!99"
        session_secret = "bw-session-super-secret-value"
        bw_runner = _FakeBwRunner(
            status_value="unlocked",
            items=[
                {
                    "id": "bw-zeiss-1",
                    "type": 1,
                    "name": "ZEISS Workday",
                    "login": {
                        "username": "candidate.synthetic@example.test",
                        "password": pw_secret,
                        "uris": [{"uri": "https://zeissgroup.wd3.myworkdayjobs.com"}],
                    },
                }
            ],
        )
        vault = BitwardenVault(env={"BW_SESSION": session_secret}, runner=bw_runner)

        conn = sqlite3.connect(str(self.db_path))
        conn.execute(
            """
            INSERT INTO opportunities VALUES (
                'opp-zeiss-wd', 'zeiss', 'ZEISS', 'Senior Rust Engineer',
                'WD-101', 'workday', 'rust_systems', '{"kind":"full_time"}',
                'Remote US', 1, 'resume-rust.pdf',
                'https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/job/101',
                'wave-1', 'queued', NULL, 'none', ''
            )
            """
        )
        conn.commit()
        conn.close()

        _insert_run_and_item(
            self.db_path,
            run_id="run-wd-existing",
            item_id="item-wd-1",
            opportunity_id="opp-zeiss-wd",
            ats="workday",
            apply_url="https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/job/101",
            mode="submit_verified",
        )

        auth_page = ar.PageSnapshot(
            url="https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/login",
            title="Sign In - Workday",
            body_text="Sign In to your account",
            fields=(
                ar.FormField("wd_email", "email", "Email Address", "email", required=True),
                ar.FormField("wd_pass", "password", "Password", "password", required=True),
            ),
            submit_selector="button[data-automation-id='signInSubmitButton']",
        )
        form_page = ar.PageSnapshot(
            url="https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/job/101/apply",
            title="Apply - ZEISS",
            fields=_standard_gh_fields(),
        )
        driver = _FakeBrowserDriver(initial_page=auth_page, after_submit=form_page)

        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-wd-existing",
                "--mode",
                "submit_verified",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            driver_factory=lambda: driver,
            vault=vault,
        )
        self.assertEqual(rc, 0)
        # Submitted auth form once, NEVER auto-clicked final application Submit (auto_submit defaults False)
        self.assertEqual(driver.submitted_count, 1)
        self.assertIn(("wd_pass", pw_secret), driver.filled)
        self.assertIn(("q_work_auth", "Yes"), driver.filled)

        row = self._query_one(
            "SELECT status, last_message FROM apply_run_items WHERE id = ?",
            ("item-wd-1",),
        )
        self.assertEqual(row["status"], "draft_ready")
        self.assertIn("auto_submit required", row["last_message"])

        # ZERO secret leakage in stdout NDJSON or SQLite DB!
        stdout_text = out.getvalue()
        for secret in (pw_secret, session_secret, "candidate.synthetic@example.test"):
            self.assertNotIn(secret, stdout_text)
            self.assertNotIn(secret, row["last_message"])

    def test_workday_account_creation_saves_in_bitwarden_and_pauses_on_email_verification(
        self,
    ) -> None:
        from hunt_orchestrator.bitwarden import BitwardenVault
        from tests.test_bitwarden import _FakeBwRunner

        gen_pw = "Cr3at3d!NewWorkday#2026Zz"
        bw_runner = _FakeBwRunner(status_value="unlocked", items=[], generated_password=gen_pw)
        vault = BitwardenVault(env={"BW_SESSION": "synthetic-bw-session"}, runner=bw_runner)

        conn = sqlite3.connect(str(self.db_path))
        conn.execute(
            """
            INSERT INTO opportunities VALUES (
                'opp-intel-wd', 'intel', 'Intel', 'Principal GPU Compiler Engineer',
                'WD-202', 'workday', 'gpu_cuda', '{"kind":"full_time"}',
                'Hillsboro, OR', 0, 'resume-rust.pdf',
                'https://intel.wd1.myworkdayjobs.com/External/job/202',
                'wave-1', 'queued', NULL, 'none', ''
            )
            """
        )
        conn.commit()
        conn.close()

        _insert_run_and_item(
            self.db_path,
            run_id="run-wd-create",
            item_id="item-wd-create",
            opportunity_id="opp-intel-wd",
            ats="workday",
            apply_url="https://intel.wd1.myworkdayjobs.com/External/job/202",
            mode="draft_only",
        )

        create_page = ar.PageSnapshot(
            url="https://intel.wd1.myworkdayjobs.com/External/createAccount",
            title="Create Account - Workday",
            body_text="Create Account",
            fields=(
                ar.FormField("wd_email", "email", "Email Address", "email", required=True),
                ar.FormField("wd_pass", "password", "Password", "password", required=True),
                ar.FormField("wd_verify", "verifyPassword", "Verify New Password", "password", required=True),
            ),
        )
        verify_email_page = ar.PageSnapshot(
            url="https://intel.wd1.myworkdayjobs.com/External/verifyEmail",
            title="Verify Your Email",
            body_text="Please verify your email using the verification code sent to your email.",
        )
        driver = _FakeBrowserDriver(initial_page=create_page, after_submit=verify_email_page)

        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-wd-create",
                "--mode",
                "draft_only",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
                "--allow-account-creation",
            ],
            stdout=out,
            driver_factory=lambda: driver,
            vault=vault,
        )
        self.assertEqual(rc, 0)
        self.assertTrue(bw_runner.synced)
        self.assertEqual(len(bw_runner.items), 1)
        self.assertIn(("wd_pass", gen_pw), driver.filled)
        self.assertIn(("wd_verify", gen_pw), driver.filled)

        row = self._query_one(
            "SELECT status, last_message FROM apply_run_items WHERE id = ?",
            ("item-wd-create",),
        )
        self.assertEqual(row["status"], "code_required")
        self.assertNotIn(gen_pw, out.getvalue())
        self.assertNotIn(gen_pw, row["last_message"])

    def test_workday_locked_vault_fails_closed_with_needs_input(self) -> None:
        from hunt_orchestrator.bitwarden import BitwardenVault
        from tests.test_bitwarden import _FakeBwRunner

        bw_runner = _FakeBwRunner(status_value="locked")
        vault = BitwardenVault(env={}, runner=bw_runner)

        conn = sqlite3.connect(str(self.db_path))
        conn.execute(
            """
            INSERT INTO opportunities VALUES (
                'opp-amd-wd', 'amd', 'AMD', 'Senior ROCm Systems Engineer',
                'WD-303', 'workday', 'gpu_cuda', '{"kind":"full_time"}',
                'Austin, TX', 0, 'resume-rust.pdf',
                'https://careers.amd.com/careers-home/jobs/303',
                'wave-1', 'queued', NULL, 'none', ''
            )
            """
        )
        conn.commit()
        conn.close()

        _insert_run_and_item(
            self.db_path,
            run_id="run-wd-locked",
            item_id="item-wd-locked",
            opportunity_id="opp-amd-wd",
            ats="workday",
            apply_url="https://careers.amd.com/careers-home/jobs/303",
            mode="draft_only",
        )
        auth_page = ar.PageSnapshot(
            url="https://careers.amd.com/careers-home/login",
            title="Sign In",
            fields=(
                ar.FormField("email", "email", "Email", "email", required=True),
                ar.FormField("pass", "password", "Password", "password", required=True),
            ),
        )
        driver = _FakeBrowserDriver(initial_page=auth_page)

        out = io.StringIO()
        rc = ar.main(
            [
                "--db",
                str(self.db_path),
                "--run-id",
                "run-wd-locked",
                "--mode",
                "draft_only",
                "--profile",
                str(self.profile_path),
                "--resume-dir",
                str(self.resume_dir),
            ],
            stdout=out,
            driver_factory=lambda: driver,
            vault=vault,
        )
        self.assertEqual(rc, 0)
        self.assertEqual(driver.submitted_count, 0)
        row = self._query_one(
            "SELECT status, last_message FROM apply_run_items WHERE id = ?",
            ("item-wd-locked",),
        )
        self.assertEqual(row["status"], "needs_input")
        self.assertIn("bw unlock", row["last_message"])


if __name__ == "__main__":
    unittest.main()
