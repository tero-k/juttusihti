# Places on the map: automatic lookup through Wikidata

## Intent

The AI run already finds places in articles (116 in the author's database), but none of them
reach the map: AI places are stored without coordinates and the only way to place one is to
click "Place on map" for each. The map looks empty and broken. The goal is that places found by
the AI run are put on the map automatically, at town level, for users anywhere in the world and
in any feed language.

## Goals

- Places found by an AI run get coordinates without any per-place clicks.
- Works for any country and any article language, not only Finnish feeds.
- Town precision is enough. A district or street ("Helsingin keskusta", "Pohjantie") lands on
  its town; if the town can't be found either, the place stays unplaced.
- Places already in the database (found before this change) get placed too, without rerunning
  the AI.
- The map says plainly how many places are found and how many are on it.

## Non-goals

- Street- or address-level precision.
- Shipping a world gazetteer with the app. The only built-in data is a list of countries.
- Reverse lookups, map search, or autocomplete.

## Anti-goals

- Coordinates made up by the AI. The AI only rewrites the name; the coordinates always come from
  Wikidata or the built-in country list, and the source is recorded.
- Breaking a service's usage rules. OpenStreetMap's Nominatim forbids automatic lookups by apps,
  so it is not used.
- Lookups the user didn't start. Nothing is looked up in the background on its own.
- Turning AI suggestions into confirmed facts. A looked-up place stays an AI suggestion until
  the user confirms it.

## Constraints

- Wikimedia API rules: requests one at a time (never in parallel), a User-Agent naming the app
  and a project contact (the existing `Juttusihti/<version> (https://github.com/tero-k/juttusihti)`
  in `crates/ai/src/sources.rs` qualifies), gzip, batch ids with `|` where the API allows,
  `maxlag` for non-interactive requests, back off on `ratelimited`, cache results.
- Store invariants (`crates/core/src/research.rs`): AI records are `suggested`; coordinates need a
  recorded `coordinate_source`; latitude and longitude are both set or both null.
- The current place prompt asks for "the exact words from the article as evidence", and the place
  `name` is often inflected (for example "Helsingissä"). Evidence checking stays as it is.

## Approaches

- **A. AI normalises the name, Wikidata supplies coordinates (picked).** Wikidata is free, has
  towns worldwide with names in many languages, and its rules clearly allow automatic reads by
  apps. It's a general database rather than a map search, so matching needs care (skip things
  that aren't places, pick the right one of several).
- **B. AI normalises the name, Photon supplies coordinates.** Photon is a map search built for
  this, so matching is simpler, but its rules only say "please be fair, extensive usage will be
  throttled", with no limits and no promise it stays up. Many users × ~100 places a run risks
  being cut off.
- Dropped: Nominatim (rules forbid it); GeoNames web service (10,000 lookups a day shared by
  every user of the app unless each user signs up); paid geocoders with the user's own key (a
  signup step most won't do); a local world list (too big, and a Finland-only list fails users
  elsewhere); coordinates from the AI itself (unverifiable).

The author picked A.

## Design

### 1. The AI writes each place in a lookup-friendly form

In the same extraction call (no extra AI request), each `place` entity gets three more fields:

- `lookup_name`: the place's own name in English or its common local form, base (nominative)
  form, no inflection ("Helsingissä" → "Helsinki").
- `town`: for a place smaller than a town (district, street, building, venue), the town it is
  in; empty otherwise ("Pohjantie" → "Oulu").
- `country`: ISO 3166-1 alpha-2 code of the country the place is in ("FI"); for a country
  itself, its own code.

The extraction also records each article's language (ISO 639-1, as fact check already does), used
as the second search language. The prompt says to leave a field empty rather than guess. `name` and `evidence` stay as they are.
These are stored on the `article_locations` row (new columns in a migration, besides the
existing `country`).

### 2. Built-in country list

A small data file in the app: every country with its ISO code, a centre point, and its names in
many languages. It is generated once from Wikidata (CC0, so no attribution needed) by a script
checked into the repo, and the file itself is checked in. A place whose `lookup_name` or `name`
matches a country name, or whose AI output says it is the country itself, gets the country's
centre with `coordinate_source = 'country-list'`. No network request.

### 3. Wikidata lookup for towns

For each place that isn't a country, the query is `town` if set, otherwise `lookup_name`.

- Search Wikidata (`wbsearchentities`) for the query in English; if nothing qualifies, search
  again in the article's language. Fetch each search's candidates' claims in one batched
  `wbgetentities` call. *(My call: at most four requests per uncached place.)*
- A candidate qualifies only if it has coordinates (P625), it is a town-like place, and, when the
  AI gave a country, its country (P17) is that country.
- "Town-like" means its "instance of" (P31) is in a built-in list of settlement and municipality
  types (subclasses of human settlement, Q486972, and of municipality, Q15284), generated from
  Wikidata by the same script as the country list. No subclass walking at run time. So a
  building, lake or parliament with no `town` from the AI stays unplaced rather than landing
  somewhere that isn't a town. *(My call.)*
- *(Changed 2026-12-21 after the author's test put Ruka in Croatia.)* Only exact names count
  (label or alias), since the search also returns longer ones. Without a country from the AI,
  use the one the name has in other stories, else prefer the news site's own country (from its
  web address), where a town abroad wins only with 10,000 people and ten times the one at home.
  The site's language is the second search language when the article's is unknown.
- Among qualifying candidates, pick the most populous (P1082); a candidate with no population
  ranks after those with one.
- If two or more qualify and none has a population, or the top two are close, take the first
  and set `ambiguous`.
