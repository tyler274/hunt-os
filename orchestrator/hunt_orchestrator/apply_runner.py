"""HuntOS Native Local-First Browser Apply Orchestrator Engine.

CLI-callable via:
    python3 -m hunt_orchestrator.apply_runner \
        --db <db_path> --run-id <run_id> \
        --mode <dry_run|draft_only|submit_verified> \
        [--profile <path>] [--resume-dir <dir>] \
        [--provide-code <item_id> <code>]

Design invariants (fail-closed):
- Zero mandatory third-party imports at import time (`playwright.sync_api` is imported
  lazily only for live browser execution so `dry_run` and offline unit tests work with
  pure Python 3.11+ stdlib).
- Bot-Check / CAPTCHA Hard Stop: detects reCAPTCHA, hCaptcha, Cloudflare Turnstile,
  and Greenhouse bot checks -> immediately sets `status = 'bot_check'` and halts.
  NEVER attempts solving, clicking, waiting out, or bypassing anti-bot gates.
- No-Guessing `NEEDS_INPUT` Pause: any required form question not matched by verified
  local profile facts or `candidate_answers` (`status = 'verified'`) immediately pauses
  the item with `status = 'needs_input'` and exact `missing_questions_json`.
- Email Security Code Pause (`code_required`): detects Greenhouse/ATS verification code
  prompts -> pauses as `code_required` and resumes cleanly once a code is provided via
  `--provide-code <item_id> <code>` or persisted in `apply_run_items.provided_code`.
- Confirmed Submission: only in `submit_verified` mode with zero missing questions and
  zero bot checks; verifies confirmation page before updating `apply_run_items.status = 'confirmed'`
  and `opportunities.status = 'submitted'`. A confirmed draft records the America/Phoenix
  campaign date; an existing submission keeps its original `applied_date`.
- Zero-PII Telemetry: scrubs candidate email, phone, and address values from all NDJSON
  stdout progress events and persisted `last_message` strings.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sqlite3
import sys
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from enum import Enum
from pathlib import Path
from typing import Any, Protocol, TextIO
from urllib.parse import urlparse

from hunt_orchestrator.bitwarden import (
    BitwardenError,
    BitwardenLockedError,
    BitwardenUnavailableError,
    BitwardenVault,
    VaultStatus,
    normalize_domain,
)


DEFAULT_PROFILE_PATH = Path.home() / ".hunt-os" / "profile.local.json"

ATS_GREENHOUSE = "greenhouse"
ATS_ASHBY = "ashby"
ATS_LEVER = "lever"
ATS_WORKDAY = "workday"
ATS_ICIMS = "icims"

SUPPORTED_ATS_ADAPTERS: tuple[str, ...] = (
    ATS_GREENHOUSE,
    ATS_ASHBY,
    ATS_LEVER,
    ATS_WORKDAY,
    ATS_ICIMS,
)

_EMAIL_RE = re.compile(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")
_PHONE_RE = re.compile(r"(?<!\d)(?:\+?1[-.\s]?)?\(?\d{3}\)?[-.\s]\d{3}[-.\s]\d{4}(?!\d)")
_NON_ALNUM_RE = re.compile(r"[^a-z0-9]+")
_SECURITY_CODE_RE = re.compile(r"^[A-Za-z0-9]{6,12}$")

_BOT_CHECK_SIGNALS: tuple[tuple[str, str], ...] = (
    ("recaptcha.net/recaptcha", "reCAPTCHA detected"),
    ("recaptcha/enterprise", "reCAPTCHA Enterprise detected"),
    ("captcha-delivery.com", "CAPTCHA challenge detected"),
    ("just a moment...\nsecurity check", "Security check detected"),
    ("g-recaptcha", "reCAPTCHA widget detected"),
    ("google.com/recaptcha", "reCAPTCHA iframe detected"),
    ("recaptcha/api", "reCAPTCHA script detected"),
    ("h-captcha", "hCaptcha widget detected"),
    ("hcaptcha.com", "hCaptcha challenge detected"),
    ("cf-turnstile", "Cloudflare Turnstile widget detected"),
    ("challenges.cloudflare.com", "Cloudflare Turnstile challenge detected"),
    ("verify you are human", "Human verification prompt detected"),
    ("confirm you are human", "Human verification prompt detected"),
    ("are you a robot", "Bot-check challenge detected"),
    ("complete the captcha", "CAPTCHA prompt detected"),
    ("greenhouse bot", "Greenhouse bot check detected"),
)

_SECURITY_CODE_SIGNALS: tuple[str, ...] = (
    "security code",
    "verification code",
    "code sent to your email",
    "enter the code we sent",
    "8-character code",
    "confirm your email address",
    "email verification code",
    "verify your email",
    "email verification link",
    "verify your account",
)

_CONFIRMATION_TEXT_SIGNALS: tuple[str, ...] = (
    "thank you for applying",
    "application has been received",
    "application submitted",
    "we have received your application",
    "thanks for applying",
    "your application was submitted",
)

_STOP_WORDS: frozenset[str] = frozenset(
    {
        "a",
        "an",
        "and",
        "are",
        "as",
        "at",
        "be",
        "by",
        "do",
        "for",
        "from",
        "have",
        "how",
        "if",
        "in",
        "is",
        "it",
        "of",
        "on",
        "or",
        "please",
        "that",
        "the",
        "this",
        "to",
        "what",
        "will",
        "with",
        "you",
        "your",
    }
)


class ApplyMode(str, Enum):
    DRY_RUN = "dry_run"
    DRAFT_ONLY = "draft_only"
    SUBMIT_VERIFIED = "submit_verified"


class ItemStatus(str, Enum):
    QUEUED = "queued"
    IN_PROGRESS = "in_progress"
    DRY_RUN_READY = "dry_run_ready"
    DRAFT_READY = "draft_ready"
    NEEDS_INPUT = "needs_input"
    BOT_CHECK = "bot_check"
    CODE_REQUIRED = "code_required"
    CONFIRMED = "confirmed"
    FAILED = "failed"
    PREFLIGHT_BLOCKED = "preflight_blocked"
    CANCELLED = "cancelled"


class RunStatus(str, Enum):
    QUEUED = "queued"
    RUNNING = "running"
    PAUSED = "paused"
    COMPLETED = "completed"
    FAILED = "failed"


class ApplyRunnerError(RuntimeError):
    """Base error raised by the HuntOS browser apply orchestrator."""


class PlaywrightUnavailableError(ApplyRunnerError):
    """Raised when live browser execution is requested without Playwright installed."""


@dataclass(frozen=True)
class CandidateProfile:
    """Local-only candidate identity loaded from ~/.hunt-os/profile.local.json (never in repo)."""

    first_name: str = ""
    last_name: str = ""
    email: str = ""
    phone: str = ""
    location: str = ""
    linkedin_url: str = ""
    github_url: str = ""
    website_url: str = ""
    current_company: str = ""
    school: str = ""
    degree: str = ""
    address: str = ""
    extra: Mapping[str, str] = field(default_factory=dict)

    @property
    def full_name(self) -> str:
        return " ".join(p for p in (self.first_name.strip(), self.last_name.strip()) if p)

    def sensitive_values(self) -> tuple[str, ...]:
        vals = [self.email, self.phone, self.address]
        return tuple(v.strip() for v in vals if isinstance(v, str) and v.strip())

    @classmethod
    def from_dict(cls, data: Mapping[str, Any]) -> CandidateProfile:
        known = {
            "first_name",
            "last_name",
            "email",
            "phone",
            "location",
            "linkedin_url",
            "github_url",
            "website_url",
            "current_company",
            "school",
            "degree",
            "address",
        }
        extra: dict[str, str] = {}
        for k, v in data.items():
            if k not in known and isinstance(v, str) and v.strip():
                extra[str(k).strip().lower()] = v.strip()
        return cls(
            first_name=str(data.get("first_name", "") or "").strip(),
            last_name=str(data.get("last_name", "") or "").strip(),
            email=str(data.get("email", "") or "").strip(),
            phone=str(data.get("phone", "") or "").strip(),
            location=str(data.get("location", "") or "").strip(),
            linkedin_url=str(data.get("linkedin_url", "") or "").strip(),
            github_url=str(data.get("github_url", "") or "").strip(),
            website_url=str(data.get("website_url", "") or "").strip(),
            current_company=str(data.get("current_company", "") or "").strip(),
            school=str(data.get("school", "") or "").strip(),
            degree=str(data.get("degree", "") or "").strip(),
            address=str(data.get("address", "") or "").strip(),
            extra=extra,
        )


@dataclass(frozen=True)
class VerifiedAnswer:
    """Verified reusable candidate answer from SQLite `candidate_answers`."""

    id: str
    category: str
    question_pattern: str
    answer_text: str
    notes: str = ""
    hit_count: int = 0


@dataclass(frozen=True)
class ApplyRunItem:
    """One application target inside an `apply_runs` batch."""

    id: str
    run_id: str
    opportunity_id: str
    company_name: str
    role: str
    ats: str
    apply_url: str
    resume_path: str
    status: str
    provided_code: str | None = None
    missing_questions_json: str = "[]"
    confirmation_url: str | None = None
    last_message: str = ""


@dataclass(frozen=True)
class FormField:
    """Normalized ATS application form field discovered on the page."""

    field_id: str
    name: str
    label: str
    field_type: str  # text | email | tel | textarea | select | radio | checkbox | file
    required: bool = False
    selector: str = ""
    options: tuple[str, ...] = ()
    current_value: str = ""


@dataclass(frozen=True)
class PageSnapshot:
    """Structured snapshot of the current ATS page for deterministic inspection."""

    url: str
    title: str = ""
    body_text: str = ""
    html_snippet: str = ""
    fields: tuple[FormField, ...] = ()
    security_code_selector: str | None = None
    submit_selector: str | None = None


@dataclass(frozen=True)
class MissingQuestion:
    """Structured record of an unmatched required field saved in `missing_questions_json`."""

    field_id: str
    label: str
    field_type: str
    ats: str
    options: tuple[str, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        return {
            "field_id": self.field_id,
            "label": self.label,
            "field_type": self.field_type,
            "ats": self.ats,
            "options": list(self.options),
        }


@dataclass(frozen=True)
class FillResult:
    """Outcome of populating an ATS application form."""

    filled_count: int
    matched_answer_ids: tuple[str, ...]
    attached_resume: str | None
    missing_questions: tuple[MissingQuestion, ...]


class BrowserDriver(Protocol):
    """Minimal browser automation boundary (Playwright in live runs; fake in unit tests)."""

    def goto(self, url: str) -> PageSnapshot: ...

    def fill_field(self, field: FormField, value: str) -> None: ...

    def attach_file(self, field: FormField, file_path: Path) -> None: ...

    def enter_security_code(self, selector: str, code: str) -> PageSnapshot: ...

    def submit_form(self, submit_selector: str | None) -> PageSnapshot: ...

    def close(self) -> None: ...


def utc_now_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


# America/Phoenix observes MST (UTC-07:00) all year, matching `CampaignTimeZone` in hunt-domain.
CAMPAIGN_TIME_ZONE = timezone(timedelta(hours=-7), "America/Phoenix")
PRE_SUBMISSION_STATUSES = frozenset({"queued", "ready_to_submit", "action_needed"})


def campaign_today_iso(now: datetime | None = None) -> str:
    moment = now if now is not None else datetime.now(timezone.utc)
    return moment.astimezone(CAMPAIGN_TIME_ZONE).strftime("%Y-%m-%d")


def redact_pii(text: str, profile: CandidateProfile | None = None) -> str:
    """Scrubs personal email, phone, and profile PII from logs and NDJSON events."""
    sanitized = str(text or "")
    if profile is not None:
        for secret in profile.sensitive_values():
            sanitized = sanitized.replace(secret, "[REDACTED_PII]")
    sanitized = _EMAIL_RE.sub("[REDACTED_EMAIL]", sanitized)
    sanitized = _PHONE_RE.sub("[REDACTED_PHONE]", sanitized)
    return sanitized


def _redact_obj(value: Any, profile: CandidateProfile | None) -> Any:
    if isinstance(value, str):
        return redact_pii(value, profile)
    if isinstance(value, list):
        return [_redact_obj(v, profile) for v in value]
    if isinstance(value, tuple):
        return [_redact_obj(v, profile) for v in value]
    if isinstance(value, Mapping):
        return {k: _redact_obj(v, profile) for k, v in value.items()}
    return value


def _normalize_text(text: str) -> str:
    return _NON_ALNUM_RE.sub(" ", (text or "").lower()).strip()


def _significant_tokens(text: str) -> frozenset[str]:
    return frozenset(
        tok
        for tok in _normalize_text(text).split()
        if len(tok) >= 2 and tok not in _STOP_WORDS
    )


def validate_one_page_pdf(pdf_path: Path) -> tuple[bool, str]:
    """Fail-closed local PDF sanity check (exists, .pdf extension, non-empty, 1 page)."""
    if not pdf_path.is_file():
        return False, f"Resume PDF not found: {pdf_path.name}"
    if pdf_path.suffix.lower() != ".pdf":
        return False, f"Resume artifact must be a .pdf file: {pdf_path.name}"
    data = pdf_path.read_bytes()
    if len(data) < 8 or not data.startswith(b"%PDF-"):
        return False, f"Invalid PDF header in {pdf_path.name}"
    # Lightweight page count check when PDF contains standard /Type /Page dictionaries.
    page_markers = re.findall(rb"/Type\s*/Page\b(?!s)", data)
    if len(page_markers) > 1:
        return (
            False,
            f"Resume {pdf_path.name} failed 1-page gate ({len(page_markers)} pages detected)",
        )
    return True, f"Verified 1-page PDF ({pdf_path.name})"


class AnswerVaultMatcher:
    """Deterministic matcher resolving ATS fields from verified profile + Answer Vault."""

    _PROFILE_FIELD_RULES: tuple[tuple[str, tuple[str, ...]], ...] = (
        ("first_name", ("first name", "given name", "first_name", "firstname")),
        ("last_name", ("last name", "family name", "surname", "last_name", "lastname")),
        ("full_name", ("full name", "your name", "legal name", "name")),
        ("email", ("email", "e-mail", "email address")),
        ("phone", ("phone", "mobile", "telephone", "phone number")),
        ("linkedin_url", ("linkedin", "linkedin profile", "linkedin url")),
        ("github_url", ("github", "github profile", "github url")),
        ("website_url", ("website", "portfolio", "personal site", "personal url")),
        ("location", ("location", "city", "where are you located", "current location")),
        ("current_company", ("current company", "current employer", "company")),
        ("school", ("school", "university", "college", "alma mater")),
        ("degree", ("degree", "education level", "highest degree")),
    )

    def __init__(
        self,
        profile: CandidateProfile,
        verified_answers: Sequence[VerifiedAnswer],
    ) -> None:
        self._profile = profile
        self._answers = [
            ans
            for ans in verified_answers
            if ans.answer_text.strip()
        ]

    def match_field(self, form_field: FormField) -> tuple[str | None, str | None]:
        """Returns `(value, matched_answer_id)` or `(None, None)` when unmatched."""
        profile_val = self._match_profile(form_field)
        if profile_val:
            return self._align_with_options(profile_val, form_field.options), None

        ans = self._match_answer_vault(form_field)
        if ans is not None:
            aligned = self._align_with_options(ans.answer_text.strip(), form_field.options)
            if aligned is not None:
                return aligned, ans.id
        return None, None

    def _match_profile(self, form_field: FormField) -> str | None:
        if form_field.field_type == "email" and self._profile.email:
            return self._profile.email
        if form_field.field_type == "tel" and self._profile.phone:
            return self._profile.phone

        norm_label = _normalize_text(form_field.label)
        norm_name = _normalize_text(form_field.name or form_field.field_id)
        candidates = (norm_label, norm_name)

        for attr, cues in self._PROFILE_FIELD_RULES:
            if attr == "full_name":
                # Do not match "company name" or "preferred name" unless explicitly full/legal name.
                if any(
                    c in ("name", "full name", "your name", "legal name")
                    for c in candidates
                    if c
                ):
                    val = self._profile.full_name
                    if val:
                        return val
                continue
            for cue in cues:
                norm_cue = _normalize_text(cue)
                if any(
                    c == norm_cue or (len(norm_cue) >= 5 and norm_cue in c)
                    for c in candidates
                    if c
                ):
                    val = getattr(self._profile, attr, "")
                    if val:
                        return val

        # Check explicit local profile extra keys (exact normalized match only).
        for candidate in candidates:
            if candidate and candidate in self._profile.extra:
                return self._profile.extra[candidate]
        return None

    def _match_answer_vault(self, form_field: FormField) -> VerifiedAnswer | None:
        norm_label = _normalize_text(form_field.label)
        norm_name = _normalize_text(form_field.name or form_field.field_id)
        label_tokens = _significant_tokens(form_field.label)

        best: tuple[float, VerifiedAnswer] | None = None
        for ans in self._answers:
            norm_pat = _normalize_text(ans.question_pattern)
            norm_id = _normalize_text(ans.id)
            if not norm_pat and not norm_id:
                continue

            score = 0.0
            if norm_label and (norm_label == norm_pat or norm_label == norm_id):
                score = 1.0
            elif norm_name and (norm_name == norm_id or norm_name == norm_pat):
                score = 0.98
            elif norm_label and norm_pat and len(norm_pat) >= 8 and (
                norm_pat in norm_label or norm_label in norm_pat
            ):
                score = 0.92
            else:
                pat_tokens = _significant_tokens(ans.question_pattern)
                if label_tokens and pat_tokens:
                    overlap = len(label_tokens & pat_tokens)
                    coverage_pat = overlap / len(pat_tokens)
                    coverage_lbl = overlap / len(label_tokens)
                    if overlap >= 2 and (coverage_pat >= 0.65 or coverage_lbl >= 0.75):
                        score = 0.6 + 0.3 * max(coverage_pat, coverage_lbl)

            if score >= 0.75 and (best is None or score > best[0]):
                best = (score, ans)
        return best[1] if best is not None else None

    @staticmethod
    def _align_with_options(value: str, options: Sequence[str]) -> str | None:
        if not options:
            return value
        norm_val = _normalize_text(value)
        for opt in options:
            if _normalize_text(opt) == norm_val:
                return opt
        for opt in options:
            norm_opt = _normalize_text(opt)
            if norm_opt and (norm_opt in norm_val or norm_val in norm_opt):
                return opt
        # Fail closed if a select/radio requires one of fixed options and none match!
        return None


class BaseAtsAdapter:
    """Shared ATS form-filling, bot-check detection, and confirmation verification."""

    ats_name: str = "generic"
    confirmation_url_markers: tuple[str, ...] = ("/confirmation", "/thank-you", "/thanks")
    requires_explicit_auto_submit: bool = False

    def matches_url(self, url: str) -> bool:
        return False

    def detect_bot_check(self, page: PageSnapshot) -> str | None:
        haystack = f"{page.url}\n{page.title}\n{page.body_text}\n{page.html_snippet}".lower()
        for needle, reason in _BOT_CHECK_SIGNALS:
            if needle in haystack:
                return f"Human verification required — never bypassed ({reason})"
        return None

    def detect_security_code_prompt(self, page: PageSnapshot) -> bool:
        if page.security_code_selector:
            return True
        haystack = f"{page.title}\n{page.body_text}\n{page.html_snippet}".lower()
        return any(sig in haystack for sig in _SECURITY_CODE_SIGNALS)

    def is_confirmation_page(self, page: PageSnapshot) -> bool:
        url_lower = (page.url or "").lower()
        if any(marker in url_lower for marker in self.confirmation_url_markers):
            return True
        text_lower = f"{page.title}\n{page.body_text}".lower()
        return any(sig in text_lower for sig in _CONFIRMATION_TEXT_SIGNALS)

    def fill_form(
        self,
        driver: BrowserDriver,
        page: PageSnapshot,
        matcher: AnswerVaultMatcher,
        resume_path: Path | None,
    ) -> FillResult:
        filled_count = 0
        matched_ids: list[str] = []
        attached_resume: str | None = None
        missing: list[MissingQuestion] = []

        for form_field in page.fields:
            if form_field.field_type == "file":
                if self._is_resume_field(form_field):
                    if resume_path is not None and resume_path.is_file():
                        driver.attach_file(form_field, resume_path)
                        attached_resume = resume_path.name
                        filled_count += 1
                    elif form_field.required:
                        missing.append(
                            MissingQuestion(
                                field_id=form_field.field_id,
                                label=form_field.label or "Resume PDF",
                                field_type="file",
                                ats=self.ats_name,
                            )
                        )
                continue

            if form_field.current_value.strip():
                continue

            value, answer_id = matcher.match_field(form_field)
            if value is not None:
                driver.fill_field(form_field, value)
                filled_count += 1
                if answer_id:
                    matched_ids.append(answer_id)
            elif form_field.required:
                missing.append(
                    MissingQuestion(
                        field_id=form_field.field_id,
                        label=form_field.label or form_field.name or form_field.field_id,
                        field_type=form_field.field_type,
                        ats=self.ats_name,
                        options=form_field.options,
                    )
                )

        return FillResult(
            filled_count=filled_count,
            matched_answer_ids=tuple(matched_ids),
            attached_resume=attached_resume,
            missing_questions=tuple(missing),
        )

    @staticmethod
    def _is_resume_field(form_field: FormField) -> bool:
        blob = _normalize_text(f"{form_field.label} {form_field.name} {form_field.field_id}")
        return "cover" not in blob and (
            "resume" in blob or "cv" in blob or "file" in blob or not blob
        )


class GreenhouseAdapter(BaseAtsAdapter):
    """Adapter for Greenhouse (`job-boards.greenhouse.io`, `boards.greenhouse.io`)."""

    ats_name = ATS_GREENHOUSE
    confirmation_url_markers = ("/confirmation", "confirmation=true")

    def matches_url(self, url: str) -> bool:
        host = (urlparse(url).hostname or "").lower()
        return "greenhouse.io" in host or "gh_jid=" in url.lower()


class AshbyAdapter(BaseAtsAdapter):
    """Adapter for Ashby (`jobs.ashbyhq.com`)."""

    ats_name = ATS_ASHBY
    confirmation_url_markers = ("/confirmation", "/application-submitted", "/submitted")

    def matches_url(self, url: str) -> bool:
        host = (urlparse(url).hostname or "").lower()
        return "ashbyhq.com" in host


class LeverAdapter(BaseAtsAdapter):
    """Adapter for Lever (`jobs.lever.co`)."""

    ats_name = ATS_LEVER
    confirmation_url_markers = ("/thanks", "/confirmation")

    def matches_url(self, url: str) -> bool:
        host = (urlparse(url).hostname or "").lower()
        return "lever.co" in host


@dataclass(frozen=True)
class WorkdayAuthOutcome:
    """Result of Bitwarden-backed Workday sign-in or account creation (strictly secret-free)."""

    authenticated: bool
    page: PageSnapshot
    pause_status: ItemStatus | None = None
    message: str = ""
    created_account: bool = False
    vault_item_id: str | None = None


class WorkdayAdapter(BaseAtsAdapter):
    """Adapter for Workday (`*.myworkdayjobs.com`, `*.myworkdaysite.com`, `careers.amd.com`).

    Integrates optional `BitwardenVault` for existing portal lookup and opt-in
    strong password creation. Always fails closed on bot checks, email verification,
    locked vaults, or missing fields, and never auto-clicks final Submit unless
    `auto_submit=True` is explicitly requested.
    """

    ats_name = ATS_WORKDAY
    confirmation_url_markers = (
        "/confirmation",
        "/thank-you",
        "/thankyou",
        "/application-submitted",
        "/submitted",
    )
    requires_explicit_auto_submit = True

    _WORKDAY_HOSTS: tuple[str, ...] = (
        "myworkdayjobs.com",
        "myworkdaysite.com",
        "careers.amd.com",
    )
    _AUTH_SIGNALS: tuple[str, ...] = (
        "sign in",
        "create account",
        "verify new password",
        "already have an account",
        "forgot your password",
    )
    _CREATE_ACCOUNT_SIGNALS: tuple[str, ...] = (
        "create account",
        "verify new password",
        "confirm password",
        "re-enter password",
    )

    def matches_url(self, url: str) -> bool:
        parsed = urlparse(url)
        host = (parsed.hostname or "").lower()
        path = (parsed.path or "").lower()
        if any(host == h or host.endswith(f".{h}") for h in self._WORKDAY_HOSTS):
            return True
        return "/wday/" in path

    def is_auth_page(self, page: PageSnapshot) -> bool:
        has_password_field = any(f.field_type == "password" for f in page.fields)
        if has_password_field:
            return True
        haystack = f"{page.title}\n{page.body_text}".lower()
        return any(sig in haystack for sig in self._AUTH_SIGNALS) and any(
            f.field_type in ("email", "text")
            and ("email" in _normalize_text(f"{f.label} {f.name} {f.field_id}"))
            for f in page.fields
        )

    def is_create_account_page(self, page: PageSnapshot) -> bool:
        password_fields = [f for f in page.fields if f.field_type == "password"]
        if len(password_fields) >= 2:
            return True
        haystack = f"{page.title}\n{page.body_text}".lower()
        return any(sig in haystack for sig in self._CREATE_ACCOUNT_SIGNALS)

    def authenticate_with_vault(
        self,
        *,
        driver: BrowserDriver,
        page: PageSnapshot,
        profile: CandidateProfile,
        vault: BitwardenVault | None,
        allow_account_creation: bool = False,
    ) -> WorkdayAuthOutcome:
        """Handles Workday sign-in or opt-in account creation via Bitwarden CLI.

        Secrets exist only as local variables during Playwright `fill_field` and are
        never stored in the returned `WorkdayAuthOutcome` or emitted to logs.
        """
        bot_reason = self.detect_bot_check(page)
        if bot_reason is not None:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.BOT_CHECK,
                message=bot_reason,
            )

        if self.detect_security_code_prompt(page):
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.CODE_REQUIRED,
                message="Workday email verification required before continuing.",
            )

        if vault is None:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message="Workday sign-in required — configure and unlock Bitwarden CLI (`bw`) to authenticate.",
            )

        vault_status = vault.status()
        if not vault_status.installed or vault_status.status == VaultStatus.UNAVAILABLE:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=vault_status.hint,
            )
        if vault_status.status != VaultStatus.UNLOCKED:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=vault_status.hint,
            )

        domain = normalize_domain(page.url)
        candidate_email = profile.email.strip()
        if not domain or not candidate_email:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message="Workday sign-in requires a valid portal domain and configured profile email.",
            )

        email_field = next(
            (
                f
                for f in page.fields
                if f.field_type in ("email", "text")
                and any(
                    cue in _normalize_text(f"{f.label} {f.name} {f.field_id}")
                    for cue in ("email", "username", "user name", "login")
                )
            ),
            None,
        )
        password_fields = [f for f in page.fields if f.field_type == "password"]
        if email_field is None or not password_fields:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=f"Workday auth form on {domain} is missing recognizable email/password fields.",
            )

        try:
            existing_ref = vault.find_login(domain, email=candidate_email)
        except (BitwardenLockedError, BitwardenUnavailableError, BitwardenError) as exc:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=f"Bitwarden lookup failed for {domain}: {exc}",
            )

        if existing_ref is not None:
            try:
                transient_pw = vault.get_password(existing_ref.item_id)
            except (BitwardenLockedError, BitwardenUnavailableError, BitwardenError) as exc:
                return WorkdayAuthOutcome(
                    authenticated=False,
                    page=page,
                    pause_status=ItemStatus.NEEDS_INPUT,
                    message=f"Bitwarden password fetch failed for {domain}: {exc}",
                )
            try:
                driver.fill_field(email_field, existing_ref.username or candidate_email)
                driver.fill_field(password_fields[0], transient_pw)
                next_page = driver.submit_form(page.submit_selector)
            finally:
                transient_pw = ""
            return WorkdayAuthOutcome(
                authenticated=True,
                page=next_page,
                message=f"Signed into Workday portal {domain} via Bitwarden item '{existing_ref.name}'.",
                created_account=False,
                vault_item_id=existing_ref.item_id,
            )

        if not allow_account_creation:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=(
                    f"No Bitwarden login found for {domain}; enable allow_account_creation "
                    "to generate and save a new portal credential."
                ),
            )

        try:
            created_cred = vault.create_login(
                name=f"Workday - {domain}",
                url=f"https://{domain}",
                username=candidate_email,
            )
        except (BitwardenLockedError, BitwardenUnavailableError, BitwardenError) as exc:
            return WorkdayAuthOutcome(
                authenticated=False,
                page=page,
                pause_status=ItemStatus.NEEDS_INPUT,
                message=f"Bitwarden account creation failed for {domain}: {exc}",
            )

        try:
            driver.fill_field(email_field, candidate_email)
            pw_value = created_cred.reveal_password()
            # Populate both password and verify/confirm password fields when present.
            for pw_field in password_fields[:2]:
                driver.fill_field(pw_field, pw_value)
            pw_value = ""
            next_page = driver.submit_form(page.submit_selector)
            item_id = created_cred.item_id
        finally:
            created_cred.clear()

        return WorkdayAuthOutcome(
            authenticated=True,
            page=next_page,
            message=f"Created and saved new Workday Bitwarden login for {domain} (item {item_id}).",
            created_account=True,
            vault_item_id=item_id,
        )


class IcimsAdapter(BaseAtsAdapter):
    """Adapter for iCIMS (`*.icims.com`) portals with fail-closed gates."""

    ats_name = ATS_ICIMS
    confirmation_url_markers = (
        "/confirmation",
        "/thankyou",
        "/thank-you",
        "/submitted",
        "submitted=1",
    )
    requires_explicit_auto_submit = True

    def matches_url(self, url: str) -> bool:
        host = (urlparse(url).hostname or "").lower()
        return host == "icims.com" or host.endswith(".icims.com")


ADAPTER_REGISTRY: Mapping[str, BaseAtsAdapter] = {
    ATS_GREENHOUSE: GreenhouseAdapter(),
    ATS_ASHBY: AshbyAdapter(),
    ATS_LEVER: LeverAdapter(),
    ATS_WORKDAY: WorkdayAdapter(),
    ATS_ICIMS: IcimsAdapter(),
}


def resolve_adapter(ats_name: str, apply_url: str) -> BaseAtsAdapter | None:
    key = (ats_name or "").strip().lower()
    if key in ADAPTER_REGISTRY:
        return ADAPTER_REGISTRY[key]
    for adapter in ADAPTER_REGISTRY.values():
        if adapter.matches_url(apply_url):
            return adapter
    return None


class HumanVerificationRequired(ApplyRunnerError):
    """A challenge appeared after the initial page snapshot."""

    status = ItemStatus.BOT_CHECK


class SecurityCodeRequired(HumanVerificationRequired):
    status = ItemStatus.CODE_REQUIRED


# Playwright can wait for a disabled control after Python has checked the page.
# Capture before page handlers and latch a refusal through the whole input sequence.
_INSTALL_SUBMIT_GUARD = """({bot, code, codeField}) => {
    let blocked = null;
    let codeInput = null;
    function guard(event) {
        if (event.type === 'keydown' && event.key !== 'Enter') return;
        try {
            const text = [document.title, document.body.innerText,
                          document.documentElement.outerHTML].join('\\n').toLowerCase();
            const page = location.href.toLowerCase() + '\\n' + text;
            const codeAction = codeInput?.isConnected && (event.target === codeInput ||
                (codeInput.form && codeInput.form === (event.target.form || event.target)));
            if (bot.some(signal => page.includes(signal))) blocked = 'bot_check';
            else if (!blocked && !codeAction &&
                     (code.some(signal => text.includes(signal)) || document.querySelector(codeField))) {
                blocked = 'code_required';
            }
        } catch {
            blocked = 'bot_check';
        }
        if (blocked) {
            event.preventDefault();
            event.stopImmediatePropagation();
        }
    }
    const events = ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click', 'submit', 'keydown'];
    for (const type of events) window.addEventListener(type, guard, true);
    Object.defineProperty(window, '__huntSubmitGuard', {value: input => {
        codeInput = input;
        return blocked;
    }});
}"""
_CODE_FIELD_SELECTOR = (
    'input:not([type="hidden"]):is([name*="security" i], [name*="verification" i], '
    '[autocomplete="one-time-code"], [id="security_code"], [id="verification_code"])'
)


class PlaywrightBrowserDriver:
    """Lazy Playwright sync_api driver used only during live browser runs."""

    def __init__(self, *, headless: bool = False, timeout_ms: int = 20_000) -> None:
        try:
            from playwright.sync_api import sync_playwright  # type: ignore[import-not-found]
        except ImportError as exc:
            raise PlaywrightUnavailableError(
                "Playwright is not installed. Install `playwright` (or run `--mode dry_run` for offline preflight)."
            ) from exc

        self._pw = sync_playwright().start()
        self._browser = self._pw.chromium.launch(headless=headless)
        self._context = self._browser.new_context()
        signals = json.dumps({
            "bot": [key for key, _ in _BOT_CHECK_SIGNALS],
            "code": _SECURITY_CODE_SIGNALS,
            "codeField": _CODE_FIELD_SELECTOR,
        })
        self._context.add_init_script(script=f"({_INSTALL_SUBMIT_GUARD})({signals})")
        self._page = self._context.new_page()
        self._page.set_default_timeout(timeout_ms)

    def goto(self, url: str) -> PageSnapshot:
        self._page.goto(url, wait_until="domcontentloaded")
        return self._snapshot()

    def _check_dispatch(self, code_input: Any = None) -> None:
        blocked = self._page.evaluate(
            "input => window.__huntSubmitGuard ? window.__huntSubmitGuard(input) : 'bot_check'",
            code_input,
        )
        if blocked == ItemStatus.CODE_REQUIRED.value:
            raise SecurityCodeRequired("Verification code required before proceeding.")
        if blocked:
            raise HumanVerificationRequired("Human verification required — action stopped.")

    def _check_before_action(self, *, entering_code: bool = False) -> None:
        page = self._page_signals()
        adapter = BaseAtsAdapter()
        reason = adapter.detect_bot_check(page)
        if reason:
            raise HumanVerificationRequired(reason)
        self._check_dispatch()
        if not entering_code and (
            adapter.detect_security_code_prompt(page) or self._page.locator(_CODE_FIELD_SELECTOR).count()
        ):
            raise SecurityCodeRequired("Verification code required before proceeding.")

    def fill_field(self, field: FormField, value: str) -> None:
        self._check_before_action()
        locator = self._page.locator(field.selector).first
        if field.field_type == "select":
            locator.select_option(label=value)
        elif field.field_type in ("radio", "checkbox"):
            locator.check()
        else:
            locator.fill(value)

    def attach_file(self, field: FormField, file_path: Path) -> None:
        self._check_before_action()
        self._page.locator(field.selector).first.set_input_files(str(file_path))

    def enter_security_code(self, selector: str, code: str) -> PageSnapshot:
        from playwright.sync_api import Error as PlaywrightError

        self._check_before_action(entering_code=True)
        try:
            field = self._page.locator(selector).first.element_handle()
            self._check_before_action(entering_code=True)
            field.fill(code)
            self._check_before_action(entering_code=True)
            if not field.evaluate("el => el.isConnected && el === document.activeElement"):
                raise SecurityCodeRequired("Verification field changed; inspect the page before resuming.")
            self._check_dispatch(field)
            try:
                field.press("Enter")
            finally:
                self._check_dispatch()
        except PlaywrightError as exc:
            raise SecurityCodeRequired("Code entry interrupted; verify manually before resuming.") from exc
        self._page.wait_for_timeout(1200)
        return self._snapshot()

    def submit_form(self, submit_selector: str | None) -> PageSnapshot:
        sel = submit_selector or "button[type='submit'], input[type='submit']"
        self._check_before_action()
        from playwright.sync_api import TimeoutError as PlaywrightTimeoutError

        try:
            self._page.locator(sel).first.click()
        except PlaywrightTimeoutError:
            self._check_before_action()
            raise
        self._check_dispatch()
        self._page.wait_for_timeout(1500)
        return self._snapshot()

    def close(self) -> None:
        try:
            self._context.close()
        finally:
            try:
                self._browser.close()
            finally:
                self._pw.stop()

    def _page_signals(self) -> PageSnapshot:
        return PageSnapshot(
            url=self._page.url,
            title=self._page.title(),
            body_text=self._page.locator("body").inner_text(),
            html_snippet=self._page.content(),
        )

    def _snapshot(self) -> PageSnapshot:
        signals = self._page_signals()
        raw_fields = self._page.evaluate(
            """() => {
                const nodes = Array.from(document.querySelectorAll('input, textarea, select'));
                return nodes.map((el, idx) => {
                    const tag = el.tagName.toLowerCase();
                    const type = tag === 'input' ? (el.type || 'text').toLowerCase() : tag;
                    if (['hidden', 'submit', 'button', 'image', 'reset'].includes(type)) return null;
                    const id = el.id || `field_${idx}`;
                    const name = el.name || '';
                    let label = el.getAttribute('aria-label') || el.placeholder || '';
                    if (!label && el.id) {
                        const lbl = document.querySelector(`label[for="${CSS.escape(el.id)}"]`);
                        if (lbl) label = lbl.innerText || '';
                    }
                    const options = tag === 'select'
                        ? Array.from(el.options).map(o => (o.textContent || '').trim()).filter(Boolean)
                        : [];
                    const selector = el.id ? `#${CSS.escape(el.id)}` : `${tag}[name="${name}"]`;
                    return {
                        field_id: id,
                        name,
                        label: label.trim(),
                        field_type: type,
                        required: Boolean(el.required || el.getAttribute('aria-required') === 'true'),
                        selector,
                        options,
                        current_value: (el.value || '').trim(),
                    };
                }).filter(Boolean);
            }"""
        )
        fields = tuple(
            FormField(
                field_id=str(f["field_id"]),
                name=str(f["name"]),
                label=str(f["label"]),
                field_type=str(f["field_type"]),
                required=bool(f["required"]),
                selector=str(f["selector"]),
                options=tuple(str(o) for o in f.get("options", ())),
                current_value=str(f.get("current_value", "")),
            )
            for f in raw_fields
        )
        code_sel = next(
            (
                f.selector
                for f in fields
                if "security" in f.name.lower()
                or "verification" in f.name.lower()
                or "security code" in f.label.lower()
            ),
            None,
        )
        return PageSnapshot(
            url=signals.url,
            title=signals.title,
            body_text=signals.body_text,
            html_snippet=signals.html_snippet,
            fields=fields,
            security_code_selector=code_sel,
        )


def ensure_apply_tables(conn: sqlite3.Connection) -> None:
    """Idempotently creates `apply_runs` and `apply_run_items` when absent (test/CLI safety)."""
    conn.executescript(
        """
        CREATE TABLE IF NOT EXISTS apply_runs (
            id TEXT PRIMARY KEY,
            mode TEXT NOT NULL,
            status TEXT NOT NULL,
            total_items INTEGER NOT NULL DEFAULT 0,
            confirmed_count INTEGER NOT NULL DEFAULT 0,
            paused_count INTEGER NOT NULL DEFAULT 0,
            failed_count INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS apply_run_items (
            id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL,
            opportunity_id TEXT NOT NULL,
            ats TEXT NOT NULL,
            apply_url TEXT NOT NULL,
            resume_path TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL,
            missing_questions_json TEXT NOT NULL DEFAULT '[]',
            provided_code TEXT,
            confirmation_url TEXT,
            last_message TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL,
            FOREIGN KEY (run_id) REFERENCES apply_runs(id) ON DELETE CASCADE
        );
        """
    )


class ApplyRunRepository:
    """Thin SQLite repository over local HuntOS `apply_runs`, `apply_run_items`, `opportunities`, and `candidate_answers`."""

    def __init__(self, db_path: Path) -> None:
        self._db_path = db_path
        self._conn = sqlite3.connect(str(db_path))
        self._conn.row_factory = sqlite3.Row
        self._conn.execute("PRAGMA foreign_keys = ON;")
        ensure_apply_tables(self._conn)

    def close(self) -> None:
        self._conn.close()

    def load_verified_answers(self) -> list[VerifiedAnswer]:
        cur = self._conn.execute(
            """
            SELECT id, category, question_pattern, answer_text, notes, hit_count
            FROM candidate_answers
            WHERE lower(status) = 'verified' AND trim(answer_text) != ''
            ORDER BY hit_count DESC, id ASC
            """
        )
        return [
            VerifiedAnswer(
                id=str(row["id"]),
                category=str(row["category"]),
                question_pattern=str(row["question_pattern"]),
                answer_text=str(row["answer_text"]),
                notes=str(row["notes"] or ""),
                hit_count=int(row["hit_count"] or 0),
            )
            for row in cur.fetchall()
        ]

    def load_run_items(self, run_id: str) -> list[ApplyRunItem]:
        cur = self._conn.execute(
            """
            SELECT i.id, i.run_id, i.opportunity_id, i.ats, i.apply_url, i.resume_path,
                   i.status, i.provided_code, i.missing_questions_json, i.confirmation_url,
                   i.last_message,
                   COALESCE(o.company_name, '') AS company_name,
                   COALESCE(o.role, '') AS role,
                   COALESCE(o.resume, '') AS opp_resume
            FROM apply_run_items i
            LEFT JOIN opportunities o ON o.id = i.opportunity_id
            WHERE i.run_id = ?
            ORDER BY i.id ASC
            """,
            (run_id,),
        )
        items: list[ApplyRunItem] = []
        for row in cur.fetchall():
            resume = str(row["resume_path"] or "").strip() or str(row["opp_resume"] or "").strip()
            items.append(
                ApplyRunItem(
                    id=str(row["id"]),
                    run_id=str(row["run_id"]),
                    opportunity_id=str(row["opportunity_id"]),
                    company_name=str(row["company_name"] or ""),
                    role=str(row["role"] or ""),
                    ats=str(row["ats"] or ""),
                    apply_url=str(row["apply_url"] or ""),
                    resume_path=resume,
                    status=str(row["status"] or ItemStatus.QUEUED.value),
                    provided_code=row["provided_code"],
                    missing_questions_json=str(row["missing_questions_json"] or "[]"),
                    confirmation_url=row["confirmation_url"],
                    last_message=str(row["last_message"] or ""),
                )
            )
        return items

    def set_provided_code(self, item_id: str, code: str) -> None:
        self._conn.execute(
            """
            UPDATE apply_run_items
            SET provided_code = ?, updated_at = ?
            WHERE id = ?
            """,
            (code.strip(), utc_now_iso(), item_id),
        )
        self._conn.commit()

    def update_item(
        self,
        item_id: str,
        *,
        status: ItemStatus,
        last_message: str,
        missing_questions: Sequence[MissingQuestion] = (),
        confirmation_url: str | None = None,
        clear_provided_code: bool = False,
    ) -> None:
        missing_json = json.dumps([q.to_dict() for q in missing_questions])
        now = utc_now_iso()
        if clear_provided_code:
            self._conn.execute(
                """
                UPDATE apply_run_items
                SET status = ?, missing_questions_json = ?, confirmation_url = ?,
                    last_message = ?, provided_code = NULL, updated_at = ?
                WHERE id = ?
                """,
                (status.value, missing_json, confirmation_url, last_message, now, item_id),
            )
        else:
            self._conn.execute(
                """
                UPDATE apply_run_items
                SET status = ?, missing_questions_json = ?, confirmation_url = ?,
                    last_message = ?, updated_at = ?
                WHERE id = ?
                """,
                (status.value, missing_json, confirmation_url, last_message, now, item_id),
            )
        self._conn.commit()

    def increment_answer_hits(self, answer_ids: Sequence[str]) -> None:
        unique_ids = sorted(set(a for a in answer_ids if a))
        if not unique_ids:
            return
        now = utc_now_iso()
        for aid in unique_ids:
            self._conn.execute(
                """
                UPDATE candidate_answers
                SET hit_count = hit_count + 1, updated_at = ?
                WHERE id = ?
                """,
                (now, aid),
            )
        self._conn.commit()

    def mark_opportunity_submitted(self, opportunity_id: str, *, today: str) -> None:
        """Marks opportunity `submitted` on campaign day `today`.

        A draft's stored date is not proof of submission, so confirming a draft records `today`.
        A row that was already submitted keeps its original `applied_date`.
        """
        cur = self._conn.execute(
            "SELECT status, applied_date, submitted_via FROM opportunities WHERE id = ?",
            (opportunity_id,),
        )
        row = cur.fetchone()
        if row is None:
            return
        existing_date = str(row["applied_date"] or "").strip()
        was_draft = str(row["status"] or "").strip() in PRE_SUBMISSION_STATUSES
        applied_date = existing_date if existing_date and not was_draft else today
        existing_via = str(row["submitted_via"] or "").strip()
        submitted_via = existing_via if existing_via and existing_via != "none" else "agent_auto"
        self._conn.execute(
            """
            UPDATE opportunities
            SET status = 'submitted', applied_date = ?, submitted_via = ?
            WHERE id = ?
            """,
            (applied_date, submitted_via, opportunity_id),
        )
        self._conn.commit()

    def update_run_summary(
        self,
        run_id: str,
        *,
        mode: ApplyMode,
        status: RunStatus,
        total_items: int,
        confirmed_count: int,
        paused_count: int,
        failed_count: int,
    ) -> None:
        now = utc_now_iso()
        cur = self._conn.execute("SELECT id FROM apply_runs WHERE id = ?", (run_id,))
        if cur.fetchone() is None:
            self._conn.execute(
                """
                INSERT INTO apply_runs (
                    id, mode, status, total_items, confirmed_count, paused_count,
                    failed_count, created_at, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                (
                    run_id,
                    mode.value,
                    status.value,
                    total_items,
                    confirmed_count,
                    paused_count,
                    failed_count,
                    now,
                    now,
                ),
            )
        else:
            self._conn.execute(
                """
                UPDATE apply_runs
                SET mode = ?, status = ?, total_items = ?, confirmed_count = ?,
                    paused_count = ?, failed_count = ?, updated_at = ?
                WHERE id = ?
                """,
                (
                    mode.value,
                    status.value,
                    total_items,
                    confirmed_count,
                    paused_count,
                    failed_count,
                    now,
                    run_id,
                ),
            )
        self._conn.commit()


def load_candidate_profile(profile_path: Path | None) -> CandidateProfile:
    if profile_path is None or not profile_path.is_file():
        return CandidateProfile()
    raw = json.loads(profile_path.read_text(encoding="utf-8"))
    if not isinstance(raw, Mapping):
        raise ApplyRunnerError("Candidate profile JSON must be an object.")
    return CandidateProfile.from_dict(raw)


def _resolve_resume_path(raw_resume: str, resume_dir: Path | None) -> Path | None:
    cleaned = (raw_resume or "").strip()
    if not cleaned:
        return None
    direct = Path(cleaned)
    if direct.is_file():
        return direct
    if resume_dir is not None:
        candidate = resume_dir / Path(cleaned).name
        if candidate.is_file():
            return candidate
        joined = resume_dir / cleaned
        if joined.is_file():
            return joined
    return direct if direct.is_absolute() else (resume_dir / cleaned if resume_dir else direct)


class ApplyOrchestrator:
    """Executes one `apply_runs` batch with fail-closed safety invariants and NDJSON events."""

    def __init__(
        self,
        repo: ApplyRunRepository,
        profile: CandidateProfile,
        *,
        mode: ApplyMode,
        resume_dir: Path | None = None,
        driver_factory: Callable[[], BrowserDriver] | None = None,
        stdout: TextIO | None = None,
        vault: BitwardenVault | None = None,
        allow_account_creation: bool = False,
        auto_submit: bool = False,
    ) -> None:
        self._repo = repo
        self._profile = profile
        self._mode = mode
        self._resume_dir = resume_dir
        self._driver_factory = driver_factory
        self._stdout = stdout if stdout is not None else sys.stdout
        self._vault = vault
        self._allow_account_creation = allow_account_creation
        self._auto_submit = auto_submit

    def _emit(self, event_name: str, run_id: str, **fields: Any) -> None:
        payload: dict[str, Any] = {
            "event": event_name,
            "run_id": run_id,
            "mode": self._mode.value,
            "timestamp": utc_now_iso(),
        }
        for key, value in fields.items():
            payload[key] = _redact_obj(value, self._profile)
        self._stdout.write(json.dumps(payload, separators=(",", ":")) + "\n")
        self._stdout.flush()

    def run(
        self,
        run_id: str,
        *,
        provided_codes: Mapping[str, str] | None = None,
    ) -> dict[str, Any]:
        if provided_codes:
            for item_id, code in provided_codes.items():
                if not _SECURITY_CODE_RE.match(code.strip()):
                    raise ApplyRunnerError(
                        f"Invalid security code format for item '{item_id}'."
                    )
                self._repo.set_provided_code(item_id, code.strip())

        verified_answers = self._repo.load_verified_answers()
        matcher = AnswerVaultMatcher(self._profile, verified_answers)
        items = self._repo.load_run_items(run_id)

        self._repo.update_run_summary(
            run_id,
            mode=self._mode,
            status=RunStatus.RUNNING,
            total_items=len(items),
            confirmed_count=0,
            paused_count=0,
            failed_count=0,
        )
        self._emit(
            "preflight",
            run_id,
            total_items=len(items),
            verified_answers_count=len(verified_answers),
            profile_loaded=bool(self._profile.email or self._profile.first_name),
        )

        driver: BrowserDriver | None = None
        confirmed = 0
        paused = 0
        failed = 0

        try:
            for item in items:
                if item.status == ItemStatus.CONFIRMED.value:
                    confirmed += 1
                    continue
                # The Rust pre-flight gate owns these verdicts; never open their forms.
                if item.status == ItemStatus.PREFLIGHT_BLOCKED.value:
                    failed += 1
                    continue
                if item.status == ItemStatus.CANCELLED.value:
                    continue

                self._emit(
                    "item_started",
                    run_id,
                    item_id=item.id,
                    opportunity_id=item.opportunity_id,
                    company=item.company_name,
                    ats=item.ats,
                )

                adapter = resolve_adapter(item.ats, item.apply_url)
                if adapter is None:
                    msg = f"Unsupported ATS adapter for '{item.ats or item.apply_url}'"
                    self._repo.update_item(
                        item.id,
                        status=ItemStatus.FAILED,
                        last_message=redact_pii(msg, self._profile),
                    )
                    self._emit(
                        "item_paused",
                        run_id,
                        item_id=item.id,
                        status=ItemStatus.FAILED.value,
                        reason=msg,
                    )
                    failed += 1
                    continue

                if not re.match(r"^https?://", item.apply_url or "", re.IGNORECASE):
                    msg = "Invalid apply_url: must start with http:// or https://"
                    self._repo.update_item(
                        item.id,
                        status=ItemStatus.FAILED,
                        last_message=msg,
                    )
                    self._emit(
                        "item_paused",
                        run_id,
                        item_id=item.id,
                        status=ItemStatus.FAILED.value,
                        reason=msg,
                    )
                    failed += 1
                    continue

                resume_path = _resolve_resume_path(item.resume_path, self._resume_dir)
                if resume_path is not None:
                    ok_pdf, pdf_msg = validate_one_page_pdf(resume_path)
                    if not ok_pdf:
                        self._repo.update_item(
                            item.id,
                            status=ItemStatus.FAILED,
                            last_message=redact_pii(pdf_msg, self._profile),
                        )
                        self._emit(
                            "item_paused",
                            run_id,
                            item_id=item.id,
                            status=ItemStatus.FAILED.value,
                            reason=pdf_msg,
                        )
                        failed += 1
                        continue

                if self._mode == ApplyMode.DRY_RUN and self._driver_factory is None:
                    msg = (
                        f"Dry-run preflight ready via {adapter.ats_name} adapter "
                        f"(resume: {resume_path.name if resume_path else 'none'})"
                    )
                    self._repo.update_item(
                        item.id,
                        status=ItemStatus.DRY_RUN_READY,
                        last_message=redact_pii(msg, self._profile),
                    )
                    self._emit(
                        "item_paused",
                        run_id,
                        item_id=item.id,
                        status=ItemStatus.DRY_RUN_READY.value,
                        reason=msg,
                    )
                    paused += 1
                    continue

                if driver is None:
                    driver = (
                        self._driver_factory()
                        if self._driver_factory is not None
                        else PlaywrightBrowserDriver()
                    )

                try:
                    outcome_status = self._process_with_browser(
                        run_id=run_id,
                        item=item,
                        adapter=adapter,
                        driver=driver,
                        matcher=matcher,
                        resume_path=resume_path,
                    )
                except HumanVerificationRequired as exc:
                    outcome_status = exc.status
                    reason = redact_pii(str(exc), self._profile)
                    self._repo.update_item(
                        item.id, status=outcome_status, last_message=reason, clear_provided_code=True
                    )
                    self._emit(
                        "item_paused", run_id, item_id=item.id, opportunity_id=item.opportunity_id,
                        status=outcome_status.value, reason=reason,
                    )
                if outcome_status == ItemStatus.CONFIRMED:
                    confirmed += 1
                elif outcome_status == ItemStatus.FAILED:
                    failed += 1
                else:
                    paused += 1
        finally:
            if driver is not None:
                driver.close()

        final_status = (
            RunStatus.COMPLETED
            if paused == 0 and failed == 0
            else (RunStatus.FAILED if failed > 0 and confirmed == 0 and paused == 0 else RunStatus.PAUSED)
        )
        self._repo.update_run_summary(
            run_id,
            mode=self._mode,
            status=final_status,
            total_items=len(items),
            confirmed_count=confirmed,
            paused_count=paused,
            failed_count=failed,
        )
        summary = {
            "run_id": run_id,
            "status": final_status.value,
            "total_items": len(items),
            "confirmed": confirmed,
            "paused": paused,
            "failed": failed,
        }
        self._emit(
            "run_completed",
            run_id,
            status=final_status.value,
            total_items=len(items),
            confirmed=confirmed,
            paused=paused,
            failed=failed,
        )
        return summary

    def _process_with_browser(
        self,
        *,
        run_id: str,
        item: ApplyRunItem,
        adapter: BaseAtsAdapter,
        driver: BrowserDriver,
        matcher: AnswerVaultMatcher,
        resume_path: Path | None,
    ) -> ItemStatus:
        page = driver.goto(item.apply_url)

        bot_reason = adapter.detect_bot_check(page)
        if bot_reason is not None:
            safe_reason = redact_pii(bot_reason, self._profile)
            self._repo.update_item(
                item.id,
                status=ItemStatus.BOT_CHECK,
                last_message=safe_reason,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.BOT_CHECK.value,
                reason=safe_reason,
            )
            return ItemStatus.BOT_CHECK

        if adapter.detect_security_code_prompt(page):
            return self._handle_security_code_stage(
                run_id=run_id,
                item=item,
                adapter=adapter,
                driver=driver,
                page=page,
            )

        if isinstance(adapter, WorkdayAdapter) and adapter.is_auth_page(page):
            auth_outcome = adapter.authenticate_with_vault(
                driver=driver,
                page=page,
                profile=self._profile,
                vault=self._vault,
                allow_account_creation=self._allow_account_creation,
            )
            if not auth_outcome.authenticated:
                pause_st = auth_outcome.pause_status or ItemStatus.NEEDS_INPUT
                safe_msg = redact_pii(auth_outcome.message, self._profile)
                self._repo.update_item(
                    item.id,
                    status=pause_st,
                    last_message=safe_msg,
                )
                self._emit(
                    "item_paused",
                    run_id,
                    item_id=item.id,
                    opportunity_id=item.opportunity_id,
                    status=pause_st.value,
                    reason=safe_msg,
                )
                return pause_st

            self._emit(
                "portal_authenticated",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                ats=adapter.ats_name,
                created_account=auth_outcome.created_account,
                vault_item_id=auth_outcome.vault_item_id,
            )
            page = auth_outcome.page

            post_auth_bot = adapter.detect_bot_check(page)
            if post_auth_bot is not None:
                safe_reason = redact_pii(post_auth_bot, self._profile)
                self._repo.update_item(
                    item.id,
                    status=ItemStatus.BOT_CHECK,
                    last_message=safe_reason,
                )
                self._emit(
                    "item_paused",
                    run_id,
                    item_id=item.id,
                    opportunity_id=item.opportunity_id,
                    status=ItemStatus.BOT_CHECK.value,
                    reason=safe_reason,
                )
                return ItemStatus.BOT_CHECK

            if adapter.detect_security_code_prompt(page):
                return self._handle_security_code_stage(
                    run_id=run_id,
                    item=item,
                    adapter=adapter,
                    driver=driver,
                    page=page,
                )

            if adapter.is_auth_page(page):
                safe_msg = (
                    "Workday portal remained on sign-in screen after authentication — "
                    "verify portal credentials in Bitwarden."
                )
                self._repo.update_item(
                    item.id,
                    status=ItemStatus.NEEDS_INPUT,
                    last_message=safe_msg,
                )
                self._emit(
                    "item_paused",
                    run_id,
                    item_id=item.id,
                    opportunity_id=item.opportunity_id,
                    status=ItemStatus.NEEDS_INPUT.value,
                    reason=safe_msg,
                )
                return ItemStatus.NEEDS_INPUT

        fill_result = adapter.fill_form(driver, page, matcher, resume_path)
        self._repo.increment_answer_hits(fill_result.matched_answer_ids)

        if fill_result.missing_questions:
            labels = ", ".join(q.label for q in fill_result.missing_questions)
            msg = redact_pii(
                f"Paused on {len(fill_result.missing_questions)} required custom question(s): {labels}",
                self._profile,
            )
            self._repo.update_item(
                item.id,
                status=ItemStatus.NEEDS_INPUT,
                missing_questions=fill_result.missing_questions,
                last_message=msg,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.NEEDS_INPUT.value,
                missing_questions=[q.to_dict() for q in fill_result.missing_questions],
                reason=msg,
            )
            return ItemStatus.NEEDS_INPUT

        if self._mode in (ApplyMode.DRY_RUN, ApplyMode.DRAFT_ONLY) or (
            adapter.requires_explicit_auto_submit and not self._auto_submit
        ):
            st = (
                ItemStatus.DRY_RUN_READY
                if self._mode == ApplyMode.DRY_RUN
                else ItemStatus.DRAFT_READY
            )
            suffix = (
                " — stopped before Submit (explicit auto_submit required)"
                if adapter.requires_explicit_auto_submit and not self._auto_submit
                else " — stopped before Submit"
            )
            msg = (
                f"Verified draft ready ({fill_result.filled_count} fields filled, "
                f"resume: {fill_result.attached_resume or 'none'}){suffix}"
            )
            self._repo.update_item(
                item.id,
                status=st,
                last_message=redact_pii(msg, self._profile),
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=st.value,
                filled_count=fill_result.filled_count,
                reason=msg,
            )
            return st

        # submit_verified mode with ZERO missing questions and ZERO bot checks
        post_page = driver.submit_form(page.submit_selector)

        post_bot = adapter.detect_bot_check(post_page)
        if post_bot is not None:
            safe_reason = redact_pii(post_bot, self._profile)
            self._repo.update_item(
                item.id,
                status=ItemStatus.BOT_CHECK,
                last_message=safe_reason,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.BOT_CHECK.value,
                reason=safe_reason,
            )
            return ItemStatus.BOT_CHECK

        if adapter.detect_security_code_prompt(post_page):
            return self._handle_security_code_stage(
                run_id=run_id,
                item=item,
                adapter=adapter,
                driver=driver,
                page=post_page,
            )

        if adapter.is_confirmation_page(post_page):
            return self._confirm_item(run_id, item, post_page)

        msg = "Submit clicked but confirmation page was not verified — inspect manually."
        self._repo.update_item(
            item.id,
            status=ItemStatus.FAILED,
            last_message=redact_pii(msg, self._profile),
        )
        self._emit(
            "item_paused",
            run_id,
            item_id=item.id,
            opportunity_id=item.opportunity_id,
            status=ItemStatus.FAILED.value,
            reason=msg,
        )
        return ItemStatus.FAILED

    def _handle_security_code_stage(
        self,
        *,
        run_id: str,
        item: ApplyRunItem,
        adapter: BaseAtsAdapter,
        driver: BrowserDriver,
        page: PageSnapshot,
    ) -> ItemStatus:
        code = (item.provided_code or "").strip()
        if not code:
            msg = "Email security code required — supply code via HuntOS UI or --provide-code to resume."
            self._repo.update_item(
                item.id,
                status=ItemStatus.CODE_REQUIRED,
                last_message=msg,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.CODE_REQUIRED.value,
                reason=msg,
            )
            return ItemStatus.CODE_REQUIRED

        if self._mode != ApplyMode.SUBMIT_VERIFIED:
            msg = "Email security code prompt detected; switch to submit_verified mode to resume with provided code."
            self._repo.update_item(
                item.id,
                status=ItemStatus.CODE_REQUIRED,
                last_message=msg,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.CODE_REQUIRED.value,
                reason=msg,
            )
            return ItemStatus.CODE_REQUIRED

        selector = page.security_code_selector or "input[name='security_code']"
        resumed_page = driver.enter_security_code(selector, code)
        bot_reason = adapter.detect_bot_check(resumed_page)
        if bot_reason is not None:
            safe_reason = redact_pii(bot_reason, self._profile)
            self._repo.update_item(
                item.id,
                status=ItemStatus.BOT_CHECK,
                last_message=safe_reason,
                clear_provided_code=True,
            )
            self._emit(
                "item_paused",
                run_id,
                item_id=item.id,
                opportunity_id=item.opportunity_id,
                status=ItemStatus.BOT_CHECK.value,
                reason=safe_reason,
            )
            return ItemStatus.BOT_CHECK

        if adapter.is_confirmation_page(resumed_page):
            return self._confirm_item(run_id, item, resumed_page, clear_code=True)

        msg = "Security code submitted but confirmation was not detected; provide a fresh code or verify manually."
        self._repo.update_item(
            item.id,
            status=ItemStatus.CODE_REQUIRED,
            last_message=msg,
            clear_provided_code=True,
        )
        self._emit(
            "item_paused",
            run_id,
            item_id=item.id,
            opportunity_id=item.opportunity_id,
            status=ItemStatus.CODE_REQUIRED.value,
            reason=msg,
        )
        return ItemStatus.CODE_REQUIRED

    def _confirm_item(
        self,
        run_id: str,
        item: ApplyRunItem,
        page: PageSnapshot,
        *,
        clear_code: bool = False,
    ) -> ItemStatus:
        msg = f"Application confirmed at {page.url}"
        self._repo.update_item(
            item.id,
            status=ItemStatus.CONFIRMED,
            confirmation_url=page.url,
            last_message=redact_pii(msg, self._profile),
            clear_provided_code=clear_code,
        )
        self._repo.mark_opportunity_submitted(item.opportunity_id, today=campaign_today_iso())
        self._emit(
            "item_confirmed",
            run_id,
            item_id=item.id,
            opportunity_id=item.opportunity_id,
            company=item.company_name,
            confirmation_url=page.url,
        )
        return ItemStatus.CONFIRMED


def main(
    argv: Sequence[str] | None = None,
    *,
    stdout: TextIO | None = None,
    stderr: TextIO | None = None,
    driver_factory: Callable[[], BrowserDriver] | None = None,
    vault: BitwardenVault | None = None,
) -> int:
    parser = argparse.ArgumentParser(
        prog="hunt_orchestrator.apply_runner",
        description="HuntOS local-first ATS browser apply orchestrator (fail-closed safety invariants).",
    )
    parser.add_argument("--db", required=True, help="Path to local HuntOS SQLite database.")
    parser.add_argument("--run-id", required=True, help="Target apply_runs.id to execute.")
    parser.add_argument(
        "--mode",
        required=True,
        choices=[m.value for m in ApplyMode],
        help="Execution mode: dry_run, draft_only, or submit_verified.",
    )
    parser.add_argument(
        "--profile",
        default=str(DEFAULT_PROFILE_PATH),
        help="Path to local-only candidate profile JSON (default: ~/.hunt-os/profile.local.json).",
    )
    parser.add_argument(
        "--resume-dir",
        default="",
        help="Optional directory containing tailored 1-page resume PDFs.",
    )
    parser.add_argument(
        "--provide-code",
        nargs=2,
        action="append",
        metavar=("ITEM_ID", "CODE"),
        help="Provide an email security code for a paused code_required item before resuming.",
    )
    parser.add_argument(
        "--allow-account-creation",
        action="store_true",
        default=False,
        help="Allow WorkdayAdapter to generate and save a new Bitwarden login when none exists.",
    )
    parser.add_argument(
        "--auto-submit",
        action="store_true",
        default=False,
        help="Explicitly allow final Submit click on Workday/iCIMS portals in submit_verified mode.",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)

    out_stream = stdout if stdout is not None else sys.stdout
    err_stream = stderr if stderr is not None else sys.stderr

    db_path = Path(args.db).expanduser()
    if not db_path.is_file():
        err_stream.write(
            json.dumps({"code": "db_not_found", "error": f"SQLite database not found: {db_path}"})
            + "\n"
        )
        return 2

    profile_path = Path(args.profile).expanduser() if args.profile else None
    resume_dir = Path(args.resume_dir).expanduser() if args.resume_dir else None
    provided_codes = {item_id: code for item_id, code in (args.provide_code or [])}

    repo = ApplyRunRepository(db_path)
    try:
        profile = load_candidate_profile(profile_path)
        orchestrator = ApplyOrchestrator(
            repo,
            profile,
            mode=ApplyMode(args.mode),
            resume_dir=resume_dir,
            driver_factory=driver_factory,
            stdout=out_stream,
            vault=vault if vault is not None else BitwardenVault(),
            allow_account_creation=bool(args.allow_account_creation),
            auto_submit=bool(args.auto_submit),
        )
        orchestrator.run(args.run_id, provided_codes=provided_codes)
        return 0
    except ApplyRunnerError as exc:
        err_stream.write(json.dumps({"code": "apply_runner_error", "error": str(exc)}) + "\n")
        return 1
    finally:
        repo.close()


if __name__ == "__main__":
    raise SystemExit(main())
