# HuntOS engineering contract

HuntOS is a local-first, Rust-core job search operating system paired with a typed MCP tool boundary and a Python Antigravity SDK agent sidecar.

## Repository skills

Use [hunt-os-dev](.agents/skills/hunt-os-dev/SKILL.md) for the engineering and verification workflow. Choose the task-specific skill by the requested outcome:

- [Agent message board](.agents/skills/hunt-os-board/SKILL.md): coordinate parallel workers, claim resources, and exchange findings across local agent tools.
- [Code review](.agents/skills/hunt-os-code-review/SKILL.md): inspect a diff or recheck a fix against the exact revision.
- [PR writing](.agents/skills/hunt-os-pr-writing/SKILL.md): turn the branch diff and test evidence into a pull request.
- [Linear ticket writing](.agents/skills/hunt-os-linear-ticket-writing/SKILL.md): scope an issue and define observable acceptance criteria.
- [Linear ticket implementation](.agents/skills/hunt-os-linear-ticket-implementation/SKILL.md): implement an existing issue and report evidence for each criterion.

## Architecture boundaries

- **`crates/hunt-domain`**: Pure, WASM-safe domain core owning typed identifiers, lifecycle statuses, rolling application caps, recruiter locks, and policy violations. Never depends on I/O, storage backends, browser automation, or UI frameworks.
- **`crates/hunt-store`**: Persistence boundary traits and zero-PII public export validation. Local private state stays local; public dashboard exports pass through the zero-PII gate.
- **`crates/hunt-ats`**: Read-only public ATS connector contracts and single-page ATS-clean resume verification gates.
- **`crates/hunt-mcp`**: Typed MCP tool registry exposing structured capabilities to the agent orchestrator.
- **`apps/ui`**: WASM-compilable UI shell depending on `hunt-domain`, `hunt-api`, and `hunt-ledger`; never holds a second authoritative store.
- **`orchestrator/`**: Python sidecar wiring multi-agent workflows over the `hunt-mcp` boundary.

## Writing Rust code

- **Model the domain in the type system.** Encode valid states and invariants in enums and validated newtypes rather than boolean flags, paired `Option`s, or raw strings.
- **No unsafe code.** Every crate enforces `#![forbid(unsafe_code)]` and opts into workspace lints via `[lints] workspace = true`.
- **Define each rule once.** Policy checks (rolling caps, recruiter locks, duplicate prevention, zero-PII export validation, 1-page resume verification) live at their owning module and every caller delegates to them.
- **Preserve error causes and make failure look like failure.** Return typed errors with actionable context; never swallow `Result`s or report failed checks as clean.

## Safety and compliance invariants

- Never bypass authentication, MFA, CAPTCHAs, or anti-bot challenges. Pause and hand off to the human operator.
- Never submit an application or send external outreach without explicit approval, and always honor active `RecruiterLock` and `CompanyPolicy` rolling caps.
- Never commit personal contact details (personal email addresses, phone numbers, street addresses), credentials, or auth tokens into source, docs, or public export bundles.

## Local verification and CI

Run the single local check entry point that matches CI before pushing, inside the dev shell:

```sh
nix develop .#agent --command scripts/dev-check.sh --tier touched     # changed crates, static UI gate if UI changed, Python/PII checks (default)
nix develop .#agent --command scripts/dev-check.sh --tier pre-commit  # staged fmt, Clippy, static UI gate if UI staged, Python/PII checks
nix develop .#agent --command scripts/dev-check.sh --tier full        # everything CI runs: fmt, static UI gate, host + wasm32 Clippy, tests, WASM parity, Leptos UI build, board swarm scenario, Python & PII checks
```

The Nix dev shells (`nix develop`, `nix develop .#agent`) provide every tool `scripts/dev-check.sh` and CI use: the pinned Rust toolchain (`rust-toolchain.toml`) with `wasm32-unknown-unknown`, `clang`, `lld`, `cargo-deny`, `cargo-leptos`, `wasm-bindgen-cli`, `binaryen`, `nodejs`, `python3`, `tectonic`, and `poppler-utils`. When a tool is missing on the host, run the command through `nix develop .#agent --command <cmd>`. Never skip a check because the host lacks a tool; if the dev shell lacks it too, add it to `flake.nix`.

## Documentation

Repository documentation states current truth and direction so a cold reader understands what holds today. Write descriptions rather than histories: omit dated changelogs, audit trails, issue-tracker IDs, and wording like "previously" or "we changed X to Y." Update text in place when truth changes; Git history keeps how it got there.
