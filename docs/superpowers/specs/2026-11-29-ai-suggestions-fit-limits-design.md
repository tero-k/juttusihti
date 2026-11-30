# AI suggestions that fit the group limits — design

Date: 2026-11-29. Status: draft for approval.

## Why

Compare with AI ("AI suggestions") plans blind: it is sent group names and publisher terms, never
the user's categories or the group limits. When groups are already at their limit (Detailed = 12,
Kotimaa holds 12), the AI still files new categories there, the rows are marked "X is full", and
Apply stays greyed out until the user fixes each row by hand, often in rows scrolled out of view.
The user wants the suggestions to fit from the start.

## What the user asked for

When a suggested category does not fit its group, in this order:

1. **Fold it into a similar category already in the group** (no new category).
2. **Merge some of the group's existing categories** to make room, then add it.
3. **Last resort: a new group** for it.

The user chose to do this up front (approach A below): the AI is told the limits and what each
group holds, and its answer already fits.

## Goals

- One request, one dialog: the suggestions arrive already fitting the limits.
- Every merge and every new group is visible in the dialog and can be accepted or skipped;
  nothing is saved before Apply (unchanged rule).
- Merges done through Apply are undoable from History, like Simplify merges.
- Works with all providers, including Anthropic with `schema_in_prompt` (see Constraints).

## Non-goals

- No change to Simplify, Merge into one category…, or the ✨ on Uncategorized.
- No automatic raising of limits.
- No AI merges across groups (a merge is within one group).

## Anti-goals (failure even if it "works")

- Merging categories the user did not see proposed, or without Undo.
- The request failing outright because the model's JSON is a little off (Anthropic answers are
  not constrained to the schema).
- Sending more than the consent panel says is sent.

## Constraints

- **Anthropic and JSON.** Since 3ae0f62, Compare sends `schema_in_prompt: true`: for Anthropic the
  schema is described in the system prompt and the answer is not constrained (with
  `output_config.format`, Claude skipped thinking and returned a near-empty object). The new
  answer shape must therefore stay in the same request with the same flag, and the validator must
  be lenient: a missing or malformed `merges`/`groups` list means "none", and a bad entry is
  dropped, never failing the whole answer.
- **OpenAI strict schemas** need every property in `required` and `additionalProperties: false`,
  so new keys are always present (possibly empty lists, `""` for "no value").
- **Privacy / consent.** Compare is documented as sending "never your category names". This
  changes: the consent panel, `help.rs` and `docs/guide.md` must say that category names (and
  which group each is in) are sent. Article text is still never sent.
- Group limits now have no upper cap (branch `tero-k/no-limit-cap`); Ungrouped is limited by the
  detail level for AI additions, as today.
- Token budget: the input grows by the category list (names plus term ids already sent).

## Approaches considered

1. **One smarter request (chosen).** The Compare request also carries each group's limit and
   count and the user's categories (name, group, term ids). The answer can pair AI categories with
   the user's, propose merges of the user's categories within a group, and propose new groups when
   nothing fits. One request, the AI sees the whole picture so its choices are consistent. Biggest
   code change: new answer fields, a new merge row in the dialog, merges in Apply.
2. **Two requests chained.** Run Compare as today, then automatically run Simplify on each group
   it would overfill, with the incoming categories included. Reuses Simplify almost unchanged, but
   costs two AI calls and the first pass still plans blind, so the second only patches. Rejected:
   it is option B (fix afterwards) in disguise.
3. **No AI for the fitting** (e.g. merge the smallest categories). Rejected: makes bad merges.

## The design

### Request (`crates/ai/src/categorize.rs`)

Data block gains, when the user has groups:

- `groups`: `{ref: "id:<n>", name, limit, count}` — and Ungrouped is described in the prompt
  with its limit.
- `categories`: the user's categories `{ref: "mine:<id>", name, group: "id:<n>" | "", term_ids}`,
  `term_ids` limited to terms that are in this request.

System prompt, replacing `GROUPS_LISTED`, tells the model, in this order of preference:

