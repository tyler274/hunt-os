"""Offline-safe multimodal practice problem screenshot analyzer and concise reasoning solver.

Strictly scoped to local interview preparation and study workflows (zero browser injection).
Supports:
- Deterministic zero-PII demo walkthrough (`demo_mode=true` or `--demo`) with zero network calls.
- Live multimodal screenshot/text analysis via Gemini `generateContent` using pure Python stdlib
  `urllib.request` + `json` when `GEMINI_API_KEY` is configured in the local environment.
- Clean `unconfigured` degradation when `GEMINI_API_KEY` is unset.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import json
import os
import re
import sys
import urllib.error
import urllib.request
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any, TextIO

ALLOWED_IMAGE_MIME_TYPES: frozenset[str] = frozenset(
    {"image/png", "image/jpeg", "image/webp"}
)
ALLOWED_LANGUAGES: frozenset[str] = frozenset({"python", "rust", "cpp"})
ALLOWED_DIFFICULTIES: frozenset[str] = frozenset({"easy", "medium", "hard"})
ALLOWED_CATEGORIES: frozenset[str] = frozenset(
    {"arrays", "graphs", "dp", "systems", "gpu_systems", "custom"}
)
ALLOWED_MODES: frozenset[str] = frozenset(
    {"gemini_multimodal", "demo_fallback", "unconfigured"}
)

MAX_IMAGE_BYTES: int = 8 * 1024 * 1024  # 8 MiB decoded
# Base64 expands 3 bytes -> 4 chars (+ padding/whitespace margin).
_MAX_BASE64_CHARS: int = ((MAX_IMAGE_BYTES + 2) // 3) * 4 + 4096

DEFAULT_GEMINI_MODEL: str = "gemini-2.5-flash"
DEFAULT_HTTP_TIMEOUT_SECONDS: float = 25.0
GEMINI_API_BASE_URL: str = "https://generativelanguage.googleapis.com/v1beta/models"

UNCONFIGURED_NOTE: str = (
    "Set GEMINI_API_KEY in your local environment to enable live multimodal "
    "screenshot analysis (or launch hunt demo to preview the walkthrough)."
)

_DATA_URI_RE = re.compile(
    r"^data:(?P<mime>[A-Za-z0-9.+-]+/[A-Za-z0-9.+-]+);base64,(?P<data>.+)$",
    re.DOTALL | re.IGNORECASE,
)
_MODEL_NAME_RE = re.compile(r"^[A-Za-z0-9._-]{1,128}$")
_CODE_FENCE_RE = re.compile(r"^```(?:json)?\s*(.*?)\s*```$", re.DOTALL | re.IGNORECASE)

SYSTEM_PROMPT: str = """\
You are an expert algorithms, systems, and GPU/performance interview coach assisting a \
software engineer during offline self-study.

Given a coding problem screenshot and/or problem text, produce ONE strict JSON object with:
1. Faithful problem extraction: concise `title`, `difficulty` ("easy"|"medium"|"hard"), \
`category` ("arrays"|"graphs"|"dp"|"systems"|"gpu_systems"|"custom"), and `problem_summary` \
capturing the core specification and input/output constraints.
2. Concise, high-signal `reasoning_steps`: 3 to 5 short bullet strings explaining \
(a) why the naive/brute-force approach is too slow, \
(b) the key algorithmic observation or invariant, \
(c) the data structure / recurrence choice, and \
(d) how termination and edge cases are handled.
3. Exact `time_complexity` and `space_complexity` in Big-O notation.
4. `edge_cases`: 3 to 5 crisp corner cases to test.
5. `solution_code`: a clean, self-contained, runnable stdin/stdout solution in the exact \
requested target language (`python`, `rust`, or `cpp`) with zero external third-party dependencies.
6. `suggested_test_cases`: 2 to 3 concrete `{label, input, expected_output}` test cases matching \
the solution's stdin/stdout format so the learner can immediately run them locally.

