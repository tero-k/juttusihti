# Relationship map: stories in rows

## Intent

The author finds the relationship map sometimes wrong, hard to read because items overlap, and
neither helpful, intuitive nor beautiful. They want it to arrange itself and to show easily how
news articles are linked.

*(My call)* marks what the author did not decide.

What is wrong today, from the code and a copy of the author's database (2026-12-22):

- After opening the map from an article and then choosing a session, the article stays as the
  starting point. The next filter change or reopening draws its map under the session's name.
- With only a session chosen, Hops, Show AI suggestions and Show entities are ignored.
- The layout presses items against its border (43 of 46 in one session), and 31 of those 46 titles
  would overlap once shown.
- Names tie unrelated articles together, such as "Yle" in Yle's own articles. 223 of 264 linked
  names are in one article only.
- The links do not say which article came first.

22 links join 41 of 556 articles into 20 groups: 19 pairs and one of three. There are no events.

## Goals

- See at a glance which articles belong together, in what order, and how they are linked.
- Everything is arranged automatically, and nothing overlaps.
- Stay readable with a lot of news.

## Non-goals

- Changing how the AI finds or judges links, or merging names such as Stubb and Alexander Stubb.
- Naming stories with AI.
- Drawing people, organisations, places or events. *(My call)* Names still work in the search.

## Anti-goals

- A line between two articles that have no link.
- One big topic swallowing many stories.
- Linked articles silently missing.
- The Timeline and this page disagreeing about what a story is.

## Approaches

- **A. Story lines (picked by the author).** A row per story, oldest article on the left. Grows as
  a list. Links between stories need their own line of text.
- **B. One article in the middle.** Good for digging into one article, but needs a starting point,
  and most articles have a single link.
- **C. Tidy web.** Bubbles joined by shared names. Closest to today's map, but many of those links
  mean little, and it gets crowded first.

The author saw mockups of all three, then agreed to A with four rules for a lot of news: recent
first, long stories fold, many sources become one card, and only strong links build a story.

## Design

```
Relationship map
Last 30 days ▾   All categories ▾   All link types ▾   [Find a story, name or source]

Border closure · 14 articles · 16.11.–21.12.
[First report ] ── [ + 10 more ] ── [Court ruling] ── [Border reopens]
[5 sources    ]                     [3 sources   ]    [20.12. · Yle  ]
Related: War in Ukraine · 9 articles ›

Clinic closed · 2 articles · 18.12.–19.12.
[HS visits the clinic] ── Related, 19 h later ── [Patient tells her story]
```

### What a story is

Rejected links never count. AI suggestions and confirmed links count alike.

1. Articles joined by **duplicate**, **same event** or **follow-up** links, directly or through
   others, are one story.
2. The other links (**related**, **citation**, **conflicting claim**) are loose. *(My call for the
   last two.)* Take them in order: confirmed first, then higher confidence, then lower id. A loose
   link between two articles that are both still without a story makes them a story of two.
3. Every loose link left over becomes a "Related" line under the story. It names the other story,
   or the other article when that has no story. So every linked article is on the page, and a chain
   of loose links cannot grow into one story. *(My call)*

The Timeline uses the same definition for "part of a story" and the whole story. Its **Only linked
stories** still counts every linked article. *(My call)*

### Rows

- The most recently updated story is first. Older ones appear while scrolling. An article that has
  only a Related line under a story counts as news of that story, here and in the filters.
- The heading is the story's name, number of articles and dates. The name is the text before " | "
  when at least two of its articles share it ("Karfien pakomatka"), otherwise the first article's
  headline. *(My call)*
- A card shows the time, source and headline, up to three lines, with the whole headline in a
  tooltip. "Fetched" marks a time the feed did not give. Each source keeps one colour within a row;
  the source is always written too. Clicking a card opens the article, and coming back keeps
  the place, filters and open stories.
- A row shows the first card and as many of the latest as fit, with "+ N more" between them.
  Clicking it opens the story, wrapped onto more lines, and **Show less** folds it. The page never
  scrolls sideways.
- Articles from at least three sources that same event or duplicate links join, within 24 hours of
  the first, are one card with the first headline and "5 sources". Clicking it lists them all. Two
  sources stay as two cards, since their headlines are the interesting part. *(My call)*

### Lines

- Between neighbouring cards the line says how much later the next one came, and the type of link
  when those two are linked. If they are not linked directly, it is a thin plain line with only
  the time. Solid is confirmed, dashed is an AI suggestion, as before.
- Order always follows time, whichever way the AI stored a follow-up.
- Clicking a linked line shows why the AI linked them (its quote) with **Correct**, **Wrong** and
  Undo, the same decisions as in Check AI findings. A Related line has the same. The story's other
  links, between cards that are not neighbours, are listed when it is open. *(My call: the author
  said the map is sometimes wrong, so a wrong link can be fixed where it is seen.)*

### Filters

- Period: 7, 30, 90 or 365 days, or all time; 30 days at first. A story shows when its newest
  article is in the period, and always shows whole.
- Category, link type and search show a story when any of its articles or links match. Search
  covers headlines, sources, and names the AI found that are not marked wrong.
- Articles only in hidden categories are left out, as on the Timeline, but still hold their story
  together. A story with fewer than two articles left to show is left out. *(My call)*
- The session list, Hops, Show entities and Show AI suggestions go away.

### Opening from an article

**Connections** on an article clears the filters, chooses all time, scrolls to its story, opens it if the
card is folded away and marks the card. If the article has only a Related line, it goes there. If
it has no links, the page says so above the usual list.

### Empty and failed

- No links at all: says that AI analysis with **Linked stories** finds them, with a button there.
- Nothing matches: says so, with **Show all time** or **Clear filters**.
- A failed load shows the error and keeps what was on the page. A late answer to an older request
  is dropped.

## Constraints

- Windows and Linux, dark and light theme, both renderers. Colours come from `style.rs`.
- Built from stored data only. The page never calls an AI service or the network.
- Loading runs off the interface thread. The benchmark measures it with many links.

## Also changes

- `graph.rs`, `graph_view.rs`, their tests and the graph benchmarks are replaced.
- Texts that mention the map: guide, development notes, Help, AI analysis task descriptions
  ("People and places" no longer feeds this page except its search), Check AI findings, changelog.

## Tests

- Story rules: strong chains join; loose chains do not grow; every linked article is shown;
  rejected links split a story; the same links always give the same stories.
- Timeline and map give the same story for an article.
- Three sources make one card, two do not, and the 24-hour limit holds.
- An unlinked pair of neighbours never gets a link type; a backwards follow-up is in time order.
- Filters, hidden categories, late answers, and opening from linked, loosely linked and unlinked
  articles.
- Pictures of the page with the author's data copy, in both themes, when a test window is fine.

## Left to the builder

Spacing, card width, how many stories load at a time, how the reason for a link opens, and module
layout.
