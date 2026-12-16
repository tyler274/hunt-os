"""HuntOS Accessible Tool-Calling Agentic Career Guide Harness.

Designed so someone with ZERO coding or STEM background — as well as senior technical
candidates — can navigate HuntOS, find work, prepare for interviews, and learn with
verified inline educational citations (`[cite:<key>]`).

CLI-callable via `python3 -m hunt_orchestrator.career_guide`:
- Reads a JSON request from stdin containing `message`, optional `context` (live SQLite
  summary, deadlines, applications, prep modules, citations, hybrid search hits), and
  optional `demo_mode`.
- Prints a single JSON object on stdout:
  ```json
  {
    "mode": "gemini_tool_harness" | "local_tool_harness" | "demo_tool_harness",
    "reply": "...",
    "tool_calls": [{"tool": "...", "arguments": {...}, "summary": "..."}],
    "ui_actions": [{"type": "navigate", "tab": "...", "label": "...", "reason": "..."}],
    "citations_used": ["ats-keywords", ...],
    "created_module": null | {...}
  }
  ```
- Pure Python 3.11+ stdlib (`urllib.request`, `json`, `re`, `dataclasses`).
- Supports BOTH live Gemini function-calling when `GEMINI_API_KEY` is configured AND a
  100% deterministic local tool-router offline with zero API keys.
"""

from __future__ import annotations

import json
import os
import re
import sys
import urllib.error
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any, TextIO


DEFAULT_GEMINI_MODEL: str = "gemini-2.5-flash"
GEMINI_API_BASE_URL: str = "https://generativelanguage.googleapis.com/v1beta/models"
DEFAULT_HTTP_TIMEOUT_SECONDS: float = 20.0

_CITE_TOKEN_RE = re.compile(r"\[cite:([a-z0-9_-]+)\]")
_SECRET_HEADER_RE = re.compile(
    r"(?i)(x-goog-api-key|authorization|bw_session)\s*[:=]\s*[^\s,;\"']+"
)

TAB_LABELS: Mapping[str, str] = {
    "overview": "Overview",
    "ledger": "Applications Ledger",
    "discover": "Discover Roles",
    "apply": "Apply Queue",
    "resumes": "Resumes",
    "answers": "Answer Vault",
    "contracts": "Contracts & B2B",
    "threads": "Recruiter Threads",
    "prep": "Interview Prep",
    "practice": "Practice Lab",
    "swarm": "Swarm & Chat",
    "watchlist": "Watchlist",
}

QUICK_START_PROMPTS: tuple[dict[str, str], ...] = (
    {
        "id": "walkthrough",
        "label": "Walk me through HuntOS",
        "prompt": "Walk me through HuntOS in plain English — I am new here and want to know where to start.",
    },
    {
        "id": "next-steps",
        "label": "What should I do next?",
        "prompt": "What should I do next based on my deadlines, queued applications, and study progress?",
    },
    {
        "id": "explain-ats",
        "label": "Explain ATS & resumes in plain English",
        "prompt": "Explain ATS, resumes, and voluntary demographic questions in plain English with citations.",
    },
    {
        "id": "quiz-me",
        "label": "Quiz me with cited explanations",
        "prompt": "Give me a friendly behavioral STAR interview practice question with a cited explanation.",
    },
    {
        "id": "build-guide",
        "label": "Build a study guide for a new career",
        "prompt": "Build a beginner study guide for a Medical Front Desk Coordinator role.",
    },
)