- If none qualifies, the place stays unplaced.
- Coordinates are saved with `coordinate_source = 'wikidata:<QID>'` (for example
  `wikidata:Q1757`), so the map can link to the item and the user can see where it came from.

### 3a. Saved places

Coordinates are stored locally in a saved-places table, keyed by the normalised query and
country. Before any Wikidata request the app checks this table: if the place is already saved,
its stored coordinates are used and nothing is sent. *(Decided by the author.)*

- Each entry holds the query, country, coordinates, source (QID or country list), whether it was
  ambiguous, when it was looked up, and when it was last mentioned (the newest article that used
  it).
- Not-found results are saved too, so a name that Wikidata doesn't have isn't asked again on
  every run; they are retried after 30 days.
- A place the user placed by hand is not copied into saved places: it belongs to that one
  article. *(My call: a hand-placed "Springfield" for one article shouldn't silently move other
  articles' Springfields.)*
- Cleanup: a saved place not mentioned by any article for 180 days is deleted, at app start, in
  the same pass as the existing housekeeping. Coordinates already on article places are not
  touched; the cleanup only bounds the saved-places table. *(Decided by the author; 180 days is my
  call.)*

### 4. When lookups run

Lookups are **off until the user turns them on** (*decided by the author*), with one setting
stored like the map-tiles setting. When it's off, nothing is sent to Wikidata at all and the
lookup step is skipped in AI runs.

- As a step at the end of an AI run that found places, shown in the run's progress ("Looking up
  places on Wikidata · 12 of 40"). The user started the run, so this isn't a background lookup.
- A "Look up places" button on the Map for places that have no coordinates yet. Turning the
  setting on offers to run it right away for the places already found. *(Decided by the
  author.)* It covers places
  from before this change: those have no `lookup_name`, `country` or language, so they're tried
  with their stored `name`, in English only, with no country filter. The most populous
  qualifying town wins, and the place is flagged `ambiguous` when the runner-up is close or a
  population is unknown. *(My call. In the author's database 57 of the 60 distinct
  names are already in base form, like "Oulu" and "Ruotsi", so no extra AI call is needed; the
  country list matches country names in any language, and the rest can be placed by hand.
  Rerunning the AI reuses earlier results, so it does not give old places better names; they are
  looked up by their stored name.)*
- Places the user has placed by hand (`coordinate_source = 'user'`) or rejected are never looked
  up or moved.
- "Clear" on a looked-up place means "this lookup was wrong": the coordinates are removed and
  `coordinate_source` is set to `'cleared'`, so later lookups skip it and it can't come back from
  the cache. The list shows "Not placed (cleared)". Placing it by hand still works. *(My call.)*
- A lookup failure (offline, rate limited after backoff) leaves places unplaced and shows one
  note; it never fails the AI run.

### 5. Map changes

- While lookups are off, the Map screen shows no map and no places list. Instead it shows a
  notice: the map needs place lookups, what that sends (place names, the search language and
  the IDs of found items to Wikidata; the country only chooses which results count), and a "Turn on place lookups" button. *(Decided by the author.)* Hand placement and
  map tiles are not reachable until it's on. Tiles keep their own separate setting once the map is
  shown.
- The AI run's description of what it sends mentions Wikidata only when lookups are on.

- The empty-map message: "116 places found, 0 on the map" on the map itself, with the "Look up
  places" button when some are unplaced.
- The places list note "AI-suggested places have no coordinates…" is replaced by one that says
  looked-up places are suggestions to check.
- The coordinate line shows the source in words: "Wikidata", "Country", or "Placed by you", and
  a Wikidata source opens the item's page.
- Markers keep today's style: suggested places are drawn hollow, confirmed ones filled.

### 5a. Being open about where location data comes from

*(Decided by the author: people should always be able to see what is used for location data.)*
Wikidata is CC0, so no credit is required; it is shown anyway.

- The map's credit strip names every source in use: "Places: Wikidata" (linking to
  wikidata.org) next to the existing OpenStreetMap tile credit, which only shows when tiles are
  on.
- Every place in the list says where its coordinates came from, in words: "Wikidata" (with a
  link to the exact item, so the user can check it), "Country list (from Wikidata)", "Placed by
  you", or "Not found on Wikidata". An ambiguous match says so and names the other candidates
  it could have been, when known.
- The turn-on notice and the help say exactly what is sent (the place name, the search language
  and the IDs of the items the search found; the country is not sent, it only chooses which
  results count; never article text, titles or links), to whom (Wikidata, run by the
  Wikimedia Foundation), when (at the end of an AI run and when "Look up places" is pressed),
  and what is kept locally (saved places, cleaned after 180 days unused).
- The AI run's progress shows the lookup step by name ("Looking up places on Wikidata"), so it's
  never silent.
- The user guide and in-app help get a short "Where map data comes from" section covering all
  three sources: the AI (finds the places and rewrites the names), Wikidata (coordinates, and
  the built-in country list) and OpenStreetMap (map tiles, when turned on).

### 6. Docs

`docs/development.md` (the map section that says there is no geocoder), the user guide and
in-app help are updated to say places are looked up on Wikidata, what is sent (the place name,
the search language and the IDs of found items only), and that results stay suggestions.

## Left to the builder

- The exact table and column names for the new fields and the lookup cache, and the migration
  number.
- How "the top two are close" is measured.
- Where in the code the Wikidata client lives (next to the Wikipedia client in
  `crates/ai/src/sources.rs` is the natural spot).
- Wording of notes and progress lines, within the app's existing style.
- How the country-list generator script is written, and its output format.
