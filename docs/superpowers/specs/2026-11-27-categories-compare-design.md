# Categories: compare the AI's set with your own

Date: 2026-11-27. Status: draft for approval.

Revises the **AI suggestions** part of `2026-11-13-categories-design.md` (and its later
revisions). Everything else there still holds: groups, categories, publisher terms, the
Organise screen, manual > RSS > AI per article, and the ✨ on Uncategorized.

## Why

A user on Anthropic reports that AI categorisation "does nothing" for him: he never sees new
categories. Reading the code shows this is the design working as written, not a provider
failure:

- **Suggest categories** only sends *unsorted* terms and *ungrouped* categories, and its prompt
  says to create a new category "only when no category fits". A user who already has
  categories gets back a few term mappings and no new categories, which looks like nothing.
- The ✨ on Uncategorized only takes articles from feeds that give **no** publisher terms;
  most news feeds give terms, so it often has nothing to do.

Users with no categories are served well enough. Users who already have categories need a way
to see what a fresh arrangement would look like and take the parts they like.

## What the user wants (decided)

- The AI proposes **its own full set of categories**, shown **next to the user's own**.
- The user decides **row by row** whether to use the AI's, his own, or both, so the result can be
  a hybrid.
- Picking the AI's category over a paired one of his **renames and reshapes** his category: it
  takes the AI's name and the AI's term mappings, and keeps its identity, so anything set by
  hand on articles stays.
- **Categories only.** Groups stay the user's. A user with no groups gets the AI's groups
  created in one go, with no comparison (there is nothing of his to compare against).

## Goals

- A user with existing categories always sees a meaningful proposal, or a clear statement that
  the AI's set matches his.
- One AI request, with the app's usual estimate, consent and spending limits.
- Every change is visible before Apply, and Apply writes it in one transaction.

## Non-goals

- AI groups for users who already have groups.
- Changing the ✨ on Uncategorized (per-article categories for feeds without terms).
- Deleting any of the user's categories. The AI never removes anything.
- Categorising old articles one by one: terms do that, as today.

## Anti-goals (a failure even if it technically works)

- A run that ends with no visible change and no explanation: the "does nothing" feeling again.
- Losing anything the user did by hand: manual article categories, ignored terms, feed default
  categories, favourites, hidden categories, order.
- A comparison so long or nested that the user cannot scan it.

## Approaches considered

- **A. One request that sees his categories** and returns a proposal already paired with them.
  Cheapest and closest to today's code, but a model shown his list tends to agree with it and
  propose little: the cause of today's complaint. Rejected.
- **B. The AI proposes blind, the app pairs locally. (Picked.)** The AI sees his publisher
  terms (with feed names), a sample of headlines and his group names, never his category
  names. It returns its own categories with the terms that belong in each. The app pairs each
  AI category with one of his by **shared terms**. Pairing is free, explainable ("8 shared
  terms") and correctable.
- **C. Blind proposal, then a second AI request to pair.** Better on name-only matches but costs
  a second request and is harder to explain. B's name fallback covers most of that.

## What is sent (approach B)

One request, built from the user's data:

- **Terms:** up to `MAX_TERMS` (400 today; builder may tune) non-ignored publisher terms,
  mapped *and* unsorted, most frequent first (`BY_ARTICLES`), each with its id, text and feed
  title. Mapped terms are sent without saying where they are mapped.
- **Headlines** *(my call)*: up to 150 recent headlines from feeds that give no terms (title
  only), so the set also covers that news. Skipped when every feed gives terms.
- **Group names** with ids, so each AI category can be filed under one of his groups. When he
  has no groups, the AI proposes groups as well.
- **Not sent:** category names, mappings, article bodies.

The AI returns: categories (temp ref, name, group: `id:<n>`, `new:<n>` only when the user has no
groups, or `""` for Ungrouped), and for each category the term ids that belong in it. A term in
no category is "too vague". Headlines only shape which categories exist; the AI does not
assign articles here. Prompt asks for about 10 to 40 categories, broad enough to scan, named
in the language of the terms. Feed and term text is untrusted data, wrapped as today.

Validation as today: unknown ids dropped, a term in two categories keeps the first, empty or
duplicate names (normalised) merged.

## Pairing (local, after the answer)

For each AI category *A* with terms *T(A)* and each of his categories *U* with currently mapped
terms *M(U)*: overlap = |T(A) ∩ M(U)|.

- Pair greedily by highest overlap, one-to-one, requiring a minimum overlap (builder picks a
  threshold, for example at least 2 shared terms or a third of *T(A)*).
- Fallback: an unpaired AI category whose normalised name equals one of his unpaired categories
  pairs with it.
- The rest: unpaired AI categories are **new**; his unpaired categories are **kept**.
- The user can change any pairing with a dropdown on the row ("Pair with…", including "none").

## The comparison view

Replaces **Suggest categories** on the Organise screen; the same button opens it (label:
**✨ Compare with AI**; builder may adjust). The consent panel is unchanged in shape: what is
sent, the estimate, limits, Send.

```
 ✨ AI suggestions — nothing is saved until you apply
 [Use all AI]  [Keep all mine]                                   12 terms too vague

 Yours                     AI                        Choice
 ───────────────────────   ───────────────────────   ─────────────────────────────
 Environment  (14 terms)   Climate & Energy (11)     ( ) Yours (•) AI ( ) Both
                           8 shared terms · Pair with… ▾
 Tech         (22)         Technology (25)           (•) Yours ( ) AI ( ) Both
 —                         Artificial Intelligence   [✓] Add  → group: Tech & Science ▾
 Kotimaa      (9)          —                         kept
                                                  [Cancel]  [Apply]
```

- One row per pair, per new AI category, and per unpaired category of his.
- Each AI side can be opened to show its terms (and, for a pair, which terms would move in or
  out), using the existing "N terms ›" pattern.
- AI names can be edited in place before applying.
- New AI categories show the group they go to; the user can change it to any of his groups or
  Ungrouped.
- **Defaults** *(my call)*: paired rows default to **Yours**, new AI categories to **Add**. The
  bulk buttons flip all pairs at once. The user starts from "nothing changes except additions".
- **When the AI's set matches his** (every row paired with the same name, nothing new) the view
  says so in one line: "The AI's categories match yours." It never closes silently.
- A user with no categories sees only the AI column, all **Add**, and the AI's groups when he has
  none: this is first-time setup.

The draft is stored in `ai_suggestions` under a new kind (`category_compare`) so closing the app
keeps it. *(My call)* It stores the validated AI answer plus the user's edits (choices, names,
groups, manual pairings), not the computed pairing. Pairing is recomputed when the draft opens,
so it reflects mappings changed meanwhile; a manual pairing is kept while both categories still
exist. An old pending `category_plan` draft is set aside on upgrade (it is a suggestion
nothing depends on). While a draft is open, normal organising waits, as today.

