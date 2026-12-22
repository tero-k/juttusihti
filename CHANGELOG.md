# Changelog

All notable changes to Juttusihti are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The release workflow copies the section for a tag into the GitHub Release notes, so add a
`## [X.Y.Z] - YYYY-MM-DD` section before tagging (see [RELEASING.md](RELEASING.md)).

## [Unreleased]

## [0.9.0] - 2026-12-22

Ask your news a question and get an answer from the articles you choose. The relationship map now
shows stories as rows, the timeline shows how much news each category got, and the map shows where
the news happens. Mistral and your own servers join the AI providers.

### Added

- Mistral as an AI provider, with costs at list price and a clear message when a plan's API
  allowance is used up.
- Your own OpenAI-compatible servers (Ollama, llama.cpp, vLLM and others): any number, each with
  an address and optional key, a Test connection button, and $0 cost for home addresses.
- Model lists fetched from the providers (kept for a day, with a Refresh button), replacing the
  fixed lists. Models with an unknown price can be used under a token limit and show their cost
  as unknown.
- The usage report has a server column.
- Fact check on Mistral, with Mistral's web search. Mistral publishes no search price, so the
  cost is an estimate and the panel says so.
- Places on the map: places named by AI can be looked up on Wikidata, after an AI run and
  with a Look up places button. Off until you turn it on (the Map says so, and nothing is
  sent before). Only the place name, the search language and the IDs of the Wikidata items
  found are sent. A built-in country list and places saved on this computer avoid requests;
  saved places unused for 180 days are deleted. Results stay suggestions you can confirm,
  place by hand or clear, and every place says where its coordinates came from. The map
  credits Wikidata.
- News by place: each place is one marker on the map with its number of stories, listed with
  its country so places of the same name can be told apart. Click it to see
  the stories beside the map and why each one is there, or open them in the reading list with
  Show in reading list.
- Ask your own question in AI analysis. AI answers it from the articles you choose and
  nothing else: each point names its articles, and the answer says when they answer the question
  only partly or not at all. It is on a new Answer tab in Check AI findings. Your question is sent
  with each article's source and date.
- Choose the language of written summaries and of answers to your own question: the same as the
  articles, or always English. Set it under Result language on AI setup, which ✨ follows; changing it on
  the AI analysis page does not change AI setup. A question can still ask for another language.
  Runs saved before this go on as they were.
- Help and the guide cover all of this, with new pictures made from demo news.

### Changed

- Custom analysis is now called AI analysis, and its page says who does the work: your AI
  provider, not this computer.
- AI analysis is now one short page with three questions: what you want to get, which
  articles, and how. The number of articles and the cost update as you choose, and one button that
  names the provider sends them; saving a session and approving it are gone. Earlier runs are listed
  below with what they were for, and open in place.
- The relationship map shows stories instead of a web of dots: a row per story, the oldest article
  first, with how the articles are linked and how much later each one came. Long stories fold, the
  same news from three or more sources shares a card, and nothing overlaps. Click a line to see why
  AI linked two articles, and mark it correct or wrong there. People, organisations and places are
  no longer drawn; the page's search finds them.
- A story is made of duplicates, the same event and follow-ups. Looser links, such as "Related", no
  longer join long stories together on the timeline.
- The timeline shows your news by category: groups and their categories as rows, darker squares
  for more news, and the headlines of a clicked square beside the grid. It stays readable with
  many feeds and no longer stops at 2,000 articles. Its label and source lists hold only what has
  news in the period, with counts.
- Review is now called Check AI findings, says what it is for and what each choice changes, and
  is optional. Names have one row each instead of one per article, clickbait and repeats come
  first, and Undo takes back the latest choice.
- The report on names that appear together also counts names nobody has checked, and shows how
  many articles are confirmed.
- AI setup is split into tabs: Default AI and limits, Sign-in and API keys, Your own servers,
  and Fact check settings. On Sign-in and API keys each service folds to one line with its
  status.
- Refreshed the recommended models and prices; OpenAI's Quality model is now `gpt-6.2-sol`.
- Fact check stays limited to models with a known price, and is not available on self-hosted
  servers, which have no web search.
- Building from source now needs Rust 1.89 (was 1.85).

### Security

- Plain `http` is accepted only for home addresses (your network, the computer itself,
  Tailscale); the address is checked again before each run. Server keys are kept per server in
  the system's secret store.

