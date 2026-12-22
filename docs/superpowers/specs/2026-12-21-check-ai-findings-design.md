# Check AI findings: say what it is for, and make it optional

## Intent

The author opened Review and could not tell what it was for; the guess was labels or
categories. The screen never says what confirming does, its name promises all AI suggestions,
and it presents hundreds of rows as work to finish. Most of that work changes nothing.

The screen should say what it is, what each click changes, and that skipping it is fine.

## Goals

- A reader who opens the screen for the first time knows what it holds, why they might use it,
  and that they do not have to.
- Leaving everything unchecked costs nothing: no report is empty because of it.
- One decision per name, not one per article.
- The decisions that change the most come first.
- A wrong click can be undone.

## Non-goals

- Bringing labels, categories or places on the map here. They keep their own screens; this one
  points to them.
- Changing what the AI is asked, what is sent, or what it costs.
- Learning from rejections in later runs.
- Hiding articles without a confirmation from the reader.

## Anti-goals

- Presenting AI output as fact. Unconfirmed findings stay marked everywhere they are used.
- A long explanation nobody reads. Each tab gets one or two sentences.

## Approaches

1. **Explain only.** Rename the screen and describe each tab. Quick; the rows remain.
2. **Make it optional.** Reports use unchecked findings, names are grouped, useful decisions
   come first.
3. **Remove the screen.** Fix mistakes on the map or in the article. Most work, and summaries
   and clickbait would need a new home.

**Picked by the author: 2, with the clearer explanations of 1.**

## Design

### 1. Name and introduction

The rail and the title say **Check AI findings**. The "Review suggestions" button after a run
becomes **Check AI findings** too.

    Check AI findings
    Optional. When you run an analysis, the AI notes who and what your articles mention, which
    stories belong together, and which look like clickbait or repeats. The app uses these notes
    either way. Look here when something seems wrong.

    Labels, categories and map places are checked on their own screens: Labels · Categories · Map

The last line's names are links. With no run yet: "Nothing here yet. Run an analysis and its
findings appear here."

### 2. Tabs

Order: **Clickbait & repeats**, **Names**, **Linked stories**, **Summary**. The screen opens on
the first tab with something unchecked, or on Summary if only that has content. Counts say what
they count: "Names (241)" counts names, not mentions.

| Tab | Text at the top |
|---|---|
| Clickbait & repeats | Mark clickbait, a repeat, or an off-topic or thin article Correct and the reading list can leave it out with "Hide dismissed". Articles judged relevant come last and are never left out. Wrong takes the judgement out of the reports. Articles are never deleted. |
| Names | People, organisations, places and topics the AI found. They are on the relationship map already. Wrong removes the name from those articles, there and in the reports. Pins on the Map are not affected. |
| Linked stories | Articles the AI thinks belong together. They are already joined on the timeline and the relationship map. Wrong separates them; Correct turns the dashed line solid. |
| Summary | Written by the AI from the articles in this run. Nothing to decide; check the cited articles before relying on a point. |

"Clickbait & repeats" lists clickbait, duplicate, unrelated and low-information articles first,
then relevant ones.

### 3. Rows and buttons

**Confirm / Reject** become **Correct / Wrong**; "pending" becomes "not checked".

Names have one row each:

    Venäjä · place · 8 articles   ▸            [Correct] [Wrong]

- The buttons decide every unchecked mention of that name in the chosen run. Mentions already
  decided are not changed.
- ▸ opens the articles, each with its role, quote and own Correct / Wrong, for a name that is
  right in one article and wrong in another.
- Names in the most articles come first, then alphabetically.

Bulk buttons stay, but quieter: **Mark all correct**, **Mark all wrong**.

### 4. Undo

Today "Show decided items" leaves rejected ones out, so a wrong Reject cannot be taken back on
this screen. A group button makes that worse. So:

- After any decision, a line says what happened, with **Undo**: "Venäjä marked wrong in 8
  articles. Undo". Undo restores exactly the items that click changed to what they were before.
  It covers the latest decision only, bulk ones included.
- **Show checked items** also lists the ones marked wrong, where they can be changed.

### 5. Report on names that appear together

It counts unchecked names as well as confirmed ones, never those marked wrong. Each pair says how
much is confirmed: "Venäjä + Ukraina: 5 articles (2 confirmed)". An article counts as confirmed
when both names are confirmed in it. The CSV gets a `confirmed` column. The Reports text that
says only confirmed labels and names are used is corrected; the label reports do not change.

### 6. Help, guide and changelog

`help.rs` and `docs/guide.md` get the new name, what each tab is for, and that checking is
optional. The guide's claim that summaries can be confirmed goes away. Mentions of "Review" that
mean this screen are updated.

## Constraints

- No database schema change. Statuses stay suggested / confirmed / rejected.
- A later AI run still never overrides a decision on a name in an article.
- Lists stay limited in length, but counts, group buttons and bulk buttons cover everything, not
  only the rows shown.

## Tests

- Grouping: one row per name, right counts, group decision skips decided mentions and other runs.
- Undo restores the earlier status of exactly the changed items, for one, group and bulk.
- "Show checked items" includes the ones marked wrong.
- The report counts unchecked names, leaves out wrong ones, and counts confirmed correctly.
- The opening tab is the first with something unchecked.

## My calls (not decided by the author)

- "Correct / Wrong", the tab names and all wording above.
- Undo, and its limit to the latest decision.
- Keeping one run at a time with the existing picker, instead of mixing all runs.

## Left to the builder

- Query shapes, module split and layout details within the app's existing styles.