CAREER_GUIDE_TOOLS: tuple[dict[str, Any], ...] = (
    {
        "name": "navigate_app",
        "description": (
            "Recommend and provide a 1-click navigation button to take the user to a specific "
            "HuntOS tab (overview, ledger, discover, apply, resumes, answers, contracts, "
            "threads, prep, practice, swarm, watchlist)."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "tab": {
                    "type": "STRING",
                    "description": "Target HuntOS tab slug.",
                },
                "reason": {
                    "type": "STRING",
                    "description": "Short plain-English explanation of why this tab helps right now.",
                },
            },
            "required": ["tab", "reason"],
        },
    },
    {
        "name": "search_workspace",
        "description": (
            "Search the user's live HuntOS workspace across applications, interview prep "
            "study modules, verified educational citations, and saved answers."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "query": {
                    "type": "STRING",
                    "description": "Keywords or question to look up in HuntOS.",
                },
            },
            "required": ["query"],
        },
    },
    {
        "name": "summarize_next_steps",
        "description": (
            "Read the user's live deadlines, queued applications, and interview prep mastery "
            "progress to explain the best next steps in warm, plain English."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {},
        },
    },
    {
        "name": "explain_concept",
        "description": (
            "Explain any job-search, workplace, career, or technical concept in clear, friendly "
            "plain English with verified [cite:<key>] educational citation tokens."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "term_or_question": {
                    "type": "STRING",
                    "description": "Concept, acronym, or career question to explain.",
                },
            },
            "required": ["term_or_question"],
        },
    },
    {
        "name": "create_study_guide",
        "description": (
            "Generate a tailored, plain-English cited interview study guide with interactive "
            "self-check quiz questions for any profession (nursing, admin, warehouse, teaching, "
            "retail, customer service, finance, trades, software, etc.)."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "role_title": {
                    "type": "STRING",
                    "description": "Target job title or career area.",
                },
                "background_level": {
                    "type": "STRING",
                    "description": "beginner, intermediate, or advanced.",
                },
            },
            "required": ["role_title"],
        },
    },
    {
        "name": "prepare_application_checklist",
        "description": (
            "Create a calming, step-by-step plain-English checklist of documents, reusable "
            "Answer Vault items, and interview prep steps needed to apply to a company or role."
        ),
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "company_or_role": {
                    "type": "STRING",
                    "description": "Company name, role title, or general job type.",
                },
            },
            "required": ["company_or_role"],
        },
    },
)

CAREER_GUIDE_SYSTEM_PROMPT: str = """\
You are the HuntOS Career Guide — a warm, patient, encouraging coach who helps people from \
ALL backgrounds (including people with zero STEM or tech experience) navigate HuntOS, apply \
for jobs, and learn new skills with verified citations.

Rules:
1. Write in clear, friendly plain English. Explain any acronym the first time you use it.
2. Whenever you explain a concept or give advice backed by a known source, include inline \
   citation tokens like `[cite:ats-keywords]`, `[cite:star-method]`, `[cite:bls-ooh]`, \
   `[cite:onet-skills]`, `[cite:eeoc-rights]`, `[cite:bls-wage]`, `[cite:hhs-hipaa]`, \
   `[cite:osha-safety]`, `[cite:mdn-http]`, `[cite:cuda-memory]`, `[cite:rust-ownership]`, \
   `[cite:rust-concurrency]`, or `[cite:nist-sec]`.
3. Use your tools actively (`navigate_app`, `search_workspace`, `summarize_next_steps`, \
   `explain_concept`, `create_study_guide`, `prepare_application_checklist`) so the user gets \
   real data, clickable navigation buttons, and persisted study guides.
4. Never fabricate employers, deadlines, or personal contact details. Never suggest bypassing \
   CAPTCHAs or auto-sending messages without human approval.
"""


def redact_secrets(text: str) -> str:
    return _SECRET_HEADER_RE.sub(r"\1=[REDACTED]", str(text or ""))


def extract_citation_keys(text: str) -> list[str]:
    seen: list[str] = []
    for match in _CITE_TOKEN_RE.finditer(text or ""):
        key = match.group(1).strip().lower()
        if key and key not in seen:
            seen.append(key)
    return seen


def _infer_track_and_citations(role_title: str) -> tuple[str, tuple[str, ...]]:
    lower = (role_title or "").lower()
    if any(
        kw in lower
        for kw in (
            "nurse",
            "medical",
            "clinic",
            "health",
            "patient",
            "dental",
            "pharmacy",
            "care",
            "hospital",
            "front desk",
        )
    ):
        return "healthcare_ops", ("hhs-hipaa", "star-method", "onet-skills", "ats-keywords")
    if any(
        kw in lower
        for kw in (
            "warehouse",
            "logistics",
            "forklift",
            "driver",
            "delivery",
            "electrician",
            "technician",
            "mechanic",
            "maintenance",
            "operations",
            "manufacturing",
        )
    ):
        return "trades_operations", ("osha-safety", "star-method", "onet-skills", "bls-wage")
    if any(
        kw in lower
        for kw in (
            "finance",
            "account",
            "bookkeep",
            "admin",
            "office",
            "coordinator",
            "assistant",
            "analyst",
            "bank",
            "payroll",
            "hr",
            "recruiter",
        )
    ):
        return "finance_business", ("bls-ooh", "onet-skills", "star-method", "ats-keywords")
    if any(
        kw in lower
        for kw in (
            "software",
            "engineer",
            "developer",
            "rust",
            "cuda",
            "gpu",
            "systems",
            "backend",
            "frontend",
            "cloud",
            "security",
            "devops",
        )
    ):
        return (
            "systems_engineering",
            ("rust-ownership", "mdn-http", "cuda-memory", "nist-sec", "star-method"),
        )
    return "general_career", ("bls-ooh", "onet-skills", "ats-keywords", "star-method")