### Fixed

- Hiding a category no longer hides all uncategorized news from the article list as well.
- Picking a label that only AI had suggested no longer empties the timeline.
- AI findings marked wrong can be listed again and changed; they used to disappear for good.
- Articles on a topic opens the articles that fit the topic, on a tab of their own in Check AI
  findings that says how many there are. Before, they came last on the clickbait tab, which did
  not count them.
- Earlier runs lists a run with the number of articles its button said, not all it looked through.
- Articles on a topic: a new topic is sent to the AI. Before, articles checked for one topic
  counted as done for every other topic too.
- Switching off Reuse earlier results really sends the articles again. Before, only the estimate
  changed.
- The estimate for linked stories no longer counts pairs that were already compared.
- ✨ can write a summary or link stories when nothing else is ticked. Before, it said that every
  article was already analyzed. Its button now gives the number of articles sent, also when some
  already have results, and two quick presses start one run.
- A run that stopped at its cost or token limit can go on: Earlier runs shows its limits in boxes
  you can change, and Resume saves them with the run. Before, it stopped again at once. A run that
  an earlier version stopped shows the boxes once it has been resumed and stops there again.
- A model without a known price always needs a token limit, and AI analysis then names only that
  limit. Before, it still showed the cost limit, which could not hold, and with the token limit
  left empty nothing stopped the run.
- A run cut off by closing the app can be resumed. Before, it showed as running for ever.
- Resuming a run that stopped during a long written summary sends only the articles it had not
  finished, and then puts the parts together. Before, the whole summary was made again.
- A stored answer or summary that was damaged no longer stops every resume of its run. It is made
  again from its saved parts.
- A thin bright line no longer shows under the article picture at some window sizes.

### Known issues

- Answers to your own question and the Result language choice are new and have had little testing
  with real providers. Check important points against the articles they name.
- A feed date with a time-zone name outside RFC 822, such as `EET`, is read as UTC. Numeric
  offsets like `+0200` are read correctly.

## [0.8.2] - 2026-12-19

Juttusihti now shows its version and tells you, quietly, when a newer one is out. Search words
become removable chips, the article picture scales with the reading pane, and dependencies are
updated, including fixes for several security advisories.

### Added

- The version is shown under About in Help and at the bottom of Settings.
- A small "Update X.Y.Z available" notice in the top bar when a newer release is published. It
  opens the release notes, its × hides it until the next version, and nothing is downloaded.
  Juttusihti asks GitHub at most once a day; turn it off under Settings → Updates.

### Security

- Updated dependencies within their current versions. This fixes `serde_json` advisories
  RUSTSEC-2026-0649, -0650 and -0659 (including a stack overflow on untrusted JSON) and, in the
  browser helper, `p521` advisory RUSTSEC-2026-0662, and replaces several yanked crate versions.

### Changed

- Search words now show as chips next to the search field. Each Enter adds chips, every chip must
  match, and a chip's × removes it and searches again with the words left. Before, deleting the
  text left the old search applied until Enter was pressed again.
- Dates and times now use `jiff` instead of the unmaintained `chrono` (RUSTSEC-2026-0543). Dates
  are shown as before. `chrono` remains only as an indirect dependency of DuckDB and Servo.
- Updated `rusqlite` to 0.44, which bundles SQLite 3.55.0.
- The full-article helper uses Servo 0.9 (was 0.8). Servo now uses the released `rsa` 0.10.0
  itself, so the helper's patched copies of `rsa` and Servo's WebCrypto were removed. The helper
  needs Rust 1.89, and its SQLite is now 3.55.0, the same as the app's.
- The article picture above the text now scales with the reading pane. Its height follows the
  picture's shape, between 30 % and 45 % of the pane, so a wide window no longer shows only a
  thin band. Tall pictures are cut mostly from the bottom, so faces stay in view.

## [0.8.1] - 2026-11-30

AI suggestions now fit your group limits and lean on the categories you already have, and the
dialog lists only what needs a decision. Category limits have no upper cap.

### Added

- **AI suggestions fit your group limits.** Compare with AI is now told each group's limit and
  your categories, and plans around them. It files its categories into yours whenever one of
  yours is a logical home, whether or not the group has room, and proposes a new category only
  when none fits. To make room for a new one in a full group it proposes merging some of your
  categories in that group, shown under **Make room**, where you can change which categories are
  merged (each with its number of terms), rename the result, or skip it; merges can be undone
  from History. A new group is the last resort. The consent panel now says that your category
  names and group limits are sent; article text never is.
