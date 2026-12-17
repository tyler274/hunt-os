# Work Style Assessment simulator

HuntOS includes a practice simulator, scoring engine and trainer for forced-choice work style questionnaires. Its format follows the public format of Amazon's Work Style Assessment: two statements per question and a four-point answer scale with no neutral option. The scoring follows forced-choice (ipsative) psychometrics.

## Provenance

- **Items are original.** Every statement was written for HuntOS. None comes from an Amazon test, and the scores do not predict any employer's decision. The same statement appears in the UI guide, the report and the MCP responses (`PROVENANCE_STATEMENT` in `hunt_domain::assessment`).
- **Trait-to-principle mapping** is based on Amazon's public [Leadership Principles](https://www.amazon.jobs/content/en/our-workplace/leadership-principles) page.
- **Methodology:** Brown, A., & Maydeu-Olivares, A. (2011). *Item response modeling of forced-choice questionnaires.* Educational and Psychological Measurement, 71(3), 460–502. HuntOS uses the pairwise-comparison framing and polarity-aware keying from that work. It uses a transparent integer scoring rule in place of a fitted Thurstonian IRT model, so a candidate can trace every point.
- **Coaching aims at self-understanding.** The trainer helps candidates find out which priorities they actually hold and answer them consistently. It does not teach the "right" answers.

## Where it lives

| Layer | Location | Responsibility |
| :--- | :--- | :--- |
| Domain | `crates/hunt-domain/src/assessment/` | Traits, Leadership Principles, corpus, session generation, scoring, audit, role profiles, per-answer feedback and reports. Pure and WASM-safe. |
| Persistence | `crates/hunt-store/src/work_style.rs`, migration `m20261215_000006_work_style_assessment` | `WorkStyleStore` trait on `SqliteStore`: the `work_style_session`, `work_style_response` and `work_style_score_snapshot` tables. |
| MCP | `crates/hunt-mcp/src/assessment.rs` | Four tools with the `LocalPracticeSession` capability, which run without human approval. The orchestrator lists them in `PRACTICE_MCP_TOOLS`, and its config validation stops them from being reclassified as confirmation-gated or denied. |
| Local server | `crates/hunt-cli/src/work_style.rs` | `hunt serve` endpoints that save finished dashboard sessions and list history. |
| WASM | `crates/hunt-wasm/src/assessment.rs` | `wsaGuideJson`, `wsaStartSessionJson`, `wsaFeedbackJson` and `wsaReportJson` translate JSON to and from the domain. |
| UI | `apps/ui/static` (Work Style tab) | Renders the WASM output. It holds only in-progress answers. |

Every rule lives in `hunt-domain`. The store, MCP tools, server, WASM bindings and UI call it and never re-implement scoring or auditing.

## Traits and corpus

Ten traits (`WorkTrait`) map to Leadership Principles (`LeadershipPrinciple`, 16 principles): Deliver Results, Attention to Detail, Learn and Be Curious, Adaptability, Structured Planning, Humility and Trust, Resilience, Customer Obsession, Disagree and Commit, and Ownership and Bias for Action. Each trait has a plain-English description and a coaching anchor. The anchor is a prompt to recall a real situation before answering.

Each `Statement` has a trait and a `Polarity`: `Positive`, `NeutralHedged` (true of almost anyone) or `Negative` (an admitted weakness). A `ForcedChoiceItem` pairs two statements on different traits. `ForcedChoiceItem::new` derives its `PairKind` from the two polarities and rejects combinations that have no archetype: same-trait pairs, hedged-vs-hedged pairs and hedged-vs-negative pairs.

| Pair kind | What it reveals |
| :--- | :--- |
| `PositiveVsNegative` | Whether you over-endorse weaknesses. Choosing the weakness lowers both traits. |
| `PositiveVsNeutral` | Whether you prefer safe hedges to confident strengths. |
| `PositiveVsPositive` | Your priority order between two strengths. Any choice is a trade-off. |
| `NegativeVsNegative` | Which weakness you consider smaller. |

The built-in corpus (`Corpus::builtin()`) contains 105 items built from 120 statements, 12 per trait. Every trait appears in 21 items. The pair kinds split into 45 positive-vs-positive, 30 positive-vs-hedged, 15 positive-vs-negative and 15 negative-vs-negative items. All 45 trait pairs appear more than once with reworded statements, and every pair appears with its sides flipped. Corpus tests enforce unique ids and text, balanced coverage, valid pair kinds, and the repeated and flipped matchups.

## Sessions

`generate_session(corpus, preset, mode, seed)` produces the same `SessionPlan` for the same inputs. It uses a SplitMix64 generator, so it needs no OS entropy and runs in WASM.

| Preset | Items | Selection |
| :--- | :--- | :--- |
| `QuickDrill` | 15 | Whole corpus |
| `FullSimulation` | 50 | Whole corpus |
| `TrickyPairsOnly` | 20 | Positive-vs-positive and negative-vs-negative only |
| `WeakTraitFocus` | 20 | Items touching the listed traits, by default the three lowest from the last completed session |

