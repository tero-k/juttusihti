# Categories: a detail level, and Simplify to stay within it

Date: 2026-11-28. Status: draft for approval.

Builds on `2026-11-13-categories-design.md` and its revisions (groups, categories, publisher
terms, the Organise screen, manual > RSS > AI per article) and on
`2026-11-27-categories-compare-design.md` (Compare with AI). Everything there still holds unless
this document changes it.

This is the first of several projects drawn from a longer "Smart Organization" brief. The rest
(topic chips, periodic maintenance suggestions, learning from corrections, an automatic mode)
are left for later, each its own design.

## Why

The category list feels overwhelming. The user wants it simpler and more intuitive.

What the user's database shows (a copy, 2026-11-28): 148 categories in 13 groups for 297
articles. 94 categories hold one or two articles; 141 hold ten or fewer. Urheilu has 41
categories, Kotimaa 31. Most are one publisher term each: they were created by refreshes, which
until commit `4db47b0` turned a publisher term seen on two articles into a category. That stops
new ones; this design shrinks what is already there and keeps the list small afterwards.

For himself the user wants sport to be just "Sports". But Juttusihti is used by others with
different needs and languages, and each user's categories are their own: a sports fan may want
Jääkiekko and Jalkapallo as separate categories.

## Goals

- Each user chooses how detailed their category list is; the app keeps it within that.
- A group that is too big can be shrunk in a few clicks, with the result visible before it is
  applied, and undone afterwards.
- Works in any language without a language setting.

## Non-goals

- Topics or tag chips inside a category (labels and publisher terms already cover part of
  that; a later design).
- A limit on the number of groups. Groups are few and made by the user.
- Moving categories between groups as part of Simplify; Simplify merges within a group.
- Protected or pinned categories. Every merge is reviewed and undoable, which covers the same
  need for now.
- Running anything on its own: Simplify, like every AI feature, is pressed by the user.
- Changing Compare with AI beyond respecting the limit.

## Anti-goals (a failure even if it technically works)

- Anything the user set by hand is lost: manual article categories, feed default categories,
  favourites, hidden state, ignored terms, term mappings.
- A Simplify that leaves the group as long as before, or longer, without saying why.
- Undo that silently overwrites changes the user made after the simplification.
- A setting the user has to understand before the list gets better.

## Approaches considered

- **A. Extend Compare with AI** with a size limit. Reuses its view and draft, but Compare pairs
  one-to-one and keeps every unpaired category of the user's, so it never shrinks a list;
  making it shrink would rework its core and make its view harder to read. Rejected.
- **B. A new Simplify proposal built for merging. (Picked.)** For one group or all of them, the
  AI is sent the group's category names, a few terms each, article counts and the limit, and
  returns at most that many target categories, each listing the existing categories it absorbs.
  The app validates, shows before and after, applies in one transaction and records undo.
- **C. Merge whole group into one, no AI. (Picked, alongside B.)** One menu item turns all of a
  group's categories into one category named after the group. Free and predictable; exactly
  what the user wants for sport. Shares B's apply and undo.

## The detail level and the limit

- A setting with three values, stored with the existing `settings` table (key
  `category_detail`): **Simple** (4 categories per group), **Balanced** (8, the default),
  **Detailed** (12).
- Shown on the Organise screen header as a small segmented control, "Detail: Simple · Balanced ·
  Detailed", not on the Settings screen *(my call: it belongs where its effect is seen)*.
- A group may have its own limit: **Limit for this group…** in the group's menu, a number from 1
  to 50 or "Use the detail level". Stored as a nullable `category_limit` column on
  `category_groups` (new migration).
- **Ungrouped** is the inbox: **+ New category** creates there (as today) and the user files it.
  *(My call)* The user's own actions are never limited in Ungrouped (creating a category,
  deleting a group, which returns its categories to Ungrouped). Only the AI paths (✨ on
  Uncategorized, Compare) respect a limit there, the same number as the detail level, so the AI
  cannot refill it. Ungrouped shows its count ("23 / 8") and can be simplified like a group, and
  is included in **Simplify all…** when over its limit.
- Each group heading shows its count against its limit, "6 / 8". Over the limit it reads
  "41 / 8" in the app's attention colour, with **Simplify…** next to it.
- Nothing changes on its own when the level is lowered: groups over the new limit show the
  count and Simplify, and the header says "3 groups are over their limit · Simplify all…".
  Existing categories always stay visible and usable.

### Where the limit is enforced (in `juttusihti-core`, not only in prompts)

A category may be added to a group only while the group is under its limit. Every path that
adds one checks it in the store:

