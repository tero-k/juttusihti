# Map: the stories behind a place

## Intent

On the Map, the author wants to check all the news behind a marker or place: which stories
tied the place to it and why, and then read them. Today a click selects one row in the side
list; each row is one article's mention of a place, so a town named in five stories is five
stacked dots and there is no way to see its stories together.

The author asked for both ways of getting at the stories: a list next to the map (A) and the
reading list filtered to that place (B).

## Goals

- One marker per place, not one per article mention.
- Clicking a marker (or a place in the side list) shows that place's stories next to the map,
  newest first, each with the role and the quote that tied it to the place.
- Clicking a story opens it in the reader; going back to the Map shows the same place again.
- A "Show in reading list" button opens the reading list filtered to that place, with a chip
  "Place: Oulu ✕" like the label chip.
- Checking a place stays in one spot: confirm, place, clear, or say a single story was a wrong
  match.

## Non-goals

- Finding stories the AI never analysed for people and places (no text search for the place
  name). The panel says the list covers analysed stories only.
- Places near each other merging into one marker (no clustering by distance).
- Saving the place filter in saved searches.

## Anti-goals

- Losing the map context when checking: the side panel is the default; the reading list is the
  extra button.
- Actions on a place silently changing places the user has already decided (rejected stays
  rejected; hand-placed stays where it was).

## Approaches

- **A. Stories next to the map.** Keeps the map in view and shows why each story is tied to the
  place, which is what checking needs.
- **B. Reading list filtered to the place.** Good for reading many stories in a row; leaves the
  map and doesn't show why each matched.
- **Both (picked by the author).** A is what a click does; B is a button in A's panel.

## Design

### 1. What counts as one place

Location rows (`article_locations`, rejected ones left out, the Map's session choice applied)
are grouped into places:

- Rows with coordinates group by their exact coordinates. All rows looked up to the same
  Wikidata item or country share coordinates, so they become one place. *(My call: simpler and
  source-agnostic; two hand-placed points are separate places, which is right.)*
- Rows without coordinates group by their normalised place name (`normalize_text`), and appear
  only in the side list.
- A place's name is the most common place name among its rows (ties: the first in date order);
  its source is the coordinate source of its rows (shown with the existing labels).
- A place's status for the marker style: filled when every row is confirmed, hollow otherwise
  (today's style, applied per place).

### 2. Markers

One marker per place. When a place has more than one story, the marker's label adds the count:
"Oulu · 5". Clicking a marker selects the place. The marker's colour follows the most common
role among its rows *(my call)*.

### 3. The side panel

With no place selected, the side panel is today's list, but one entry per place (name, story
count, source line) instead of one per mention.

With a place selected, the side panel shows:

```
‹ All places
Oulu · 5 stories · Wikidata ↗                     [Show in reading list]
⚠ Several places have this name. Also possible: …   (only when ambiguous)
[Confirm all] [Place on map] [Clear]
───────────────────────────────────────────────
Kaleva · 18.12.2026 · event location · AI suggestion
Tulva sulki Pohjantien                                   (click opens it)
“Oulussa tulva sulki…”                       [Not this place]
───────────────────────────────────────────────
Yle · 15.12.2026 · mentioned · confirmed
Oulun yliopisto saa uuden…
“Oulun yliopisto”                            [Not this place]
…
Only stories the AI has analysed for people and places are listed.
```

- Stories are newest first: feed name, date, role, status, title, and the evidence quote when
  there is one. Counts and the list are per article: an article with two rows in the same place
  (say, two roles) is one story listing both roles; "Not this place" rejects all of that
  article's rows in the place. *(My call.)*
- Clicking a title opens the article in the reader (the existing `OpenArticle` route). The Map
  keeps the selected place and the view, so going back to the Map shows the same panel.
- "Not this place" rejects that one location row (the existing reject); the story leaves the
  list, and the place's count drops. When the last story goes, the panel returns to all places.
- "Confirm all", "Place on map" and "Clear" act on every row of the place that isn't rejected,
  including rows already confirmed: the click on the place is the user's own decision.
  "Confirm all" only changes suggested rows. "Place on map" then a map click places all of them
  at the clicked point. *(My call: a place is checked once, not once per story.)*
- The selection is the set of location row ids of the place, not its coordinates or name. After
  "Place on map" the panel stays on the same rows at their new point; after "Clear" it returns
  to all places; after "Confirm all" it stays. *(My call.)*
- "‹ All places", Esc, or clicking empty map deselects.

### 4. The reading list filtered to a place

"Show in reading list" switches to the reader showing all articles (read and unread) that have
a non-rejected location row in this place, newest first, with a chip "Place: Oulu ✕" where the
label chip goes. *(My call: other filters — search text, label, category, unread-only — are
cleared when the place filter is set, because the point is to see all of the place's news.)*

- The filter is the set of article ids the panel lists at the moment the button is pressed (so
  it follows the Map's session choice), carried in `SearchQuery` as a new field (serde default
  empty) that `search` turns into `a.id IN (…)`, chunked or inlined so a long list can't hit
  SQLite's parameter limit. It stays fixed while the chip is shown; rows rejected later don't
  change it. It is not saved with saved searches. *(My call.)*
- ✕ removes the chip and returns the list to its unfiltered view.
- The AI popover title includes the place like it does labels ("… at “Oulu”").

### 5. Docs

The guide's and help's Map paragraph say what a click on a place does and that "Show in reading
list" exists.

### 6. No row cap

The Map's location query today stops at 2,000 rows, which would cut a place's story list
short. It is raised to 50,000 *(my call)*, and the side list says when the cap is reached.

## Left to the builder

- Data shape for places (computed in core from `LocationRow`s, or a new query), as long as the
  grouping rules above hold; the extra columns the story list needs (feed name, date) come from
  extending the existing `locations` query.
- How the map hit-test picks between overlapping markers of different places.
- Exact wording of buttons and notes within the app's style.