## What Apply does

Per row, in one transaction. "AI's terms" means the terms the AI put in that AI category.

**Where a term may move from (decided by the user):** a term moves into an accepted AI category
only if it is **unsorted**, or its current category is on a row set to **AI** or **Both**. A
category on a **Yours** row, or one of his unpaired (kept) categories, never loses or gains a
mapped term; "Yours" means untouched (it only fills gaps with unsorted terms, below). An
accepted AI category may therefore end up with fewer terms than the AI gave it; the row's term
list shows which of the AI's terms stay where they are and why ("stays in Economy").

- **Yours** on a pair: his category is unchanged. AI's terms that are **unsorted** are mapped to
  his category (filling gaps). Mapped terms stay where they are.
- **AI** on a pair: his category takes the AI's name (if the name is taken by another category,
  his name is kept and the user is told). AI's terms move into it, within the rule above. His
  terms the AI put in another accepted category move there; his terms the AI put nowhere, or in
  a category not accepted, stay. Group, position, favourites, hidden state,
  feed defaults and manual article categories are untouched because the id is unchanged.
- **Both** on a pair: his category is unchanged; the AI's is created as a new category next to
  it (same group). AI's terms move to the new one, within the rule above. Because the row is
  Both, his paired category's own terms may also move to where the AI put them.
- **Add** on a new AI category: created in the chosen group; its terms move in, the same way.
- **Skip**: nothing.
- Unpaired categories of his: untouched.
- **Ignored terms are never touched.** Terms beyond the sent limit are untouched.
- Moving a mapped term sets `settled = 1` as mapping does today.
- **Ungrouped categories of his** *(my call)*: on a pair, an ungrouped category of his takes the
  paired AI category's group (shown on the row and changeable). Grouped ones keep their group.
  This covers a user with categories but no groups: his paired categories land in the AI's new
  groups.
- **Name taken** *(my call)*: for **Both** and **Add**, if the (edited) AI name normalises to an
  existing category's name, the row shows "Same name as your X" and Apply is disabled until
  the user renames it, pairs it with X, or skips it. Nothing is merged silently.
- **Hidden categories** *(my call)*: take part like any other (they hold terms), shown with the
  hidden marker; Apply never unhides them.
- Every referenced term, category and group is re-checked at Apply; anything gone is skipped and
  counted, as today. The summary line says what changed: "Renamed 2, added 5 categories, moved
  41 terms."

## Constraints

- Follows the app's AI rules: local estimate, consent before sending, spending limits, the
  configured provider, usage recorded (operation `categorize`). Never runs on its own.
- Works with Anthropic, OpenAI and Gemini, and ChatGPT sign-in, through the existing `Client`.
- Output size: one category per row plus term ids. Budget the output for `MAX_TERMS` ids;
  a truncated answer is an error that changes nothing, as today.

## Left to the builder

- Pairing threshold, headline sample size, prompt wording, and the effort level.
- Exact widgets for the choice (segmented control vs radio) within the calm style.
- Whether `categorize.rs` is rewritten in place or replaced by a new module, and how much of
  `organise_draft.rs` is reused.
- Tests: pairing (overlap, one-to-one, name fallback), apply (each choice, term moves, ignored
  terms untouched, manual article categories kept, stale ids skipped), parse validation, and the
  "matches yours" case.