The generator takes whole trait-pair groups, so repeated matchups land in the same session and the auditor has comparisons to make. It prefers the least-used traits to spread coverage, then reorders the items so the same pair never appears twice in a row. `SessionMode::ExamSimulation` hides traits and polarities until the end. `SessionMode::Training` reveals them after each answer.

## Scoring

The answer scale is `ChoiceStrength`: `MostLikeLeft`, `MoreLikeLeft`, `MoreLikeRight` or `MostLikeRight`. "Most" has weight 2 and "More" has weight 1. The polarity key is +2 for positive, +1 for hedged and −2 for negative.

One rule produces every score (`scoring::contribution`):

- chosen side: `+weight × key`
- rejected side: `−weight × key`

A trait's raw total is the sum of its contributions. Its maximum swing is `Σ 2 × |key|` over the items where it appeared. The normalized score is `(raw + swing) / (2 × swing)`, mapped to 0–100. A trait that never appeared scores 50 and counts as unmeasured. A Leadership Principle cluster score is the mean of its measured traits.

## Consistency and transitivity audit

`audit_consistency` reports three kinds of finding. Each cites the item positions, item ids and statement text behind it.

- **Direct reversal:** two answers on the same trait pair favor opposite traits, usually after rewording and a side flip. If both answers used "Most like me" the reversal is *major*; otherwise it is *minor*, which may be a genuinely close call.
- **Transitivity cycle:** the net preference per trait pair forms a directed graph. Every decided triad that loops (A > B > C > A) is reported with the items behind each edge.
- **Negative "Most like me":** the strongest possible endorsement of an admitted weakness.

The 0–100 consistency score starts at 100 and subtracts up to 50 points for the weighted reversal rate across comparable repeats (major counts 2, minor 1), up to 30 for the cycle rate across decided triads, and up to 20 for the share of negative "Most" answers. `AuditCoverage` reports how many comparisons were possible. A short drill may have few comparisons, so its score carries less evidence.

Training mode calls the same reversal check after each answer (`item_feedback`). The per-question debrief in the report uses that check too.

## Role profiles and coaching

Each `RolePreset` (`AmazonSde`, `SeniorSystemsEngineer` or `TechLead`) defines a target band for every trait. `RoleFit::evaluate` labels each measured trait `within`, `below` or `above` its band and computes fit as `100 − 2 × mean |distance outside the band|`. It then produces prioritized coaching recommendations. These pair the trait's coaching anchor with its related principles, and they add a consistency recommendation when the audit score is below 70. The recommendations tell a candidate to collect real evidence for a low trait, or to recheck whether a low score understates them. They never suggest answering against one's actual behavior.

## Interfaces

### MCP tools

| Tool | Required input | Optional input | Returns |
| :--- | :--- | :--- | :--- |
| `assessment_start_session` | `preset` (`quick_drill`, `full_simulation`, `tricky_pairs_only`, `weak_trait_focus`) | `mode` (`exam_simulation`, `training`), `role`, `seed`, `focus_traits` | Session id and the planned items. Trait hints appear in training mode only. |
| `assessment_submit_response` | `session_id`, `item_id`, `choice` | `complete` | Progress, training feedback and, when the session completes, the report |
| `assessment_get_report` | `session_id` | `role` | Full report |
| `assessment_list_history` | — | `limit` (1–200) | Session summaries with score snapshots |

### `hunt serve` endpoints

| Method and path | Purpose |
| :--- | :--- |
| `GET /api/work-style/sessions?limit=N` | Recent sessions and the latest trait scores, which seed Weak-Trait Focus |
| `POST /api/work-style/sessions` | Saves a finished dashboard session as `{ plan, role, responses }`. The server regenerates the plan from its preset, mode and seed and rejects any mismatch. |
| `GET /api/work-style/sessions/{id}/report?role=R` | Rebuilds a stored report |

### Dashboard

The Work Style tab offers a choice of mode, session preset, role and seed. Each question card shows the left and right statements and a four-pill radio group: `Most like me`, `More like me`, `< or >`, `More like me`, `Most like me`. The card also has Back and Next buttons and a progress bar. Keyboard shortcuts: **1–4** choose an answer, **Enter** goes to the next question and **Backspace** goes back.

Training mode adds an expandable coach panel after each answer. It shows each side's trait, polarity and point change, why More and Most differ for the pair kind, conflicts with earlier answers, and the related principles.

The results dashboard shows:

- trait bars against the role band, and a radar chart
- principle alignment
- the audit, whose item citations open the per-question debrief
- role fit with coaching

The Candidate Guide drawer explains provenance, the four archetypes, ipsative trade-offs, consistency traps, and how to prepare an authentic profile. The static GitHub Pages build runs the same WASM engine but does not save sessions.

## Privacy

Assessment sessions, responses and score snapshots live only in the private local SQLite database. The public snapshot exporter does not read the `work_style_*` tables, so assessment data never reaches GitHub Pages bundles. Statements and reports contain no personal data.
