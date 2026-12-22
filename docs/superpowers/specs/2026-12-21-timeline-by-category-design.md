# Timeline: news by category

## Intent

The author finds the timeline unclear and not very useful, especially with many RSS feeds. They
want to see categories as news is added to them, and to pick from labels that actually have news.

Today each feed is a row, squeezed into one screen without scrolling, and each article is an
unlabelled dot. Rows overlap at around 40 feeds, busy days become blobs, and only the newest 2,000
articles are loaded, so earlier days can look empty. The label filter lists every label but matches
confirmed ones only. In the author's database (2026-12-21) 136 of 201 labels have news and all of
them are AI suggestions, so picking any label empties the timeline.

*(My call)* marks what the author did not decide.

## Goals

- See at a glance which categories got news, and when.
- Stay readable and complete with many feeds, categories and articles.
- Go from a busy square to its headlines, and on to the article, without losing your place.
- Offer only labels that have news in the period shown.

## Non-goals

- Changing how articles get categories or labels, or confirming labels here.
- Showing when an article was *filed* in a category. Squares go by publication time.
- Rows by feed. The source filter covers that.
- Free zooming or drag-to-pan.

## Anti-goals

- News silently missing or cut off.
- Squares too crowded to read, or a grid that jumps when a square is clicked.
- A category's numbers disagreeing with what the reading list shows for it.

## Approaches

- **A. Grid of counts (picked by the author).** Categories are rows, time runs across, darker means
  more news. Works with any number of feeds. Headlines take a click, and linked stories are marked
  in the list instead of drawn as lines.
- **B. Today's dots with categories as rows.** Smallest change and keeps the story lines, but busy
  days stay blobs and articles in several categories repeat.
- **C. Headlines in the grid.** Readable without clicking, but only a few days and rows fit.

For where headlines open, the author saw mockups and picked **beside the grid** over under the
clicked row, which would have moved the rows below.

## Design

```
Timeline  15.12. – 21.12.2026
‹ [Week|Month|Quarter|Year] ›  Today  All labels ▾  All sources ▾  [Search]  ☐ Only linked stories
                 15.  16.  17.  18.  19.  20.  21. │ Politics · 19.12. · 18 articles
All news          9   14   13   20   50   20   19  │ [Show in reading list]
▾ News            4    6    5    9   31   12    8  │ Yle · 21:10 · part of a story, 3 articles
    Politics      1    2    1    4  [18]   5    3  │ Budget talks…
    Crime         3    4    4    5   13    7    5  │ HS · 19:17
▸ Sport           2    1    3    2    9    4    6  │ Minister says…
Uncategorized          1              2            │ …
```

### 1. Rows

- Groups in sidebar order, closed at first. Clicking a group's name opens it to its categories.
  Open groups are remembered for the session. *(My call.)*
- Then **Ungrouped**, which opens to its categories, and **Uncategorized**. An **All news** row at
  the top replaces the bars at the bottom. *(My call.)*
- Only rows with news in the period, under the current filters, are shown. *(My call.)*
- Membership follows the sidebar's rules: an article in several categories counts in each, once in
  its group, and once in All news. A group includes the articles of feeds placed in it. A group
  with news only through its feeds has nothing to open.
- Articles in a hidden category are left out of every row, also when they are in a visible category
  too. The reading list still shows those when you open the visible category, so its number can be
  higher; that is the one accepted difference. *(My call.)*
- The grid scrolls vertically; the date header stays in place.

### 2. Squares

| Period | Squares | Covers *(my call)* |
|---|---|---|
| Week | 7 days | up to and including today |
| Month | 30 days | up to and including today |
| Quarter | 13 weeks, Monday to Sunday | up to the current week |
| Year | 12 calendar months | up to the current month |

- Squares follow the local calendar, including days that are 23 or 25 hours long.
- ‹ and › move by one whole period; Today returns. Month stays the default. *(My call.)*
- An article is placed by publication time, or by fetch time when its feed gave none.
- Colour is amber in five steps on a square-root scale. The darkest step is the largest count of
  any group or category in the period, opened or not, so opening a group never recolours the grid.
  All news has its own scale. *(My call.)*
