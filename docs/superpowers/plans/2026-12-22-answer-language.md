# Language of Summaries and Answers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Summaries and answers are written in the articles' language or in English, as the user chooses.

**Architecture:** One enum in core, stored in `AnalysisConfig` (absent in older runs) and in `AiDefaults`. The prompts for summaries, answers and both merges take it. The page, AI setup and ✨ set it.

**Tech Stack:** Rust 2024, Iced 0.14, serde.

**Spec:** docs/superpowers/specs/2026-12-22-answer-language-design.md

## Global Constraints

- The constraints of `2026-12-22-custom-analysis.md` hold: a press is the consent, every request is under the budget guard, no schema change, Windows and Linux.
- Labels verbatim: `Result language`, `Same as the articles`, `English`.
- A config without the field sends byte-identical prompts to today's.
- `PROMPT_VERSION` and all cache keys stay unchanged.

## Review Focus

- A run saved by an older version, or paused before this change, resumed: same prompts, parts reused.
- Mixed languages over more than 40 articles: one language in the merged text, not one per group.
- An English question about Finnish articles, both choices.
- AI setup changed while the page has a finished estimate: the choice follows, the estimate is redone.
- AI defaults saved before the field existed load with *Same as the articles*.

### Task 1: The choice, end to end

**Files:** Modify `crates/core/src/{analysis,ai_defaults,estimate}.rs`, `crates/ai/src/{prompts,runner}.rs`, `crates/app/src/research.rs`, `crates/app/src/research/{form,page,runs}.rs`, `crates/app/src/{providers,ai_setup,quick,help}.rs`, `docs/guide.md`, `CHANGELOG.md`; tests beside them.

**Interfaces (produces):** `pub enum WriteIn { Articles, English }` (serde snake_case, default `Articles`) in core `analysis`; `AnalysisConfig.write_in: Option<WriteIn>` (`#[serde(default)]`, `None` = a run from before); `AiDefaults.write_in: WriteIn` (`#[serde(default)]`).

- [ ] **Step 1: Failing tests, core:** old config JSON gives `None`; old defaults JSON gives `Articles`; both round-trip; `quick_config` copies the default.
- [ ] **Step 2: Failing tests, prompts:** for each of the four requests (summary, summary merge, answer, answer merge): `None` equals today's text exactly; `English` says to write every text field in English; `Articles` says the language most of the articles are in, and in the merges the language most of the partial texts are in. The answer requests let a language asked for in the question win. The instruction is outside the `<articles>` block, and with a choice made the words "in the language of the question" are gone.
- [ ] **Step 3: Implement** core, prompts and runner. The runner passes `config.write_in` to all four.
- [ ] **Step 4: Failing tests, runner and estimate:** a run over two groups sends the same choice in every group and the merge; a paused run without the field resumes with reused parts; the estimate covers the longer prompts.
- [ ] **Step 5: Failing tests, app:** the row shows only with a summary ticked or a non-blank question; changing it drops the finished estimate; changed AI defaults set it; the config carries it; ✨ sends the default.
- [ ] **Step 6: Implement** the row in step 1 (the segmented control of step 2's dates), the choice in AI setup beside the other defaults, and a line in an earlier run's details.
- [ ] **Step 7: Texts:** guide (AI analysis, ✨, AI setup), help and changelog (Added).
- [ ] **Step 8: Run** fmt, clippy and all tests. Expected: all pass. Commit.