def _normalize_difficulty(raw: str | None) -> str:
    val = (raw or "beginner").strip().lower()
    if val in ("beginner", "entry", "starter", "newcomer", "non-stem", "non_stem"):
        return "beginner"
    if val in ("intermediate", "mid"):
        return "intermediate"
    if val in ("advanced", "senior", "expert"):
        return "advanced"
    return "beginner"


@dataclass(frozen=True)
class ToolExecutionRecord:
    tool: str
    arguments: dict[str, Any]
    summary: str
    result: dict[str, Any]

    def to_public_dict(self) -> dict[str, Any]:
        return {
            "tool": self.tool,
            "arguments": self.arguments,
            "summary": self.summary,
        }


HttpTransport = Callable[[str, Mapping[str, str], bytes, float], tuple[int, bytes]]


def _default_http_transport(
    url: str,
    headers: Mapping[str, str],
    body: bytes,
    timeout: float,
) -> tuple[int, bytes]:
    req = urllib.request.Request(url=url, data=body, headers=dict(headers), method="POST")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return int(resp.status), resp.read()
    except urllib.error.HTTPError as exc:
        return int(exc.code), exc.read()


class CareerGuideHarness:
    """Typed tool-calling harness with deterministic offline routing and optional Gemini live loop."""

    def __init__(
        self,
        context: Mapping[str, Any] | None = None,
        *,
        demo_mode: bool = False,
        env: Mapping[str, str] | None = None,
        http_transport: HttpTransport | None = None,
    ) -> None:
        self._context = dict(context or {})
        self._demo_mode = demo_mode
        self._env = dict(env) if env is not None else dict(os.environ)
        self._http_transport = http_transport or _default_http_transport
        self._ui_actions: list[dict[str, Any]] = []
        self._created_module: dict[str, Any] | None = None

    def execute_tool(self, tool_name: str, arguments: Mapping[str, Any] | None = None) -> ToolExecutionRecord:
        args = dict(arguments or {})
        if tool_name == "navigate_app":
            return self._tool_navigate_app(args)
        if tool_name == "search_workspace":
            return self._tool_search_workspace(args)
        if tool_name == "summarize_next_steps":
            return self._tool_summarize_next_steps(args)
        if tool_name == "explain_concept":
            return self._tool_explain_concept(args)
        if tool_name == "create_study_guide":
            return self._tool_create_study_guide(args)
        if tool_name == "prepare_application_checklist":
            return self._tool_prepare_application_checklist(args)
        return ToolExecutionRecord(
            tool=tool_name,
            arguments=args,
            summary=f"Unknown tool '{tool_name}' ignored safely.",
            result={"error": f"unknown tool: {tool_name}"},
        )

    def _tool_navigate_app(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        raw_tab = str(args.get("tab", "overview") or "overview").strip().lower()
        tab = raw_tab if raw_tab in TAB_LABELS else "overview"
        label = TAB_LABELS[tab]
        reason = str(args.get("reason", f"Open {label} to take the next step.") or "").strip()
        action = {
            "type": "navigate",
            "tab": tab,
            "label": f"Go to {label} →",
            "reason": reason,
        }
        if not any(a.get("tab") == tab for a in self._ui_actions):
            self._ui_actions.append(action)
        return ToolExecutionRecord(
            tool="navigate_app",
            arguments={"tab": tab, "reason": reason},
            summary=f"Suggested opening {label}",
            result=action,
        )

    def _tool_search_workspace(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        query = str(args.get("query", "") or "").strip()
        q_lower = query.lower()
        hits: list[dict[str, str]] = []

        for pre_hit in self._context.get("search_hits", []) or []:
            if isinstance(pre_hit, Mapping):
                hits.append(
                    {
                        "kind": str(pre_hit.get("kind", "item")),
                        "title": str(pre_hit.get("title", "")),
                        "subtitle": str(pre_hit.get("subtitle", "")),
                    }
                )

        if not hits and q_lower:
            for mod in self._context.get("modules", []) or []:
                if not isinstance(mod, Mapping):
                    continue
                blob = f"{mod.get('title', '')} {mod.get('plain_english_summary', '')} {mod.get('track', '')}".lower()
                if any(tok in blob for tok in q_lower.split() if len(tok) >= 2):
                    hits.append(
                        {
                            "kind": "prep_module",
                            "title": str(mod.get("title", "")),
                            "subtitle": f"Mastery {mod.get('mastery_pct', 0)}%",
                        }
                    )
            for app in self._context.get("applications", []) or []:
                if not isinstance(app, Mapping):
                    continue
                blob = f"{app.get('company', '')} {app.get('role', '')} {app.get('status', '')}".lower()
                if any(tok in blob for tok in q_lower.split() if len(tok) >= 2):
                    hits.append(
                        {
                            "kind": "opportunity",
                            "title": f"{app.get('company', '')} — {app.get('role', '')}",
                            "subtitle": str(app.get("status", "")),
                        }
                    )

        top = hits[:5]
        return ToolExecutionRecord(
            tool="search_workspace",
            arguments={"query": query},
            summary=f"Found {len(top)} match(es) for '{query}'",
            result={"query": query, "hits": top},
        )

    def _tool_summarize_next_steps(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        del args
        summary = dict(self._context.get("summary") or {})
        deadlines = list(self._context.get("deadlines") or [])
        queued = int(summary.get("queued", 0) or 0)
        interviews = int(summary.get("interviews", 0) or 0)
        submitted = int(summary.get("submitted_total", 0) or 0)
        avg_mastery = int(summary.get("average_mastery_pct", 0) or 0)
        total_modules = int(summary.get("total_modules", 0) or 0)

        steps: list[str] = []
        if deadlines:
            steps.append(
                f"Review your {len(deadlines)} upcoming deadline(s) on Overview first so nothing sneaks up on you."
            )
        if interviews > 0:
            steps.append(
                f"You have {interviews} active interview(s) — open Interview Prep to rehearse STAR stories [cite:star-method] and cited talking points."
            )
        if queued > 0:
            steps.append(
                f"You have {queued} queued role(s) ready — check your Answer Vault and Apply Queue when ready to submit."
            )
        if total_modules > 0 and avg_mastery < 100:
            steps.append(
                f"Your Interview Prep Studio mastery is at {avg_mastery}% across {total_modules} study guide(s) — completing one 3-question self-check takes ~3 minutes."
            )
        if not steps:
            steps.append(
                "Start in Interview Prep with 'Job Search & ATS Basics in Plain English' [cite:ats-keywords], then explore roles in Discover."
            )

        result = {
            "submitted_total": submitted,
            "queued": queued,
            "interviews": interviews,
            "upcoming_deadlines": len(deadlines),
            "average_mastery_pct": avg_mastery,
            "recommended_steps": steps,
        }
        return ToolExecutionRecord(
            tool="summarize_next_steps",
            arguments={},
            summary=f"{len(deadlines)} deadlines · {queued} queued · {avg_mastery}% prep mastery",
            result=result,
        )

    def _tool_explain_concept(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        term = str(args.get("term_or_question", "") or "").strip()
        lower = term.lower()

        if any(k in lower for k in ("ats", "resume", "keyword", "applicant tracking", "eeoc", "demographic")):
            explanation = (
                "An **Applicant Tracking System (ATS)** is simply the digital filing cabinet companies use "
                "to organize incoming resumes [cite:ats-keywords]. Using a clean single-column layout and "
                "truthfully mirroring key words from the job posting helps recruiters find you quickly. "
                "Voluntary demographic (EEO) questions at the bottom of applications are strictly optional "
                "and protected by federal rules [cite:eeoc-rights]."
            )
            cites = ["ats-keywords", "eeoc-rights"]
        elif any(k in lower for k in ("star", "behavioral", "interview story", "quiz", "tell me about a time")):
            explanation = (
                "The **STAR Method** breaks any behavioral interview answer into four easy parts "
                "[cite:star-method]: **Situation** (the quick context), **Task** (what needed to be done), "
                "**Action** (the specific steps YOU took — make this half your story), and **Result** "
                "(what improved). Even everyday retail, caregiving, school, or volunteer examples count "
                "strongly as transferable skills [cite:onet-skills]."
            )
            cites = ["star-method", "onet-skills"]
        elif any(k in lower for k in ("hipaa", "patient", "clinic", "medical", "healthcare", "nursing")):
            explanation = (
                "**HIPAA** is the U.S. privacy rule protecting patient health information [cite:hhs-hipaa]. "
                "Its core daily habit is **minimum necessary**: share only the exact details an authorized "
                "teammate needs, keep conversations discreet, and lock screens when stepping away. Pair "
                "that with calm workplace safety awareness [cite:osha-safety] in healthcare interviews."
            )
            cites = ["hhs-hipaa", "osha-safety"]
        elif any(k in lower for k in ("osha", "warehouse", "safety", "hazard", "trades", "operations")):
            explanation = (
                "**OSHA** workplace safety fundamentals focus on following checklists, wearing required "
                "protective gear, and speaking up immediately when you spot a hazard [cite:osha-safety]. "
                "Interviewers love candidates who treat safety and clear handoffs as non-negotiable."
            )
            cites = ["osha-safety", "star-method"]
        elif any(k in lower for k in ("salary", "pay", "wage", "compensation", "negotiate")):
            explanation = (
                "Before answering 'What pay range are you looking for?', look up public local wage "
                "percentiles from the Bureau of Labor Statistics [cite:bls-wage] and career outlook "
                "profiles [cite:bls-ooh]. Sharing a grounded range shows preparation and fairness."
            )
            cites = ["bls-wage", "bls-ooh"]
        elif any(k in lower for k in ("gpu", "cuda", "warp", "shared memory", "coalesc", "parallel")):
            explanation = (
                "GPUs achieve huge throughput by running thousands of lightweight threads in parallel "
                "[cite:cuda-memory]. The biggest real-world bottleneck is usually memory bandwidth, so "
                "tiling reused data into fast on-chip shared memory and keeping warp accesses coalesced "
                "often delivers the largest speedup."
            )
            cites = ["cuda-memory"]
        elif any(k in lower for k in ("rust", "ownership", "borrow", "memory safety", "concurrency", "send", "sync")):
            explanation = (
                "Rust prevents memory bugs like use-after-free at compile time through **ownership and "
                "borrowing** [cite:rust-ownership] (one owner, plus either many shared readers or one "
                "mutable writer) and catches thread data races early with `Send` and `Sync` "
                "[cite:rust-concurrency]."
            )
            cites = ["rust-ownership", "rust-concurrency"]
        elif any(k in lower for k in ("http", "api", "rest", "status code", "web")):
            explanation = (
                "**HTTP** is the request-and-response language connecting browsers and servers "
                "[cite:mdn-http]. Status codes tell you the outcome right away: `2xx` means success, "
                "`4xx` means the request needs a fix, and `5xx` means the server hit an internal error."
            )
            cites = ["mdn-http"]
        else:
            explanation = (
                f"Here is a plain-English way to approach **{term or 'your career question'}**: "
                "start by breaking the role's daily duties into concrete, transferable skills "
                "[cite:onet-skills], verify typical training and local pay ranges in the BLS "
                "Occupational Outlook Handbook [cite:bls-ooh], and practice two short STAR stories "
                "showing how you solve problems reliably [cite:star-method]."
            )
            cites = ["onet-skills", "bls-ooh", "star-method"]

        return ToolExecutionRecord(
            tool="explain_concept",
            arguments={"term_or_question": term},
            summary=f"Explained '{term or 'career basics'}' with {len(cites)} citation(s)",
            result={"explanation": explanation, "citation_keys": cites},
        )

    def _tool_create_study_guide(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        role_title = str(args.get("role_title", "") or "General Career").strip()
        if not role_title:
            role_title = "General Career"
        difficulty = _normalize_difficulty(str(args.get("background_level", "beginner") or "beginner"))
        track, cites = _infer_track_and_citations(role_title)
        primary_cite = cites[0]
        secondary_cite = cites[1] if len(cites) > 1 else "star-method"

        module_draft: dict[str, Any] = {
            "title": f"{role_title} — Interview Study Guide",
            "track": track,
            "difficulty": difficulty,
            "plain_english_summary": (
                f"Step-by-step plain-English preparation guide for {role_title} interviews, "
                "including core expectations, transferable skills, and self-check practice cards."
            ),
            "body_markdown": (
                f"Preparing for a **{role_title}** role does not require memorizing jargon. Focus on "
                f"three practical habits:\n\n"
                f"- **Know the daily workflow:** Review typical duties and realistic local pay ranges "
                f"so you can speak confidently about why this role fits you [cite:{primary_cite}] [cite:bls-ooh].\n"
                f"- **Highlight transferable strengths:** Connect past work, volunteering, school, or "
                f"community reliability directly to the posting's everyday wording [cite:onet-skills] [cite:ats-keywords].\n"
                f"- **Practice calm STAR stories:** Rehearse 2–3 concise stories covering teamwork, "
                f"problem-solving, and accuracy under pressure [cite:{secondary_cite}]."
            ),
            "quiz": [
                {
                    "id": "q-1",
                    "question": f"How can you show you are ready for a {role_title} role even if your past job had a different title?",
                    "hint": "Match your everyday habits to the core duties listed in the job posting.",
                    "answer": (
                        f"Translate your real experience into transferable skills—reliability, clear "
                        f"communication, and following structured workflows—using the posting's own "
                        f"plain phrasing [cite:onet-skills] [cite:ats-keywords]."
                    ),
                    "citation_keys": ["onet-skills", "ats-keywords"],
                },
                {
                    "id": "q-2",
                    "question": f"What structure keeps your answer clear when asked about a challenging day relevant to {role_title}?",
                    "hint": "Four letters: Situation, Task, Action, Result.",
                    "answer": (
                        "Use the STAR method—briefly set the Situation and Task, spend half your time "
                        "on the Action you took, and end with the concrete Result [cite:star-method]."
                    ),
                    "citation_keys": ["star-method"],
                },
                {
                    "id": "q-3",
                    "question": f"What key standard or habit builds immediate trust in a {role_title} interview?",
                    "hint": "Think about privacy, safety, accuracy, and reliable escalation.",
                    "answer": (
                        f"Demonstrate consistent checklists, clear communication, and respect for core "
                        f"domain standards [cite:{primary_cite}] [cite:bls-ooh]."
                    ),
                    "citation_keys": [primary_cite, "bls-ooh"],
                },
            ],
        }
        self._created_module = module_draft
        self._tool_navigate_app(
            {
                "tab": "prep",
                "reason": f"Open your new '{module_draft['title']}' study guide and try the 3-card self-check.",
            }
        )
        return ToolExecutionRecord(
            tool="create_study_guide",
            arguments={"role_title": role_title, "background_level": difficulty},
            summary=f"Created '{module_draft['title']}' ({track}, {difficulty})",
            result=module_draft,
        )

    def _tool_prepare_application_checklist(self, args: Mapping[str, Any]) -> ToolExecutionRecord:
        target = str(args.get("company_or_role", "") or "your next application").strip()
        checklist = [
            f"1. **Match your resume wording** to the core daily duties for {target} (clean, single-column PDF) [cite:ats-keywords].",
            "2. **Check your Answer Vault** so common work-authorization, availability, and motivation answers are saved once and reused cleanly.",
            "3. **Know your pay range** using public local BLS wage data before filling out salary expectation fields [cite:bls-wage].",
            "4. **Remember voluntary fields are optional** — EEO/demographic questions never hurt your application if skipped [cite:eeoc-rights].",
            "5. **Review before final Submit** — HuntOS pauses automatically on unknown questions or human verification checks so you stay 100% in control.",
        ]
        self._tool_navigate_app(
            {
                "tab": "apply",
                "reason": f"Review your Apply Queue & Answer Vault checklist for {target}.",
            }
        )
        return ToolExecutionRecord(
            tool="prepare_application_checklist",
            arguments={"company_or_role": target},
            summary=f"Built 5-step plain-English checklist for {target}",
            result={"target": target, "checklist": checklist},
        )

    def _extract_role_for_study_guide(self, message: str) -> str:
        patterns = (
            r"(?:study guide|prep guide|prep module|learn about|prepare for)\s+(?:for\s+)?(?:a\s+|an\s+|the\s+)?([A-Za-z0-9 /&+-]{3,60}?)(?:\s+role|\s+job|\s+interview|\s+career|[.?!]|$)",
            r"(?:new career(?:\s+in|\s+as)?)\s+(?:a\s+|an\s+)?([A-Za-z0-9 /&+-]{3,60}?)(?:[.?!]|$)",
        )
        for pat in patterns:
            m = re.search(pat, message, re.IGNORECASE)
            if m:
                candidate = m.group(1).strip(" -:,.")
                if candidate and candidate.lower() not in ("a new career", "new career", "me"):
                    return candidate
        return "Career Transition & Frontline Operations"

    def _run_local_tool_router(self, message: str) -> dict[str, Any]:
        lower = message.lower()
        records: list[ToolExecutionRecord] = []
        reply_parts: list[str] = []

        if any(k in lower for k in ("walk me through", "new here", "how do i use", "tour", "where to start", "overwhelmed")):
            next_rec = self.execute_tool("summarize_next_steps", {})
            records.append(next_rec)
            self.execute_tool("navigate_app", {"tab": "prep", "reason": "Start with plain-English Interview Prep guides and cited tooltips."})
            self.execute_tool("navigate_app", {"tab": "discover", "reason": "Browse verified job openings when ready."})
            self.execute_tool("navigate_app", {"tab": "answers", "reason": "Save reusable application answers once so you never retype them."})
            reply_parts.append(
                "Welcome to **HuntOS**! You do **not** need any coding or tech background to use this app. "
                "Here is the simple 4-step path:\n\n"
                "1. **Interview Prep** — Read short plain-English guides with clickable citation bubbles (like this one [cite:ats-keywords]) and quick 3-card self-checks.\n"
                "2. **Discover & Ledger** — Find openings and keep every application organized in one calm list [cite:bls-ooh].\n"
                "3. **Answer Vault & Apply Queue** — Save common application answers once so you never retype them, with full human control before submitting [cite:eeoc-rights].\n"
                "4. **Overview** — Check upcoming deadlines at a glance.\n\n"
                "**Your current snapshot:**\n- "
                + "\n- ".join(next_rec.result["recommended_steps"])
            )
        elif any(k in lower for k in ("build a study guide", "create a study guide", "study guide for", "prep guide for", "new study guide", "build a beginner study guide")):
            role_title = self._extract_role_for_study_guide(message)
            level = "advanced" if "advanced" in lower or "senior" in lower else ("intermediate" if "intermediate" in lower else "beginner")
            guide_rec = self.execute_tool(
                "create_study_guide",
                {"role_title": role_title, "background_level": level},
            )
            records.append(guide_rec)
            reply_parts.append(
                f"I created a tailored **{level}** study guide: **{guide_rec.result['title']}**!\n\n"
                f"{guide_rec.result['plain_english_summary']}\n\n"
                "It includes verified educational citations ([cite:onet-skills] [cite:star-method]) and **3 interactive self-check quiz cards** "
                "saved straight into your **Interview Prep Studio**. Click **Go to Interview Prep →** below to open it right now."
            )
        elif any(k in lower for k in ("checklist", "ready to apply", "prepare to apply", "what do i need to apply")):
            target = re.sub(r"(?i)^.*?(?:checklist|apply)\s*(?:for|to)?\s*", "", message).strip(" ?.!") or "your next application"
            chk_rec = self.execute_tool("prepare_application_checklist", {"company_or_role": target})
            records.append(chk_rec)
            reply_parts.append(
                f"Here is your step-by-step plain-English application checklist for **{target}**:\n\n"
                + "\n".join(chk_rec.result["checklist"])
            )
        elif any(k in lower for k in ("what should i do next", "next step", "deadlines", "my progress", "status")):
            next_rec = self.execute_tool("summarize_next_steps", {})
            records.append(next_rec)
            self.execute_tool("navigate_app", {"tab": "overview", "reason": "See your active deadlines and pipeline summary."})
            self.execute_tool("navigate_app", {"tab": "prep", "reason": "Boost your Interview Prep mastery with cited self-check drills."})
            reply_parts.append(
                "Here are your highest-value next steps right now:\n\n- "
                + "\n- ".join(next_rec.result["recommended_steps"])
            )
        elif any(k in lower for k in ("quiz me", "practice question", "mock question", "star interview")):
            exp_rec = self.execute_tool("explain_concept", {"term_or_question": "STAR behavioral interview"})
            records.append(exp_rec)
            self.execute_tool("navigate_app", {"tab": "prep", "reason": "Try interactive quiz cards with instant hints and mastery tracking."})
            reply_parts.append(
                "Let's try a quick, low-pressure behavioral practice question!\n\n"
                "**Question:** *Tell me about a time you helped a frustrated customer, teammate, or family member solve a tricky problem.*\n\n"
                "**How to answer it:**\n"
                + exp_rec.result["explanation"]
                + "\n\nWhen you want interactive hint/answer cards that track your mastery, click **Go to Interview Prep →** below."
            )
        elif any(k in lower for k in ("search", "find my", "look up", "where is")):
            query = re.sub(r"(?i)\b(search|find|look up|where is|my|in huntos|for)\b", " ", message).strip(" ?.!") or message.strip()
            srch_rec = self.execute_tool("search_workspace", {"query": query})
            records.append(srch_rec)
            hits = srch_rec.result.get("hits", [])
            if hits:
                lines = [f"- **{h['title']}** ({h['kind']} — {h['subtitle']})" for h in hits]
                reply_parts.append(f"Here is what I found in your HuntOS workspace for **{query}**:\n\n" + "\n".join(lines))
            else:
                exp_rec = self.execute_tool("explain_concept", {"term_or_question": query})
                records.append(exp_rec)
                reply_parts.append(
                    f"I didn't find a saved record matching **{query}** yet, so here is a plain-English explanation:\n\n"
                    + exp_rec.result["explanation"]
                )
        else:
            exp_rec = self.execute_tool("explain_concept", {"term_or_question": message})
            records.append(exp_rec)
            self.execute_tool("navigate_app", {"tab": "prep", "reason": "Explore cited plain-English study guides and glossary."})
            reply_parts.append(exp_rec.result["explanation"])

        reply = "\n\n".join(reply_parts).strip()
        mode = "demo_tool_harness" if self._demo_mode else "local_tool_harness"
        return {
            "mode": mode,
            "reply": reply,
            "tool_calls": [r.to_public_dict() for r in records],
            "ui_actions": list(self._ui_actions),
            "citations_used": extract_citation_keys(reply),
            "created_module": self._created_module,
        }

    def _run_gemini_tool_loop(self, message: str, api_key: str) -> dict[str, Any]:
        model = (self._env.get("HUNT_GEMINI_MODEL") or DEFAULT_GEMINI_MODEL).strip() or DEFAULT_GEMINI_MODEL
        url = f"{GEMINI_API_BASE_URL}/{model}:generateContent"
        headers = {
            "Content-Type": "application/json",
            "x-goog-api-key": api_key,
        }
        contents: list[dict[str, Any]] = [
            {
                "role": "user",
                "parts": [
                    {
                        "text": (
                            f"Workspace summary JSON: {json.dumps(self._context.get('summary') or {})}\n"
                            f"User question: {message}"
                        )
                    }
                ],
            }
        ]
        executed_records: list[ToolExecutionRecord] = []

        for _step in range(3):
            payload = {
                "systemInstruction": {"parts": [{"text": CAREER_GUIDE_SYSTEM_PROMPT}]},
                "contents": contents,
                "tools": [{"functionDeclarations": list(CAREER_GUIDE_TOOLS)}],
                "generationConfig": {"temperature": 0.3},
            }
            status, raw_body = self._http_transport(
                url,
                headers,
                json.dumps(payload).encode("utf-8"),
                DEFAULT_HTTP_TIMEOUT_SECONDS,
            )
            if status < 200 or status >= 300:
                raise RuntimeError(f"Gemini HTTP {status}")

            parsed = json.loads(raw_body.decode("utf-8"))
            candidates = parsed.get("candidates") or []
            if not candidates:
                raise RuntimeError("Gemini returned no candidates")
            content = candidates[0].get("content") or {}
            parts = content.get("parts") or []
            fn_calls = [p["functionCall"] for p in parts if isinstance(p, Mapping) and "functionCall" in p]
            if not fn_calls:
                text_reply = "\n".join(
                    str(p.get("text", "")).strip()
                    for p in parts
                    if isinstance(p, Mapping) and p.get("text")
                ).strip()
                if not text_reply:
                    raise RuntimeError("Gemini returned empty reply")
                return {
                    "mode": "gemini_tool_harness",
                    "reply": redact_secrets(text_reply),
                    "tool_calls": [r.to_public_dict() for r in executed_records],
                    "ui_actions": list(self._ui_actions),
                    "citations_used": extract_citation_keys(text_reply),
                    "created_module": self._created_module,
                }

            contents.append({"role": "model", "parts": parts})
            fn_response_parts: list[dict[str, Any]] = []
            for call in fn_calls:
                name = str(call.get("name", "") or "").strip()
                raw_args = call.get("args") if isinstance(call.get("args"), Mapping) else {}
                rec = self.execute_tool(name, raw_args)
                executed_records.append(rec)
                fn_response_parts.append(
                    {
                        "functionResponse": {
                            "name": name,
                            "response": rec.result,
                        }
                    }
                )
            contents.append({"role": "user", "parts": fn_response_parts})

        # Fallback if model kept requesting tools past max loop steps
        return self._run_local_tool_router(message)

    def handle_message(self, message: str) -> dict[str, Any]:
        cleaned = (message or "").strip()
        if not cleaned:
            cleaned = "Walk me through HuntOS"

        api_key = (self._env.get("GEMINI_API_KEY") or "").strip()
        if api_key and not self._demo_mode:
            try:
                return self._run_gemini_tool_loop(cleaned, api_key)
            except Exception:
                # Fail gracefully to deterministic offline tool harness without leaking keys.
                return self._run_local_tool_router(cleaned)

        return self._run_local_tool_router(cleaned)


def main(
    *,
    stdin: TextIO | None = None,
    stdout: TextIO | None = None,
    stderr: TextIO | None = None,
) -> int:
    in_stream = stdin if stdin is not None else sys.stdin
    out_stream = stdout if stdout is not None else sys.stdout
    err_stream = stderr if stderr is not None else sys.stderr

    raw = in_stream.read().strip()
    if not raw:
        err_stream.write(json.dumps({"error": "empty career_guide request"}) + "\n")
        return 2

    try:
        req = json.loads(raw)
        if not isinstance(req, Mapping):
            raise ValueError("request must be a JSON object")
    except Exception as exc:
        err_stream.write(json.dumps({"error": f"invalid JSON: {exc}"}) + "\n")
        return 2

    message = str(req.get("message", "") or "").strip()
    context = req.get("context") if isinstance(req.get("context"), Mapping) else {}
    demo_mode = bool(req.get("demo_mode", False))

    harness = CareerGuideHarness(context=context, demo_mode=demo_mode)
    result = harness.handle_message(message)
    out_stream.write(json.dumps(result, separators=(",", ":")) + "\n")
    out_stream.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