Return strictly valid JSON matching the requested schema and nothing else.
"""

GEMINI_RESPONSE_SCHEMA: dict[str, Any] = {
    "type": "OBJECT",
    "properties": {
        "title": {"type": "STRING"},
        "difficulty": {"type": "STRING", "enum": ["easy", "medium", "hard"]},
        "category": {
            "type": "STRING",
            "enum": ["arrays", "graphs", "dp", "systems", "gpu_systems", "custom"],
        },
        "problem_summary": {"type": "STRING"},
        "reasoning_steps": {
            "type": "ARRAY",
            "items": {"type": "STRING"},
        },
        "time_complexity": {"type": "STRING"},
        "space_complexity": {"type": "STRING"},
        "edge_cases": {
            "type": "ARRAY",
            "items": {"type": "STRING"},
        },
        "solution_code": {"type": "STRING"},
        "suggested_test_cases": {
            "type": "ARRAY",
            "items": {
                "type": "OBJECT",
                "properties": {
                    "label": {"type": "STRING"},
                    "input": {"type": "STRING"},
                    "expected_output": {"type": "STRING"},
                },
                "required": ["label", "input", "expected_output"],
            },
        },
    },
    "required": [
        "title",
        "difficulty",
        "category",
        "problem_summary",
        "reasoning_steps",
        "time_complexity",
        "space_complexity",
        "edge_cases",
        "solution_code",
        "suggested_test_cases",
    ],
}


class PracticeSolverError(RuntimeError):
    """Base error raised by the HuntOS practice screenshot solver."""


class PracticeSolverValidationError(PracticeSolverError):
    """Raised when an input request fails fail-closed schema, MIME, or size validation."""


class PracticeSolverUpstreamError(PracticeSolverError):
    """Raised when Gemini multimodal HTTP execution or response parsing fails."""


@dataclass(frozen=True)
class SuggestedTestCase:
    """Runnable stdin/stdout test case extracted for the Practice Lab."""

    label: str
    input: str
    expected_output: str

    def to_dict(self) -> dict[str, str]:
        return {
            "label": self.label,
            "input": self.input,
            "expected_output": self.expected_output,
        }


@dataclass(frozen=True)
class PracticeSolveRequest:
    """Validated request for the multimodal coding practice solver."""

    image_base64: str | None
    mime_type: str | None
    problem_text: str | None
    language: str
    demo_mode: bool = False


@dataclass(frozen=True)
class PracticeSolveResponse:
    """Structured reasoning walkthrough and runnable code returned by the solver."""

    mode: str
    title: str
    difficulty: str
    category: str
    problem_summary: str
    reasoning_steps: tuple[str, ...]
    time_complexity: str
    space_complexity: str
    edge_cases: tuple[str, ...]
    solution_code: str
    suggested_test_cases: tuple[SuggestedTestCase, ...]
    note: str | None = None

    def to_dict(self) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "mode": self.mode,
            "title": self.title,
            "difficulty": self.difficulty,
            "category": self.category,
            "problem_summary": self.problem_summary,
            "reasoning_steps": list(self.reasoning_steps),
            "time_complexity": self.time_complexity,
            "space_complexity": self.space_complexity,
            "edge_cases": list(self.edge_cases),
            "solution_code": self.solution_code,
            "suggested_test_cases": [tc.to_dict() for tc in self.suggested_test_cases],
            "note": self.note,
        }
        return payload


_DEMO_PYTHON_SOLUTION = """\
import sys
from collections import deque


def sliding_window_maximum(nums: list[int], k: int) -> list[int]:
    if not nums or k <= 0 or k > len(nums):
        return []
    dq: deque[int] = deque()
    result: list[int] = []
    for idx, val in enumerate(nums):
        while dq and dq[0] <= idx - k:
            dq.popleft()
        while dq and nums[dq[-1]] <= val:
            dq.pop()
        dq.append(idx)
        if idx + 1 >= k:
            result.append(nums[dq[0]])
    return result