- **Moving a category into a group** (drag or Move to…; this is how a new category is filed):
  at the limit it is refused with "Urheilu is full (8 of 8)" and two ways on: **Simplify…** and
  **Raise the limit**. Reordering within a group is unaffected. (The article view's picker and
  the feed form only choose existing categories, so they need no check.)
- **Compare with AI**: every way its Apply puts a category into a group counts: **Add** and
  **Both** rows, and an ungrouped category of the user's that takes its pair's group. The check
  is cumulative in row order: with a group at 6 of 8 and four rows adding to it, the first two
  pass and the last two show "Urheilu is full". Apply waits until each flagged row is skipped,
  sent to another group (or, for the ungrouped pair case, left in Ungrouped), or the limit is
  raised (the same pattern as today's name clash). A group Compare creates for a user with no
  groups starts empty and is checked the same way.
- **✨ on Uncategorized**: the prompt lists which groups are full and says to use an existing
  category there. In the store, a new category the AI names for a full group (or a full
  Ungrouped) is not created; the article gets no AI category and is still marked as checked so
  it is not re-sent. The result line counts them: "12 sorted, 3 left uncategorized (their
  group is full)".
- **Merging and Simplify** only lower counts.

A group already over its limit keeps all its categories; it just cannot grow.

## Simplify (approach B)

### Starting it

- **Simplify…** on an over-limit group's heading and in every group's menu (a user can simplify a
  group that is within its limit too).
- **Simplify all…** on the header when any group is over its limit; it covers the over-limit
  groups only, in one request.
- It opens the app's usual consent panel: what is sent, the estimate, spending limits, Send.
  Never sent without that press.

### What is sent

Per group: its id and name, its limit, and each category's id, name, article count and up to
5 of its most frequent publisher terms (text only). Hidden categories are included and marked.
Not sent: article text, headlines, feed names, other groups' categories. Names and terms are
untrusted data, wrapped in the `<data>` block as the other category prompts do.

### What the AI returns

Per group: a list of targets, each `{name, members: [category ids]}`, at most the group's limit.
The prompt asks for as few, broad categories as a reader of that group would scan, never more
than the limit, named in the language of the existing names, every listed category in exactly
one target. A single-member target means "keep as it is" (possibly renamed).

### Validation (before anything is shown)

- Unknown ids and ids from another group are dropped; a category listed twice stays in its first
  target; a category listed nowhere becomes its own single-member target.
- Empty or blank names fall back to the name of the target's biggest member.
- Two targets whose names normalise the same are joined.
- If there are still more targets than the limit (the AI ignored it, or the step above added
  some), the proposal is still shown, with "6 / 4: still over the limit" on the group. Nothing
  is cut by the app on its own.
- A target name that normalises to the name of a category **outside** its members (category names
  are unique across groups) shows "Same name as your X in Kotimaa"; Apply waits until it is
  renamed or that target is unticked.

### The preview

Replaces the Organise list while open, like Compare does, and is stored as a draft in
`ai_suggestions` (new kind `category_simplify`) so closing the app keeps it.

```
 ✨ Simplify — nothing is saved until you apply

 Urheilu                              41 → 4   (limit 8)
   [✓] Jääkiekko   ← Liiga, NHL, Leijonat, Cale Makar, … 9   ›  32 articles
   [✓] Jalkapallo  ← Veikkausliiga, Valioliiga, … 7          ›  18 articles
   [✓] Urheilu     ← Yleisurheilu, Hiihto, … 22              ›  41 articles
       Formula 1     stays                                       3 articles

 Kotimaa                              31 → 6
   …
                                                  [Cancel]  [Apply]
```

- One line per target; its members open with "›". The target name is editable in place.
- Unticking a target leaves all its members as they are; the group's "41 → n" count updates.
- A member can be taken out of a target (it then stays as it is) *(my call: needed when the AI
  lumps in one category the user wants to keep apart)*.