- The count is written in the square when it fits. Pointing at a square always shows row, date and
  count. Empty squares are blank and do nothing.
- Counts cover every matching article; there is no article limit.

### 3. Headlines beside the grid

- Clicking a square marks it and lists its articles, newest first: feed, time, title. Feeds
  without dates show "no date in feed, time fetched".
- The first 200 are listed. When there are more, the list says "Showing the newest 200 of 412".
  *(My call.)*
- Clicking a headline opens it in the reader. Returning to the timeline shows the same period,
  filters, open groups and square, with fresh counts.
- **Show in reading list** opens every article in the square in the reading list, with a chip such
  as "Politics · 19.12. ✕". It uses the Map's existing fixed-list filter, made general, with the
  same rules (read and unread, other filters cleared). *(My call.)*
- Clicking the square again, or Esc, clears it. Changing a filter or period keeps the square if it
  is still shown and has news, and clears it otherwise. *(My call.)*
- With no square selected, the panel says "Click a square to see its headlines."

### 4. Labels and sources

- The label list holds only labels with news in the period, under the source, search and
  linked-stories filters, with counts: "Talous · 12".
- Suggested and confirmed labels count; rejected ones don't. Filtering follows the same rule, so
  the number in the list is the number of articles you get.
- The source list works the same way. *(My call: same problem with many feeds.)*
- A label or source already picked stays listed at "· 0" if a change leaves it without news, so it
  is clear why the grid is empty.

### 5. Linked stories

- An article is linked when it has a link, not rejected, to any other stored article. Its headline
  says "part of a story, 3 articles". Clicking that lists the whole story in the panel, oldest
  first with "first mention" on the first, whatever the period or filters. "‹ Back" returns to the
  square. *(My call: replaces the lines.)*
- "Only story threads" becomes **Only linked stories** and filters the whole grid.

### 6. Events

- When events are linked to the matching articles, an **Events** row under All news shows ◆ in the
  squares they fall in, with a count when there are several. An event with an end date marks every
  square it covers. Clicking lists the events and their articles. *(My call.)*
- Events with no date, or dated outside the period, are listed in the panel while no square is
  selected, never placed in the grid.

### 7. Empty states and errors

- No news in the period: "No news in this period", with "Clear filters" when a filter is set.
- No categories yet: All news and Uncategorized, with a line pointing to Organise….
- A bad search shows its error and keeps the last grid.
- When requests overlap, only the newest result is shown.

## Constraints

- Windows and Linux, dark and light themes, and the CPU renderer. Colours come from the existing
  data colours, sizes from the style constants.
- Everything is computed locally. Nothing new is sent anywhere, and no database change is expected.
- Speed *(my call)*: on the 1M-article benchmark, Month within 200 ms and Year within 1 s. Record
  the results in BENCHMARKS.md. If a target is missed, report it instead of capping the data.

## Testing

- Core: counts equal the matching list for every kind of row; multi-category and feed-group
  articles; hidden categories; day, week and month edges including clock changes; label and source
  counts, including suggested and rejected; more than 2,000 articles; linked stories reaching
  outside the period; events that span squares or have no date.
- App: selection kept and cleared as above; opening an article and coming back; the reading list
  chip; late results ignored.
- By eye, on a copy of the database: Week, Month, Quarter and Year in both themes, all groups open.

## Documentation

- Guide: rewrite the Timeline entry (it wrongly promises drag to pan and scroll to zoom) and the
  "Linked stories" row, plus the matching text in Check AI findings.
- Help, README if needed, development.md, CHANGELOG and the timeline screenshot (made-up news).

## Left to the builder

- Query and module structure, and whether the grid is drawn on a canvas or built from widgets.
- Exact spacing, column widths and tooltip placement, staying close to the mockup.