def main() -> None:
    tokens = sys.stdin.read().split()
    if len(tokens) < 2:
        return
    n, k = int(tokens[0]), int(tokens[1])
    nums = [int(tok) for tok in tokens[2 : 2 + n]]
    print(" ".join(str(x) for x in sliding_window_maximum(nums, k)))


if __name__ == "__main__":
    main()
"""

_DEMO_RUST_SOLUTION = """\
use std::collections::VecDeque;
use std::io::{self, Read};

fn sliding_window_maximum(nums: &[i64], k: usize) -> Vec<i64> {
    if nums.is_empty() || k == 0 || k > nums.len() {
        return Vec::new();
    }
    let mut dq: VecDeque<usize> = VecDeque::with_capacity(k);
    let mut result: Vec<i64> = Vec::with_capacity(nums.len() - k + 1);
    for (idx, &val) in nums.iter().enumerate() {
        while let Some(&front) = dq.front() {
            if front + k <= idx {
                dq.pop_front();
            } else {
                break;
            }
        }
        while let Some(&back) = dq.back() {
            if nums[back] <= val {
                dq.pop_back();
            } else {
                break;
            }
        }
        dq.push_back(idx);
        if idx + 1 >= k {
            if let Some(&front) = dq.front() {
                result.push(nums[front]);
            }
        }
    }
    result
}

fn main() {
    let mut input = String::new();
    if io::stdin().read_to_string(&mut input).is_err() {
        return;
    }
    let mut iter = input.split_whitespace();
    let Some(n_str) = iter.next() else {
        return;
    };
    let Some(k_str) = iter.next() else {
        return;
    };
    let Ok(n) = n_str.parse::<usize>() else {
        return;
    };
    let Ok(k) = k_str.parse::<usize>() else {
        return;
    };
    let nums: Vec<i64> = iter
        .take(n)
        .filter_map(|tok| tok.parse::<i64>().ok())
        .collect();
    let out: Vec<String> = sliding_window_maximum(&nums, k)
        .into_iter()
        .map(|v| v.to_string())
        .collect();
    println!("{}", out.join(" "));
}
"""

_DEMO_CPP_SOLUTION = """\
#include <deque>
#include <iostream>
#include <vector>