1. When one of its categories means the same as one of the user's, say so with
   `"into": "mine:<id>"` (it then adds no category to the group).
2. A group must not end up with more categories than its `limit`. To make room, it may propose
   `merges`: two or more of the user's categories **in the same group** merged into one, with a
   name.
3. Only when a category fits no listed group, even after merges, it may propose a new group
   `{ref: "new:<n>", name}` and file the category there.

### Answer schema

```
{
  "groups":     [{ "ref", "name" }],                          // new groups only
  "categories": [{ "ref", "name", "group", "into", "term_ids" }],   // into: "mine:<id>" or ""
  "merges":     [{ "name", "members": ["mine:<id>", ...] }]
}
```

All keys required; `into` is `""` when unused; `merges` may be empty.

### Validation (lenient, against what was sent)

- Existing rules for terms, names and temps stay.
- `into`: must name a sent category; it becomes the row's pairing (`Pairing::With`), overriding
  the shared-term auto pairing. Unknown → ignored (auto pairing as today).
- `merges`: members must be sent categories, at least two distinct, all in the same group, and a
  category may be in only one merge; otherwise the merge is dropped. The kept category is the
  member with the most terms (ties: lowest id); the name defaults to the kept one's if empty.
- `new:<n>` groups are now accepted also when the user has groups. Groups no category uses are
  dropped (as today).
- A missing or non-array `merges`/`groups`, or a missing `into`, is treated as empty — never an
  error.

### Proposal and draft (`crates/core/src/category_compare.rs`)

- `AiCategory` gains `into: Option<CategoryId>`; `AiProposal` gains `merges: Vec<AiMerge>`
  (`temp`, `name`, `kept`, `members`). `#[serde(default)]` so saved drafts still read.
- `CompareDraft` gains per-merge edits: accepted (default true) and an edited name.
- `rows()` and `overfull()` count accepted merges: a group's count drops by
  `members.len() - 1` per accepted merge. The "X is full" check stays as the safety net; skipping
  a merge can bring it back.
- A pairing to a merge member resolves to the merge's kept category.

### Dialog (`crates/app/src/organise_compare.rs`)

A "Make room" section above the rows, one row per merge:

```
Make room in Kotimaa
  Opiskelu + Ammattikoulut  →  [Koulutus      ]      [Merge | Skip]
```

Name editable, Merge/Skip per row. New groups show as today ("Foo (new)" in the group picker
and on the rows that use them). The header line counts merges ("Added 4 categories, merged 3,
moved 22 terms" style).

### Apply

In the same transaction, before the existing steps: run each accepted merge with
`category_history::merge_set`, then record all of them as one History entry (kind `simplify`,
summary "AI suggestions: merged …"), so Undo restores them. Then the existing Apply runs with
pairings to merged members redirected to the kept category.

### Consent, help, docs

- Consent panel line for Compare: sends publisher terms with feed titles, headlines from feeds
  without terms, **your group names and limits, and your category names**; never article text.
- `help.rs` Compare paragraph and `docs/guide.md` updated to match; CHANGELOG entry.

## Testing

- Validator: `into`, merges (cross-group, duplicate member, unknown id, single member → dropped),
  new groups with existing groups, and answers missing `merges`/`into` entirely.
- `rows`/`overfull` with accepted and skipped merges.
- Apply: merges applied, History entry undoes them, pairing to a merged member.
- Old saved drafts (without the new fields) still load.
- A recorded real answer from Anthropic and OpenAI on a fixture with a full group (manual check
  in the app on a DB copy).

## Calls made by Claude (check these)

- Merges only among the user's categories and only within one group.
- The kept category is the member with the most terms.
- Merges are only for making room: a merge in a group that would not be over its limit without
  it is dropped by the validator (tidying in general stays Simplify's job).
- A row paired through `into` defaults to Yours (your category stays and takes the terms), so
  it adds nothing to the group.
- History records the merges as kind `simplify` (no new kind, so no migration).
- AI additions to Ungrouped still respect the detail level.

## Left to the builder

Prompt wording, exact token budget numbers, layout details of the "Make room" section.