- **Add as new instead of joining.** A category the AI filed into one of yours can be added as a
  new category beside yours instead.

### Changed

- **The AI suggestions dialog lists only what needs a decision.** Categories that join yours, and
  your categories the AI has no match for, are folded into one line each (**Show** lists them).
  When there is nothing to add or merge, a note says so.
- **No upper cap on category limits.** A custom detail level and a group's own limit can now be
  any number from 1 up; the old maximum of 50 is gone.

### Fixed

- The AI suggestions and Simplify dialogs no longer show the result line of an earlier action
  (such as an applied Simplify), which could read as if the AI had merged something.

### Known issues

- A feed date with a time-zone name outside RFC 822, such as `EET`, is read as UTC. Numeric
  offsets like `+0200` are read correctly.

## [0.8.0] - 2026-11-29

Choose exactly how many categories each group holds. Dependencies are up to date, and a secret
store that was not ready at first is found on the next try.

### Added

- **Custom detail level.** Next to Simple, Balanced and Detailed, Custom lets you choose how many
  categories each group holds, from 1 to 50. The control then reads Custom (n).

### Changed

- Dependencies updated, including rusqlite 0.43 and feed-rs 3.1. The secret store now uses
  keyring-core 1 with the Windows and Secret Service stores. Saved API keys are still found under
  the same names, and if the secret store is not ready at first use, the next try finds it.

### Known issues

- A feed date with a time-zone name outside RFC 822, such as `EET`, is read as UTC. Before 0.8.0
  such an entry got no date. Numeric offsets like `+0200` are read correctly.

## [0.7.9] - 2026-11-29

A shorter category list that stays short: choose how detailed it is, let AI propose merges you
review, and undo any merge.

### Added

- **Detail level for categories.** A Simple, Balanced or Detailed control (4, 8 or 12 categories
  per group) on the Categories screen, and Limit for this group… for a number of your own. Each
  heading shows its count, like 6 / 8. A full group takes no more: moving a category into it is
  refused, and ✨ on Uncategorized and Compare with AI no longer go past the limit. Lowering the
  level changes nothing by itself.
- **Simplify.** Simplify…, Simplify all… and Simplify with AI… ask the AI to merge similar
  categories in a group, sending your group names and limits, category names, up to 5 publisher
  terms each, article counts and hidden state, after you consent. A preview shows before and after; tick, rename or take out, and
  nothing is saved until Apply. Merge into one category… does the same without the AI.
- **History and Undo.** Every merge is kept in History (the last 50). Undo restores the categories
  with their favourite, hidden state, terms, article categories and feed defaults, and leaves what
  you changed since as you changed it.

### Changed

- **✨ Compare with AI replaces Suggest categories.** The AI proposes its own set of categories,
  shown next to yours; for each pair you pick Yours, AI or Both, and new categories are added or
  skipped. Choosing AI renames your category and keeps it, so categories you set by hand on
  articles stay. Nothing is saved until Apply.
- **Refreshes no longer create categories.** A publisher category still joins your category of the
  same name at once; the rest wait in Unsorted terms. Many feeds used to produce hundreds of
  categories this way. Categories you already have stay.

### Fixed

- **The Categories screen with many categories.** Every row built its full Move to… list on every
  redraw, so with hundreds of categories the screen took a gigabyte or more and kept growing while
  left open, until the app stopped responding. A row's list is now built only when you open it.
- **Compare with AI and Simplify on Anthropic.** Held to a strict answer format, Claude answered
  these requests with an almost empty set (one category, no terms), while OpenAI gave a full one.
  Claude is now told the format instead, and its answer is checked as before.

### Security