int main() {
    std::ios::sync_with_stdio(false);
    std::cin.tie(nullptr);

    int n = 0;
    int k = 0;
    if (!(std::cin >> n >> k) || n <= 0 || k <= 0 || k > n) {
        return 0;
    }
    std::vector<long long> nums(static_cast<std::size_t>(n));
    for (int i = 0; i < n; ++i) {
        std::cin >> nums[static_cast<std::size_t>(i)];
    }

    std::deque<int> dq;
    bool first = true;
    for (int idx = 0; idx < n; ++idx) {
        while (!dq.empty() && dq.front() <= idx - k) {
            dq.pop_front();
        }
        while (!dq.empty() &&
               nums[static_cast<std::size_t>(dq.back())] <= nums[static_cast<std::size_t>(idx)]) {
            dq.pop_back();
        }
        dq.push_back(idx);
        if (idx + 1 >= k) {
            if (!first) {
                std::cout << ' ';
            }
            first = false;
            std::cout << nums[static_cast<std::size_t>(dq.front())];
        }
    }
    std::cout << '\\n';
    return 0;
}
"""

_DEMO_CODE_BY_LANGUAGE: Mapping[str, str] = {
    "python": _DEMO_PYTHON_SOLUTION,
    "rust": _DEMO_RUST_SOLUTION,
    "cpp": _DEMO_CPP_SOLUTION,
}


def validate_and_parse_request(
    payload: Mapping[str, Any],
    *,
    force_demo: bool = False,
) -> PracticeSolveRequest:
    """Validates raw request payload fail-closed (MIME allowlist, 8 MiB cap, language)."""
    if not isinstance(payload, Mapping):
        raise PracticeSolverValidationError("Request payload must be a JSON object.")

    raw_demo = payload.get("demo_mode", False)
    if not isinstance(raw_demo, bool):
        raise PracticeSolverValidationError("demo_mode must be a boolean.")
    demo_mode = force_demo or raw_demo

    raw_language = payload.get("language", "python")
    if raw_language is None:
        language = "python"
    elif isinstance(raw_language, str):
        language = raw_language.strip().lower() or "python"
    else:
        raise PracticeSolverValidationError("language must be a string.")
    if language not in ALLOWED_LANGUAGES:
        allowed = ", ".join(sorted(ALLOWED_LANGUAGES))
        raise PracticeSolverValidationError(
            f"Unsupported language '{language}'. Allowed languages: {allowed}."
        )

    raw_problem_text = payload.get("problem_text")
    if raw_problem_text is None:
        problem_text: str | None = None
    elif isinstance(raw_problem_text, str):
        trimmed_text = raw_problem_text.strip()
        problem_text = trimmed_text if trimmed_text else None
    else:
        raise PracticeSolverValidationError("problem_text must be a string.")

    raw_mime = payload.get("mime_type")
    if raw_mime is None:
        mime_type: str | None = None
    elif isinstance(raw_mime, str):
        trimmed_mime = raw_mime.strip().lower()
        mime_type = trimmed_mime if trimmed_mime else None
    else:
        raise PracticeSolverValidationError("mime_type must be a string.")

    if mime_type is not None and mime_type not in ALLOWED_IMAGE_MIME_TYPES:
        allowed_mimes = ", ".join(sorted(ALLOWED_IMAGE_MIME_TYPES))
        raise PracticeSolverValidationError(
            f"Unsupported image mime_type '{mime_type}'. Allowed MIME types: {allowed_mimes}."
        )

    raw_image = payload.get("image_base64")
    normalized_image: str | None = None
    if raw_image is not None:
        if not isinstance(raw_image, str):
            raise PracticeSolverValidationError("image_base64 must be a string.")
        stripped_image = raw_image.strip()
        if stripped_image:
            data_uri_match = _DATA_URI_RE.match(stripped_image)
            if data_uri_match:
                inferred_mime = data_uri_match.group("mime").lower()
                if inferred_mime not in ALLOWED_IMAGE_MIME_TYPES:
                    allowed_mimes = ", ".join(sorted(ALLOWED_IMAGE_MIME_TYPES))
                    raise PracticeSolverValidationError(
                        f"Unsupported data URI MIME '{inferred_mime}'. "
                        f"Allowed MIME types: {allowed_mimes}."
                    )
                if mime_type is not None and mime_type != inferred_mime:
                    raise PracticeSolverValidationError(
                        f"Conflicting mime_type '{mime_type}' vs data URI '{inferred_mime}'."
                    )
                mime_type = inferred_mime
                stripped_image = data_uri_match.group("data").strip()

            if mime_type is None:
                raise PracticeSolverValidationError(
                    "mime_type is required when image_base64 is provided."
                )

            compact_b64 = re.sub(r"\s+", "", stripped_image)
            if len(compact_b64) > _MAX_BASE64_CHARS:
                raise PracticeSolverValidationError(
                    f"Image payload exceeds maximum allowed size of {MAX_IMAGE_BYTES} bytes (8 MiB)."
                )
            try:
                decoded = base64.b64decode(compact_b64, validate=True)
            except (binascii.Error, ValueError) as exc:
                raise PracticeSolverValidationError(
                    "image_base64 is not valid base64 data."
                ) from exc

            if len(decoded) == 0:
                raise PracticeSolverValidationError("Decoded image payload is empty.")
            if len(decoded) > MAX_IMAGE_BYTES:
                raise PracticeSolverValidationError(
                    f"Decoded image size ({len(decoded)} bytes) exceeds maximum allowed "
                    f"size of {MAX_IMAGE_BYTES} bytes (8 MiB)."
                )
            normalized_image = compact_b64

    if not demo_mode and normalized_image is None and problem_text is None:
        raise PracticeSolverValidationError(
            "Provide at least one of image_base64 or problem_text."
        )

    return PracticeSolveRequest(
        image_base64=normalized_image,
        mime_type=mime_type,
        problem_text=problem_text,
        language=language,
        demo_mode=demo_mode,
    )


def build_demo_walkthrough(language: str) -> PracticeSolveResponse:
    """Returns a deterministic zero-PII solved walkthrough for offline demo preview."""
    if language not in ALLOWED_LANGUAGES:
        allowed = ", ".join(sorted(ALLOWED_LANGUAGES))
        raise PracticeSolverValidationError(
            f"Unsupported language '{language}'. Allowed languages: {allowed}."
        )
    return PracticeSolveResponse(
        mode="demo_fallback",
        title="Sliding Window Maximum (Monotonic Deque)",
        difficulty="hard",
        category="arrays",
        problem_summary=(
            "Given an integer array nums of length n and a sliding window size k (1 <= k <= n), "
            "output the maximum value inside every contiguous subarray of length k. "
            "Input: line 1 contains n and k; line 2 contains n space-separated integers. "
            "Output: space-separated window maximums."
        ),
        reasoning_steps=(
            "Step 1 (Brute force bottleneck): Scanning all k elements per window takes O(nk), "
            "which times out when n, k <= 10^5.",
            "Step 2 (Dominance invariant): Within any window, an earlier element nums[i] <= nums[j] "
            "(i < j) can never become a future maximum because j expires later and is at least as large.",
            "Step 3 (Monotonic decreasing deque): Store candidate indices in strictly decreasing "
            "value order. Pop expired indices from the front (front <= idx - k) and dominated "
            "smaller-or-equal indices from the back before pushing idx.",
            "Step 4 (Amortized O(n) & edge cases): Every index is pushed once and popped at most "
            "once; the front of the deque is always the current window maximum once idx + 1 >= k.",
        ),
        time_complexity="O(n)",
        space_complexity="O(k)",
        edge_cases=(
            "k = 1 (every element is its own window maximum)",
            "k = n (single window spanning the full array)",
            "All negative integers or duplicate maximum values",
            "Strictly increasing or strictly decreasing arrays",
        ),
        solution_code=_DEMO_CODE_BY_LANGUAGE[language],
        suggested_test_cases=(
            SuggestedTestCase(
                label="Sample 1 (standard mixed window)",
                input="8 3\n1 3 -1 -3 5 3 6 7\n",
                expected_output="3 3 5 5 6 7",
            ),
            SuggestedTestCase(
                label="Sample 2 (k = 1 single-element windows)",
                input="4 1\n4 -2 9 0\n",
                expected_output="4 -2 9 0",
            ),
            SuggestedTestCase(
                label="Sample 3 (full array window with duplicates)",
                input="5 5\n2 7 7 -4 3\n",
                expected_output="7",
            ),
        ),
        note=(
            "Demo preview walkthrough (zero network calls). "
            "Set GEMINI_API_KEY in live hunt serve mode to analyze your own screenshots."
        ),
    )


def build_unconfigured_response(request: PracticeSolveRequest) -> PracticeSolveResponse:
    """Returns clean degradation when GEMINI_API_KEY is unset in live mode."""
    summary = (
        request.problem_text
        if request.problem_text
        else "Live multimodal screenshot analysis requires GEMINI_API_KEY in your local environment."
    )
    return PracticeSolveResponse(
        mode="unconfigured",
        title="Gemini Multimodal Solver Unconfigured",
        difficulty="medium",
        category="custom",
        problem_summary=summary,
        reasoning_steps=(),
        time_complexity="N/A",
        space_complexity="N/A",
        edge_cases=(),
        solution_code="",
        suggested_test_cases=(),
        note=UNCONFIGURED_NOTE,
    )


def build_gemini_request_body(request: PracticeSolveRequest) -> dict[str, Any]:
    """Builds a Gemini `generateContent` JSON request with inline image + strict JSON output."""
    prompt_lines = [
        f"Target implementation language: {request.language}.",
        "Analyze the provided problem statement and/or screenshot, extract the problem cleanly, "
        "explain the optimal approach in 3-5 concise reasoning steps, state exact Big-O time "
        "and space complexity, list key edge cases, provide a clean runnable stdin/stdout "
        f"solution in {request.language}, and include 2-3 concrete stdin/stdout test cases.",
    ]
    if request.problem_text:
        prompt_lines.append("")
        prompt_lines.append("Additional problem text / notes:")
        prompt_lines.append(request.problem_text)

    parts: list[dict[str, Any]] = [{"text": "\n".join(prompt_lines)}]
    if request.image_base64 and request.mime_type:
        parts.append(
            {
                "inline_data": {
                    "mime_type": request.mime_type,
                    "data": request.image_base64,
                }
            }
        )

    return {
        "system_instruction": {"parts": [{"text": SYSTEM_PROMPT}]},
        "contents": [{"role": "user", "parts": parts}],
        "generationConfig": {
            "temperature": 0.2,
            "responseMimeType": "application/json",
            "responseSchema": GEMINI_RESPONSE_SCHEMA,
        },
    }


def parse_gemini_http_response(raw_response_body: bytes | str) -> PracticeSolveResponse:
    """Parses and strictly validates a Gemini `generateContent` HTTP response body."""
    if isinstance(raw_response_body, bytes):
        try:
            body_text = raw_response_body.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise PracticeSolverUpstreamError(
                "Gemini HTTP response body is not valid UTF-8."
            ) from exc
    else:
        body_text = raw_response_body

    try:
        envelope = json.loads(body_text)
    except json.JSONDecodeError as exc:
        raise PracticeSolverUpstreamError(
            "Gemini HTTP response body is not valid JSON."
        ) from exc

    if not isinstance(envelope, Mapping):
        raise PracticeSolverUpstreamError("Gemini response envelope must be a JSON object.")

    candidates = envelope.get("candidates")
    if not isinstance(candidates, list) or not candidates:
        raise PracticeSolverUpstreamError("Gemini response contains no candidates.")

    first_candidate = candidates[0]
    if not isinstance(first_candidate, Mapping):
        raise PracticeSolverUpstreamError("Gemini candidate entry is malformed.")

    content = first_candidate.get("content")
    if not isinstance(content, Mapping):
        raise PracticeSolverUpstreamError("Gemini candidate is missing content.")

    parts = content.get("parts")
    if not isinstance(parts, list) or not parts:
        raise PracticeSolverUpstreamError("Gemini candidate content contains no parts.")

    text_chunks = [
        part["text"]
        for part in parts
        if isinstance(part, Mapping) and isinstance(part.get("text"), str) and part["text"].strip()
    ]
    if not text_chunks:
        raise PracticeSolverUpstreamError("Gemini candidate parts contained no JSON text.")

    model_text = "\n".join(text_chunks).strip()
    fence_match = _CODE_FENCE_RE.match(model_text)
    if fence_match:
        model_text = fence_match.group(1).strip()

    try:
        structured = json.loads(model_text)
    except json.JSONDecodeError as exc:
        raise PracticeSolverUpstreamError(
            "Gemini model output was not valid JSON."
        ) from exc

    if not isinstance(structured, Mapping):
        raise PracticeSolverUpstreamError("Gemini structured output must be a JSON object.")

    title = _require_nonempty_str(structured, "title")
    problem_summary = _require_nonempty_str(structured, "problem_summary")
    time_complexity = _require_nonempty_str(structured, "time_complexity")
    space_complexity = _require_nonempty_str(structured, "space_complexity")
    solution_code = _require_nonempty_str(structured, "solution_code")

    raw_difficulty = _require_nonempty_str(structured, "difficulty").lower()
    if raw_difficulty not in ALLOWED_DIFFICULTIES:
        raise PracticeSolverUpstreamError(
            f"Gemini returned invalid difficulty '{raw_difficulty}'."
        )

    raw_category = _require_nonempty_str(structured, "category").lower()
    category = raw_category if raw_category in ALLOWED_CATEGORIES else "custom"

    reasoning_steps = _require_str_list(structured, "reasoning_steps", min_items=1)
    edge_cases = _require_str_list(structured, "edge_cases", min_items=0)
    suggested_test_cases = _parse_test_cases(structured.get("suggested_test_cases"))

    raw_note = structured.get("note")
    note = raw_note.strip() if isinstance(raw_note, str) and raw_note.strip() else None

    return PracticeSolveResponse(
        mode="gemini_multimodal",
        title=title,
        difficulty=raw_difficulty,
        category=category,
        problem_summary=problem_summary,
        reasoning_steps=reasoning_steps,
        time_complexity=time_complexity,
        space_complexity=space_complexity,
        edge_cases=edge_cases,
        solution_code=solution_code,
        suggested_test_cases=suggested_test_cases,
        note=note,
    )


def _require_nonempty_str(mapping: Mapping[str, Any], key: str) -> str:
    value = mapping.get(key)
    if not isinstance(value, str) or not value.strip():
        raise PracticeSolverUpstreamError(
            f"Gemini structured output missing non-empty string field '{key}'."
        )
    return value.strip()


def _require_str_list(
    mapping: Mapping[str, Any],
    key: str,
    *,
    min_items: int,
) -> tuple[str, ...]:
    value = mapping.get(key)
    if not isinstance(value, list):
        raise PracticeSolverUpstreamError(
            f"Gemini structured output field '{key}' must be a list of strings."
        )
    cleaned: list[str] = []
    for item in value:
        if not isinstance(item, str):
            raise PracticeSolverUpstreamError(
                f"Gemini structured output field '{key}' contains a non-string entry."
            )
        trimmed = item.strip()
        if trimmed:
            cleaned.append(trimmed)
    if len(cleaned) < min_items:
        raise PracticeSolverUpstreamError(
            f"Gemini structured output field '{key}' must contain at least {min_items} item(s)."
        )
    return tuple(cleaned)


def _parse_test_cases(raw_cases: Any) -> tuple[SuggestedTestCase, ...]:
    if raw_cases is None:
        return ()
    if not isinstance(raw_cases, list):
        raise PracticeSolverUpstreamError(
            "Gemini structured output field 'suggested_test_cases' must be a list."
        )
    cases: list[SuggestedTestCase] = []
    for idx, entry in enumerate(raw_cases):
        if not isinstance(entry, Mapping):
            raise PracticeSolverUpstreamError(
                f"suggested_test_cases[{idx}] must be an object."
            )
        label = entry.get("label")
        tc_input = entry.get("input")
        expected = entry.get("expected_output")
        if (
            not isinstance(label, str)
            or not label.strip()
            or not isinstance(tc_input, str)
            or not isinstance(expected, str)
        ):
            raise PracticeSolverUpstreamError(
                f"suggested_test_cases[{idx}] requires string label, input, and expected_output."
            )
        cases.append(
            SuggestedTestCase(
                label=label.strip(),
                input=tc_input,
                expected_output=expected.strip(),
            )
        )
    return tuple(cases)


def solve_practice_problem(
    payload: Mapping[str, Any],
    *,
    force_demo: bool = False,
    environ: Mapping[str, str] | None = None,
    urlopen: Callable[..., Any] | None = None,
    timeout_seconds: float = DEFAULT_HTTP_TIMEOUT_SECONDS,
) -> PracticeSolveResponse:
    """Validates request and executes demo, unconfigured, or live Gemini multimodal solving."""
    request = validate_and_parse_request(payload, force_demo=force_demo)
    if request.demo_mode:
        return build_demo_walkthrough(request.language)

    env = environ if environ is not None else os.environ
    api_key = (env.get("GEMINI_API_KEY") or "").strip()
    if not api_key:
        return build_unconfigured_response(request)

    model = (env.get("GEMINI_MODEL") or DEFAULT_GEMINI_MODEL).strip() or DEFAULT_GEMINI_MODEL
    if not _MODEL_NAME_RE.match(model):
        raise PracticeSolverValidationError(
            f"Invalid GEMINI_MODEL '{model}'; expected alphanumeric/dash/dot identifier."
        )

    endpoint = f"{GEMINI_API_BASE_URL}/{model}:generateContent"
    body_bytes = json.dumps(build_gemini_request_body(request)).encode("utf-8")
    http_request = urllib.request.Request(
        endpoint,
        data=body_bytes,
        headers={
            "Content-Type": "application/json",
            "x-goog-api-key": api_key,
        },
        method="POST",
    )

    opener = urlopen if urlopen is not None else urllib.request.urlopen
    try:
        with opener(http_request, timeout=timeout_seconds) as response:
            raw_body = response.read()
    except urllib.error.HTTPError as exc:
        raise PracticeSolverUpstreamError(
            f"Gemini multimodal API returned HTTP {exc.code}."
        ) from exc
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise PracticeSolverUpstreamError(
            f"Gemini multimodal API request failed: {exc}"
        ) from exc

    return parse_gemini_http_response(raw_body)


def main(
    argv: Sequence[str] | None = None,
    *,
    stdin: TextIO | None = None,
    stdout: TextIO | None = None,
    stderr: TextIO | None = None,
    environ: Mapping[str, str] | None = None,
    urlopen: Callable[..., Any] | None = None,
) -> int:
    """CLI entrypoint: reads JSON request from stdin, writes structured JSON to stdout."""
    parser = argparse.ArgumentParser(
        prog="hunt_orchestrator.practice_solver",
        description="Multimodal offline coding practice screenshot analyzer and reasoning solver.",
    )
    parser.add_argument(
        "--demo",
        action="store_true",
        help="Return deterministic zero-PII demo walkthrough with zero network calls.",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)

    in_stream = stdin if stdin is not None else sys.stdin
    out_stream = stdout if stdout is not None else sys.stdout
    err_stream = stderr if stderr is not None else sys.stderr

    raw_stdin = in_stream.read().strip()
    if not raw_stdin:
        if args.demo:
            payload: dict[str, Any] = {"demo_mode": True}
        else:
            err_stream.write(
                json.dumps(
                    {
                        "code": "validation_error",
                        "error": "Expected a JSON request payload on stdin.",
                    }
                )
                + "\n"
            )
            return 2
    else:
        try:
            parsed = json.loads(raw_stdin)
        except json.JSONDecodeError as exc:
            err_stream.write(
                json.dumps(
                    {
                        "code": "validation_error",
                        "error": f"Invalid JSON input on stdin: {exc.msg}",
                    }
                )
                + "\n"
            )
            return 2
        if not isinstance(parsed, dict):
            err_stream.write(
                json.dumps(
                    {
                        "code": "validation_error",
                        "error": "Stdin JSON root must be an object.",
                    }
                )
                + "\n"
            )
            return 2
        payload = parsed

    try:
        result = solve_practice_problem(
            payload,
            force_demo=args.demo,
            environ=environ,
            urlopen=urlopen,
        )
    except PracticeSolverValidationError as exc:
        err_stream.write(
            json.dumps({"code": "validation_error", "error": str(exc)}) + "\n"
        )
        return 2
    except PracticeSolverUpstreamError as exc:
        err_stream.write(
            json.dumps({"code": "upstream_error", "error": str(exc)}) + "\n"
        )
        return 1

    out_stream.write(json.dumps(result.to_dict(), indent=2) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