- Article counts are exact (computed locally at preview time), not estimates.
- A short reason line per group from the AI ("Merged by sport; one-off names joined into their
  sport") *(my call: the schema asks for one optional sentence per group)*.

### What Apply does

In one transaction, per ticked target with two or more members (or a renamed single member):

- The **kept category** is the member whose name normalises to the target name, otherwise the
  member with the most articles. It keeps its id, so its favourite, hidden state, position and
  anything pointing at it stay. It takes the target name.
- Every other member is merged into it exactly as today's `merge_categories`: term mappings,
  manual and AI article choices and feed defaults move over; the member is deleted with its
  favourite.
- Hidden: the kept category stays visible if any member was visible *(my call)*.
- Before Apply, every id in the draft is re-checked against the current database; a category
  gone since is skipped, a category moved to another group since is skipped, and the summary
  counts them. If the kept category itself is gone, the next member by article count is used.
- The change is recorded in history (below) in the same transaction.
- Summary line: "Urheilu 41 → 4, Kotimaa 31 → 6. 62 categories merged; no articles removed.
  Undo is in History."

## Merge whole group into one (approach C)

**Merge into one category…** in the group's menu. A confirmation shows "Merge 41 categories
in Urheilu into one called Urheilu? 112 articles. You can undo this in History." with the name
editable. The kept category is the one named like the group, otherwise the one with the most
articles. Applied by the same code as a Simplify target with every category as members, and
recorded the same way. No AI, no request.

## History and undo

New table `category_history` (migration): `id`, `kind` (`simplify`, `merge_group`, `merge`),
`summary` (the line shown to the user), `snapshot` (JSON), `created_at`, `undone_at`.

**What the snapshot holds**, for each merged-away category: its full row (id, name, group,
position, hidden, created_at), whether it was a favourite and where; the ids of the terms that
pointed at it; the article ids whose manual or AI category was it; the feed ids whose default
was it. For each kept category: its name before.

*(My call)* The existing single **Merge** on the Organise screen is recorded too, since it goes
through the same function. Delete is not (out of scope).

**History** is a section at the bottom of the Organise screen, closed by default, listing the
last 50 entries newest first, each with its summary, date and **Undo**.

**Undo** of an entry, in one transaction:

- Each merged-away category is recreated with its original id, name, group, position and
  hidden state, and its favourite if it had one. If its name is now taken by another category,
  or its group is gone, it is recreated in Ungrouped with its name, or skipped with a note if
  the name is taken; the summary says which.
- A recorded term goes back only if it still points at the kept category. If the user has moved
  it, ignored it or unsorted it since, it stays where they put it.
- The same rule for articles' manual and AI categories and for feed defaults: restored only if
  they still point at the kept category.
- **Later merges are followed** *(my call)*: if the kept category K was itself merged into L
  afterwards (recorded in a later history entry), "points at the kept category" means points
  at L, following the chain to the category that exists now. An undo never restores an empty
  shell just because a later merge happened.
- **Ids** *(my call)*: the tables use `INTEGER PRIMARY KEY` without AUTOINCREMENT, so a deleted
  id can be reused. A merged-away category is recreated with its original id only if that id is
  free; otherwise it gets a new id and undo uses the snapshot's mapping. K is identified by id
  plus `created_at`, so a reused id is never mistaken for it.
- The kept category gets its old name back only if its name is still the one Simplify gave it.
- Terms and articles that arrived after the merge are not touched. Because articles follow
  their terms at query time, new articles under a restored term follow it back automatically;
  terms first filed after the merge stay in the kept category.
- Restoring may put a group over its limit; undo is allowed to do that (it is the user's
  explicit choice), and the group shows "12 / 8" as usual.
- The entry is marked undone and shows "Undone" instead of the button. Undo can be pressed on any
  entry; the rules above make an older one safe even after newer changes. The result line says
  what was restored and what was left as the user changed it: "Restored 38 categories. 2 terms
  stay where you moved them."
- No redo; the user can Simplify again.

## Constraints

- Follows the app's AI rules: local estimate, consent before sending, spending limits, the
  configured provider (Anthropic, OpenAI, Gemini, or ChatGPT sign-in) through the existing
  `Client`, usage recorded under operation `categorize`.
- Output budget sized for the over-limit groups' category counts (148 categories today); a
  truncated or invalid answer is an error that changes nothing.
- While a Simplify or Compare draft is open, normal organising waits, as with Compare today.
  Only one of the two drafts can be open at a time *(my call)*.
- Help (`crates/app/src/help.rs`), `docs/guide.md`, `docs/development.md` and the CHANGELOG are
  updated in the app's existing voice.

## Left to the builder

- Prompt wording, effort level, exact widgets within the calm style, and how much of
  `organise_compare.rs` (consent panel, draft storage, apply-wait handling) is shared.
- Whether the limit check lives in `insert_category` and `move_category` or a helper they call.
- Tests, at least: limit refusal on every creation path (manual, move, Compare row, ✨), over-limit
  groups untouched by lowering the level, Simplify parse and validation (unknown ids, duplicates,
  missing members, over the limit, name clash), Apply (kept category choice, favourites, hidden,
  manual article categories, feed defaults, stale ids), Merge into one, Undo (plain, after the
  user moved a term, after new articles and terms arrived, name taken, group gone), migration
  from schema 13.