- **Dependency updates.** `url` 2.5.9 (RUSTSEC-2026-0592, stack overflow on nested `blob:` URLs)
  in the app and the full-article helper, and `cookie` 0.18.3 in the helper (RUSTSEC-2026-0594).
  Servo's WebDriver code pins `cookie` 0.16, so the helper builds a copy of 0.16.2 with the same
  fix. Details in [SECURITY.md](https://github.com/tero-k/juttusihti/blob/v0.7.9/SECURITY.md).

## [0.7.8] - 2026-11-16

### Changed

- **Article list starts at the top.** Opening another category, feed or group now shows the
  top of its list, where the newest articles are, instead of keeping the old scroll position.

## [0.7.7] - 2026-11-16

### Fixed

- **Suggest categories with Claude.** Claude's answers could be cut off, so no suggestions came
  back. The app now limits Claude's thinking the same way it already did for OpenAI.

## [0.7.6] - 2026-11-15

### Added

- **Select and copy article text.** Drag across the text, or double- or triple-click to select a
  word or a line, then press Ctrl+C. Ctrl+A selects the whole article, and right-clicking the
  text opens a menu with Copy and Select all. The reader's single-key shortcuts keep working
  while the text is selected.

## [0.7.5] - 2026-11-15

### Added

- Ungrouped in the Categories sidebar folds and unfolds like a group: click its heading.
  Picking an ungrouped category (from Find or Favourites) unfolds it again.

## [0.7.1] - 2026-11-15

### Added

- **Hide a category from your news.** The eye that appears on a category in the sidebar (or
  Hide from feed in its right-click menu) keeps its articles out of All articles, the groups and
  the feeds. The category stays listed, greyed, and clicking it still shows its articles; press
  the eye again to bring them back.

### Changed

- **A tidier categories sidebar.** Categories without any stored article are no longer listed
  (they stay on the Categories screen), and a group with nothing to show is left out.

### Fixed

- **The app icon shows on the Windows taskbar.** The icon is now embedded in the .exe.

## [0.7.0] - 2026-11-15

### Changed

- **Publisher categories are accepted automatically.** A section name a feed gives its articles
  is filed under the category with the same name: at once when you have one, otherwise in a new
  category in Ungrouped once the name is on two articles, so "Kotimaa" from Yle and from
  Ilta-Sanomat land in one category and one-off names (a player, a place) wait under Unsorted
  terms instead of each becoming a category. Terms already waiting in Unsorted are filed the same
  way once, when you update. A term you move to another category, back to Unsorted, or Ignore
  stays that way at later refreshes. A feed with a default category keeps its articles there:
  its publisher categories are not filed automatically while it has one.
- ✨ Suggest categories lets you pick which ungrouped categories it puts into groups: tick them in
  its panel (All and None help with a long list); the others stay in Ungrouped.
- The full-article browser engine is Servo 0.8. Iltalehti, Ilta-Sanomat, Helsingin Sanomat and
  Yle articles were checked against 0.6.0's engine: the text is the same or more complete, and
  Yle articles now get their picture.
- Dependencies were updated, including `async-executor` 1.14.1 (1.14.0 was yanked).

### Upgrading from 0.6

The first start of this version updates your database once:

- Before anything changes, a copy of the database is saved next to it as
  `juttusihti-before-schema-11.db` (Settings shows the folder). 0.6 cannot open the updated
  database; to go back, quit Juttusihti, replace `juttusihti.db` with that copy, and remove
  `juttusihti.db-wal` and `juttusihti.db-shm` if they are there.
- Publisher categories that were waiting under Unsorted terms are filed: under the category with
  the same name when you have one, otherwise in a new category in Ungrouped when the name is on
  at least two articles. The rest keep waiting until a second article has them.
- Terms you had filed or ignored, your groups and categories, labels, and the categories you or
  the AI set on articles do not change. Neither do the terms of feeds with a default category.
- To undo a filing, move the term back to **Unsorted** or **Ignore** it; that choice now stays at
  later refreshes. Delete any new category you do not want on the Categories screen.
- The new categories start in Ungrouped. To have them put into groups, use **✨ Suggest
  categories** and tick the ones you want grouped: the AI files each under one of your groups,
  or proposes a new group when none fits, and you review the result before anything is saved.

### Fixed

- When Juttusihti cannot start (its data folder cannot be created, or its database cannot be
  opened or updated), it now says why in a message box. On Windows it used to just not start.
- ✨ Suggest categories no longer comes back with "The AI suggested no changes" when you have no
  groups yet: a new category that fits no group now goes to Ungrouped instead of being dropped,
  and the review shows it there.
- A typed group or category name is no longer lost when you open another name field: it is
  saved first, on the Categories screen and in the review of suggested categories. The name
  field has a Save button, and creating a group says so.
- ✨ Suggest categories no longer puts nearly every category into one existing group (such as
  "Kotimaa") and then suggests no grouping at all. Your groups are now treated as sections, not
  catch-alls: the AI proposes new sections such as Sport or Culture for the rest, and it is told
  how many categories one group may take.
- On Windows, a window no longer flashes in the top-left corner and takes the focus for a
  moment when a full article is fetched. It came from the graphics setup inside the browser
  engine (surfman), which the engine now builds patched.

### Security

- Both advisories that 0.6.0 listed as not fixable yet are fixed in the full-article browser
  engine. Servo pins the affected versions, so the engine builds patched copies:
  - The SQLite inside the engine is 3.54.1 (CVE-2026-119375, RUSTSEC-2026-0459).
  - Its WebCrypto uses the released, constant-time `rsa` 0.10.0 (Marvin attack,
    RUSTSEC-2023-0071).

  The [dependency audit](https://github.com/tero-k/juttusihti/blob/master/SECURITY.md) lists no
  vulnerabilities, and CI now audits the engine's lock file too.

### Known issues

- ✨ Suggest categories' new grouping, its category picker and its handling of categories that fit
  no group were tried against the real service only with OpenAI. Other providers are covered by
  tests against local fake servers.
- The full-article browser engine's move to Servo 0.8 was checked against news sites on Windows.
  On Linux it is covered by the automated tests only.
- With the feed edit form open in a very small window, the feed list shrinks to a row and a half.

## [0.6.0] - 2026-11-14

### Added

- **Categories**, separate from labels: labels stay as they were (search, analytics, reports, the
  Labels screen); categories are a short list for quickly filtering the news. They start empty.
- **Uncategorized**: a row under "All articles" in the categories sidebar lists the articles that
  are in no category, with a count; its ✨ gives one main category to each of the next 100
  uncategorized articles whose feed gave no categories (or only ignored ones), newest first
  (headlines and descriptions are sent, after you see an estimate). It may create new categories,
  filed under one of your groups (Ungrouped when none fits; it never creates groups), and
  remembers the articles it checked. This is the one exception to "AI results are
  suggestions": the categories are saved directly, without Review.
- **Category in the article view**: a Category row shows the article's category and where it
  came from (from the feed, the default of its feed, from AI, or set by you) and lets you change
  it; Automatic clears your choice. Your choice wins, then publisher categories, then the feed's
  default category, then AI.
- **Categories sidebar**: a sidebar between the rail and the article list picks a group or a
  category, with article counts, your ★ Favourites and a "Find category…" box. Drag rows to
  reorder them; hide it with « or the **c** key and show it again with » or **c**. "Organise…"
  (at the top of the sidebar) opens the Categories screen.
- **Groups and publisher categories**: the Categories screen has groups, **+ New group** and
  **+ New category**, drag or **Move to…** to file a category, and the section names publishers
  give their articles, collected as terms you can file, leave in Unsorted or Ignore. Publisher
  categories are collected from now on; articles fetched earlier get them only if they are
  still in the feed at the next refresh.
- **✨ Suggest categories**: your AI can propose a grouping for your unsorted terms. You see what
  is sent (publisher terms, feed titles, your group and category names; no article text) and an
  estimate first, and the result is an editable draft: nothing is saved until you press Approve.
  Suggestions file categories under your own groups first and propose a new group only when
  nothing fits; terms and articles in any language go to the matching category.
- **Feed default category and feeds in groups**: a feed can have a default category (set in its edit
  form) that files its articles when its terms give none, before AI; a feed can also sit in a
  category group, so all its articles show under that group. The default is set in the feed edit
  form (Organise shows it read-only); the group is set in the feed edit form or in Organise.

### Changed

- New app icon: a news page going through a funnel, with a feed symbol.
- The README is shorter and starts with why Juttusihti exists. The full user guide moved to
  [docs/guide.md](https://github.com/tero-k/juttusihti/blob/master/docs/guide.md) (the same
  guide is in the app under F1) and the development notes to
  [docs/development.md](https://github.com/tero-k/juttusihti/blob/master/docs/development.md).
  The reader and Categories screenshots are new and use made-up demo news.
- The Help screen and README describe labels and categories as separate things.

### Security

- `rustix` was updated to 1.1.6 for RUSTSEC-2026-0486. The dependency audit in
  [SECURITY.md](https://github.com/tero-k/juttusihti/blob/master/SECURITY.md) lists one new
  advisory that cannot be fixed yet: the SQLite bundled inside the full-article browser engine
  (pinned by Servo 0.7) has CVE-2026-119375. It needs crafted database files placed in the
  engine's throwaway profile, which the engine creates for one fetch and then deletes. The app's
  own database uses the fixed SQLite.

### Known issues

- ✨ Suggest categories was tried against the real service only with OpenAI, in its first form.
  Its current two-request form, the ✨ on Uncategorized and other providers are covered by tests
  against local fake servers.
- Publisher categories are collected from now on: articles fetched before this version get them
  only if they are still in the feed at the next refresh.
- With the feed edit form open in a very small window, the feed list shrinks to a row and a half.
- The first start after the update adds new tables to the database. An older Juttusihti version
  cannot open the database after that.

## [0.5.0] - 2026-11-08

### Added

- **Fact check**: when an article seems off, press "Fact check" in the reader (after "Read full
  article") to have your AI check its factual claims. It picks up to 8 claims, searches the web
  with the provider's own search, and looks up Wikipedia and, with an optional key, published
  fact checks. Each claim gets a verdict: Supported, Contradicted, Misleading, Unverified or Not
  checked (limit reached), with a short reason and source links.
- **Verdicts need real evidence**: a verdict must rest on a source actually found during the
  check. The article's own site and copies of the same story do not count, and Wikipedia is
  background only; otherwise the claim stays Unverified.
- **Journalists' guidelines**: the article is also checked against four points of the Finnish
  journalists' guidelines (JSN 15 headline backed by text, 12 source criticism, 21 right to
  reply, 16 hidden advertising).
- **A score you can open**: the result shows as one line above the article, such as "Fact check:
  3 of 5 supported · 1 misleading · 1 unverified"; click it to see each claim. A note under the
  score reminds that the check was made with AI and is a helpful guide, not a guarantee. A red
  "!" in the article list marks articles with contradicted or misleading claims.
- **You stay in control**: nothing is sent until you press `Check with <provider>` in a panel that
  shows the model, what goes where and the cost estimate. Each check has its own limit ($1.00 by
  default, under AI setup → Fact check); claims that no longer fit are marked Not checked. On a
  ChatGPT plan the plan's own limits apply, and all claims are checked at once.
- **AI setup → Fact check**: the limit per check and an optional Google Fact Check Tools API key
  (free from Google Cloud), kept in the system's secret store. If Google rejects the key, the
  result says so.
- Articles in any language can be checked; explanations are in English. How the check works in
  detail is in [docs/fact-check.md](https://github.com/tero-k/juttusihti/blob/master/docs/fact-check.md).

### Changed

- Full-article error messages now speak of the browser engine instead of a "browser helper", and
  a missing engine suggests reinstalling Juttusihti.

### Known issues

- Fact check has been tried against the real service only with OpenAI on a ChatGPT plan. OpenAI
  with an API key, Anthropic and Gemini are covered by tests against local fake servers.
- Fresh news is often Unverified: independent sources may not have reported it yet, and
  published fact checks rarely exist for it.
- A check of 8 claims takes about 20 to 40 seconds, and each claim's call uses roughly 10,000 to
  27,000 input tokens, mostly search results added by the provider.

## [0.4.0] - 2026-11-07

### Added

- **Full articles**: when a feed only gives a teaser, press "Read full article" (or `a`) to read
  the whole story inside Juttusihti. The main picture fades in behind the headline, and the
  article then opens instantly, also offline. Nothing is fetched until you press the button.
- **Private by design**: each fetch uses a hidden Servo browser with a brand-new, empty profile.
  Known trackers and ads are blocked (EasyList and EasyPrivacy), and cookie banners are accepted
  for you, including the free choice of "consent or pay" walls, so you never click one. When the
  text and picture are saved, the whole profile, cookies included, is deleted, so the next visit
  cannot be linked to this one. Block lists and consent rules ship with the app and are never
  downloaded at run time.
- **Paywalls respected**: subscriber-only articles keep only the part the site shows everyone,
  with a note. Hidden and paid parts of a page are never read.
- **Searchable and ready for AI**: fetched text is included in search, and in Custom analysis
  when you choose "Archived article text".
- **Settings → Full articles**: turn picture downloads off for text only, set the cache size
  limit (500 MB by default; the oldest fetched articles fall back to their teaser first, and Saved
  articles are never removed to make room), or clear the cache.
- **Built-in browser engine**: Juttusihti now includes the Servo engine to load article pages.
  It runs in the background only while an article is being fetched, has no window of its own,
  and is installed and updated together with the app (`juttusihti-browser` in the install
  folder; signed on Windows). Building from source needs Rust 1.88 and one extra build command;
  see the [README](https://github.com/tero-k/juttusihti#build-from-source).
- The README and the Help screen (F1) explain full articles step by step, and the README
  screenshots now use made-up demo news.

### Security

- `arrow` updated to 60.1.0 (RUSTSEC-2026-0442). The browser engine's own dependency audit
  is in [SECURITY.md](https://github.com/tero-k/juttusihti/blob/master/SECURITY.md).

### Known issues

- A fetch takes about 5 to 10 seconds. Servo cannot report HTTP errors, so a site that refuses
  the visit shows "Couldn't find the article text on the page."
- Tested against Ilta-Sanomat and Helsingin Sanomat; other sites may lay out their articles in
  ways the extractor misses.
- Full articles on Linux have been checked in CI on Ubuntu 22.04 but not yet on a desktop
  machine. With no GPU, the browser engine needs Mesa's software OpenGL (`libegl-mesa0`,
  `libgl1-mesa-dri`), which the packages depend on.
- The installed app is about 125 MB larger, because it now includes a whole browser engine.

## [0.3.0] - 2026-11-02

### Added

- **Split billing for OpenAI**: "Pay with" has a third choice, ChatGPT plan with API credit for
  the clickbait check. The check goes through the API key and everything else counts against the
  plan, so plan runs can skip rewriting headlines that aren't clickbait. Estimates and run
  results show the API credit separately. If the credit runs out, the run continues on the plan
  without the check. Not yet tried against the real service.

### Fixed

- **"database lock poisoned" errors**: a headline with an `&` followed by text such as `ä` could
  crash the feed reader, and every database action then failed until the app was restarted. That
  headline now reads normally. Feeds are also read before the database is locked, so a feed that
  fails to read affects only itself.
- **Crash details are kept**: the app writes crash messages to `crash.log` in its data folder.

## [0.2.1] - 2026-11-01

### Fixed

- **OpenAI API key without credit**: a run now pauses at once with a message saying the account
  has no credit and where to add it, instead of retrying and failing. Resume it under Custom
  analysis after topping up. The ✨ panel now also shows why a run stopped. Help and the
  README explain the clickbait check, API credit and where to resume a paused run.
- Some messages (the clickbait-check estimate note, the ChatGPT plan estimate warning and the
  clickbait help in AI setup) and the headline rewriting prompt no longer contain long runs of
  spaces.

## [0.2.0] - 2026-11-01

### Changed

- **Clickbait headlines** (OpenAI with an API key): a fast clickbait check on OpenAI's
  Decisions API (`gpt-6-luna`) now rates every headline first, in batches, and only headlines
  rated at least 70% likely clickbait are sent to the rewriting model. Ratings are cached, so a
  new threshold costs nothing, and articles without a description are no longer sent at all.
  If the check fails, headlines go to the rewriting model as before. Turn the check off or
  change its threshold under AI setup.
- AI requests now start as soon as an earlier one returns, instead of in waves of four.

## [0.1.1] - 2026-11-01

### Fixed

- **Windows**: starting Juttusihti no longer opens a terminal window next to the app.

## [0.1.0] - 2026-11-01

The first release: a local-first RSS reader with optional, consent-based AI research tools,
for Windows and Linux.

### Added

- **Reader**: subscribe by site or feed address with feed discovery; RSS 2.0, Atom and JSON
  Feed; folders, feed rename and move; OPML import and export; All, Unread and Saved views;
  scheduled and manual refresh with conditional requests; offline reading; retention
  clean-up that always keeps saved and researched articles.
- **Search**: local SQLite FTS5 full-text search with phrases, `OR`, `NOT`, prefixes,
  `title:`/`author:`/`summary:`/`content:` fields and `NEAR`, with highlighting. A label menu
  next to the search box narrows the list to one confirmed label.
- **Labels**: add labels from the article preview; rename, merge and delete them on the Labels
  screen; accept or reject AI label suggestions one by one or all at once.
- **AI for a list (✨)**: one click runs labels, clickbait headline rewrites, related stories,
  people and places, or a summary on the list you are looking at. A local estimate of
  articles, requests, tokens and cost comes first, and the send button is your consent.
- **Custom analysis**: choose a date range, feeds, folders, labels or a search, the model,
  content depth, tasks and limits; the preview is computed locally and the analysis waits for
  approval before anything is sent.
- **Providers**: OpenAI, Anthropic (Claude) and Gemini with your own API key, kept in the
  system's secret store, or Sign in with ChatGPT to run OpenAI requests on a ChatGPT plan.
  Fast and Quality model defaults and per-run spending limits; runs can be paused, resumed
  and cancelled and never exceed the limits.
- **Clickbait headlines rewritten** from the article text, shown with an AI tag and the
  original underneath; switch back per article or for the whole list.
- **Review**: everything AI produces is a suggestion until you confirm it. Entities,
  relationships, relevance and summaries are reviewed one by one or in bulk, and a later AI
  run never overrides your choice. Hiding irrelevant articles is reversible.
- **Reports** (DuckDB): volume per source, topics, labels, labels by source, co-occurring
  entities, relevance and clickbait trends, story links, and AI usage and cost, over 7 to 365
  days in day, week or month buckets, with CSV export.
- **Timeline, map and relationship map** of stories, events, places, people and
  organisations. OpenStreetMap tiles are opt-in and follow the tile usage policy; without them
  a coordinate grid is shown and nothing is sent.
- **Calm interface**: an icon rail, warm paper colours with amber accents in light and dark
  themes, text scale, Lucide icons, an optional CPU renderer that uses far less memory, and a
  built-in Help screen (**F1**).
- **Keyboard shortcuts**: `j`/`k`, `s`, `m`, `o`, `n`/`p`, `/`, `Ctrl+F`, `Ctrl+R`, `Esc`,
  `F1`.
- **Packages**: a signed per-user Windows installer and portable zip; Linux `.deb`, `.rpm`,
  AppImage and tarball built on GitHub Actions with SHA-256 checksums and build provenance
  attestations.

### Security

- All data stays in one SQLite database on your computer. Nothing is sent to an AI provider or
  a tile server unless you ask.
- Model output is treated as untrusted: schemas are enforced and checked again locally, and
  evidence must appear in the article text.
- The DuckDB instance is locked down (no extensions, files or network) and has no free-form
  SQL entry point. The threat model and dependency audit are in
  [SECURITY.md](https://github.com/tero-k/juttusihti/blob/master/SECURITY.md).

### Known issues

- The AI providers and Sign in with ChatGPT have been tested against local stand-ins of their
  APIs only, not yet against the live services. Please report anything that fails.
- On Linux, the app has been run under WSL (Wayland and X11) but not yet on native GNOME or
  KDE desktops, and the system secret store there is untested.
- Reports use duckdb-rs 1.20000, which bundles a development build of DuckDB 2.0.
- FTS5 has no Finnish stemmer: search inflected words with a prefix, such as
  `työttömyysturva*`.

[Unreleased]: https://github.com/tero-k/juttusihti/compare/v0.9.0...HEAD
[0.9.0]: https://github.com/tero-k/juttusihti/compare/v0.8.2...v0.9.0
[0.8.2]: https://github.com/tero-k/juttusihti/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/tero-k/juttusihti/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/tero-k/juttusihti/compare/v0.7.9...v0.8.0
[0.7.9]: https://github.com/tero-k/juttusihti/compare/v0.7.8...v0.7.9
[0.7.8]: https://github.com/tero-k/juttusihti/compare/v0.7.7...v0.7.8
[0.7.7]: https://github.com/tero-k/juttusihti/compare/v0.7.6...v0.7.7
[0.7.6]: https://github.com/tero-k/juttusihti/compare/v0.7.5...v0.7.6
[0.7.5]: https://github.com/tero-k/juttusihti/compare/v0.7.1...v0.7.5
[0.7.1]: https://github.com/tero-k/juttusihti/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/tero-k/juttusihti/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/tero-k/juttusihti/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/tero-k/juttusihti/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/tero-k/juttusihti/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/tero-k/juttusihti/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/tero-k/juttusihti/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/tero-k/juttusihti/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/tero-k/juttusihti/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/tero-k/juttusihti/releases/tag/v0.1.0
