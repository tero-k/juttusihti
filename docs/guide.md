# Using Juttusihti

The same guide is built into the app: click **?** at the bottom of the left rail, or press
**F1**.

![The Help screen](screenshots/help.png)

## Getting started

1. Open **News** (the newspaper icon at the top of the left rail).
2. Open the feed menu at the top left of the article list. Paste a site address or a feed URL
   into **Add a site or feed** and press **Add**. Juttusihti finds the site's feeds for you.
3. Coming from another reader? Export OPML there and use **Import OPML** in the feed menu or
   in Settings.

Feeds refresh on a schedule (Settings → Feeds, every 30 minutes by default) and with the
refresh button in the top bar. Everything you fetch stays on this computer and can be read
offline.

## Reading

- The feed menu chooses what the list shows: all news, a folder or a single feed. **All /
  Unread** filters the list.
- Click an article to read it on the right. **Save** keeps it under **Saved** in the rail and
  protects it from the retention clean-up; **Open in browser** opens the original page.
- The **⋯** menu marks the list read, hides articles you have dismissed as irrelevant,
  switches between AI-rewritten and original headlines and, for a single feed, renames it,
  moves it to a folder, sets its default category and category group, or unsubscribes.
- Add labels to an article from its preview. The **Labels** screen renames, merges and deletes
  them. The article's **Category** row shows its category and lets you change it; see
  [Categories](#categories).
- **Read full article** (shortcut **a**) fetches the whole article when the feed only has a
  teaser; see [Full articles](#full-articles).
- **Fact check** has an AI check the article's claims; see [Fact check](#fact-check).

## Categories

The sidebar between the rail and the article list picks a group or a category: All articles, your
★ Favourites, Uncategorized, then the groups and Ungrouped. Feeds you put in a group are listed under it
after its categories, with a feed icon; click one to see that feed's articles. The numbers follow All / Unread
and the feed menu. "Find category…" finds a category, group or feed by name (Esc or ✕ clears it), right-click or the star on hover adds a row
to Favourites, and drag reorders. **«** hides the sidebar and **»** (or **c**) shows it again;
**Organise…** opens the Categories screen.

The sidebar lists only categories that hold at least one stored article (read or unread); a group
shows when it has such a category or a feed. Empty categories are still on the Categories screen,
where you can rename, move or delete them.

To keep a topic out of your news, press the **eye** that appears when you point at a category (or
right-click it and choose **Hide from feed**). Its articles leave All articles, the groups and the
feeds; the category stays in the sidebar, greyed with a crossed-out eye, and clicking it still
lists its articles. Press the eye again (**Show in feed**) to bring them back. An article counts as
in the category it is actually filed under, so one you put in another category by hand still shows.

**Uncategorized** lists the articles in no category; an article that is in a group only through
its feed is still uncategorized. Its ✨ has AI find categories for the next 100 uncategorized
articles whose feed gave no categories (or only ones you ignored) and has no default category: a
small panel shows what is sent (their headlines and descriptions and your group and category
names), the estimate and the per-run limit before anything is sent. The AI gives each article one
main category and may create new ones, filed under one of your groups (Ungrouped when none fits;
it never creates groups, and never a category in a group that is full); the results are saved
directly, without asking you to check them.
Articles it has checked are not sent again, and each press handles the next newest ones.

On the Categories screen, **+ New group** and **+ New category** add them; drag a category onto
a group (or use **Move to…**) to file it. Publisher categories, the section names a feed gives its
articles, are collected as terms and filed under the category with the same name when you have one
("Kotimaa" from two feeds lands in your Kotimaa category). A refresh never creates a category:
the other terms wait under **Unsorted terms** until you file them, or until **✨ Compare with AI**
proposes categories for them. Move a term to another category with **Move to…**, or to
**Unsorted**, or **Ignore** it; your choice stays at later refreshes. Publisher categories are collected from now on; articles fetched earlier get
them only if they are still in the feed at the next refresh.

![The Categories screen at the Simple detail level: News holds 6 of 4 categories and offers Simplify…; a feed in a group and a feed default under Sport](screenshots/categories.png)

**Feed defaults and feeds in groups.** Some feeds send no publisher categories but stay on one
theme. Give such a feed a **default category** in its edit form (**Edit feed**, in the feed menu
or the **⋯** menu): it files the feed's articles whose publisher categories give no category,
old articles too, and those articles are never sent to the ✨. Its publisher categories are not
filed automatically while it has a default (file one by hand if you want it); clearing the default
lets them be filed at the next refresh and brings back any category AI had given its articles. A feed can also sit in one **group**, so all of its articles show
under that group whatever their categories. Pick the group in the edit form, or type a name in
"or new group" to create the group and file the feed in one step. On the Categories screen,
**Add feed…** in a group files a feed there; drag a feed row to another group or to Ungrouped,
or use **Remove from group**. A category lists the feeds it is the default for (**Default for:**).

An article's categories are worked out in this order: the one you set wins; otherwise the
categories its publisher categories are filed under; if none, its feed's default category; if
none, the category AI gave it.

Categories are separate from labels: labels serve search and analytics, categories a quick short
list for filtering. In the article view, the **Category** row shows the article's category and
where it came from (from the feed, the default of its feed, from AI, or set by you); pick another to change it, or
**Automatic** to clear your choice and return to the feed's or the AI's.

**✨ Compare with AI** shows what your AI would make of your feeds' publisher categories next to
your own, so you can take the parts you like.

It first shows what will be sent and an estimate, and sends only when you consent. It sends the
publisher terms with their feed titles, up to 150 headlines from feeds that give no publisher
categories, your group names with their limits, and your category names with the publisher terms
filed under them. It never sends article text.

The AI proposes its own set of categories that fits your group limits, preferring yours, in this
order:

1. Filing its category into one of yours whenever yours is a logical home for it (the same topic,
   or a broader one), whether or not the group has room. These need no decision, so they are
   folded into one line at the bottom ("22 of the AI's categories match yours…"): your category
   takes their new terms. **Show** lists them, each with **Join …** (the default) or **Add as
   new** (a new category beside yours).
2. Only when none of yours fits, a new category in the group where you would look for it.
3. When that new category would overfill the group, merging some of your categories in that group
   to make room. These show at the top under **Make room in …**, each category with its number of
   publisher terms. Remove a category from the merge with its **×** (while three or more are
   left), add another of yours from the same group with **+ add**, change the name if you like,
   and choose **Merge** or **Skip**. Merges go into History, so **Undo** brings the categories
   back.
4. Only last, a new group for it.

Juttusihti pairs the AI's other categories with yours by shared publisher terms (or the same name),
and you can change a pairing with **Pair with…**.

You then see both sides next to each other:

- For each pair, choose **Yours**, **AI** or **Both**.
- For each new AI category, choose **Add** or **Skip**.
- Your categories the AI has no match for are kept; they are folded into one line (**Show**
  lists them).
- When there is nothing to add or merge, a note at the top says so.
- **Use all AI** and **Keep all mine** set every pair at once (**Use all AI** leaves the folded
  rows on **Join …**).
- Your ungrouped categories that pair with one of the AI's go into its group, whichever you
  choose; you can change that on the row.

Choosing **AI** renames and reshapes your category but keeps it the same category, so categories
you set by hand on articles stay. A publisher term only moves out of a category you also handed to
the AI (AI or Both), or if it was unsorted; ignored terms are never touched.

If the AI's set matches yours, it says so. Two new categories, or a new one and one of yours, cannot
share a name: **Apply** waits until you rename, pair or skip. Nothing is saved until you press
**Apply**, and the comparison is still there if you close the app.

With no categories yet, you get the AI's set (and its groups, if you have none) as a first-time
setup. The ✨ on Uncategorized is separate and works as before.

### How many categories a group holds

Each group holds only so many categories, so the list stays short. The **Detail** control at the
top of the Categories screen sets how many: **Simple** 4, **Balanced** 8, **Detailed** 12 or **Custom** for any number you choose. A
group's menu has **Limit for this group…** for a number of its own, or the detail
level again. Each heading shows its count against its limit, like 6 / 8; when it is over, the count
is shown in the attention colour with **Simplify…** next to it (Ungrouped offers **Simplify…**
whenever it holds two or more categories). Lowering the level changes nothing by itself:
categories stay where they are, and the top of the screen offers **Simplify all…**.

A full group takes no more:

- Moving a category into it is refused (**Simplify…** or **Raise the limit** is offered).
- ✨ on Uncategorized does not create categories there.
- **Compare with AI** plans its suggestions to fit, merging your categories to make room where
  needed; if a row would still overfill a group (for example after you skip a merge), **Apply**
  waits until it is skipped or sent elsewhere.

What you do yourself in Ungrouped is never limited, and a category you create starts there.

### Simplify

**Simplify…** (also **Simplify with AI…** in a group's menu, and **Simplify all…**) asks the AI to
merge similar categories. Before anything is sent you see what goes: the names of the categories
in the groups, up to 5 publisher terms each, the article counts and whether each is hidden, and
your group names and limits, never article text, with an estimate. You press **Send** to consent.

The preview shows each group as before → after, and what each new category takes in:

![The Simplify preview: News goes from 6 to 3 categories, Economy takes in Industry, Housing and Energy, Politics and City stay](screenshots/simplify.png)

- Untick a proposed category to leave its categories alone, or rename it.
- Open a proposed category and press **Take out** to keep one of its categories as it is.
- A category that does not change says **stays**.
- A group still over its limit is marked, and a name that clashes with one of your categories
  waits until you change it.

Nothing is saved until you press **Apply**. Only one of Compare and Simplify can be open at a
time. **Merge into one category…** in a group's menu merges all of its categories into one you
name, without the AI.

### History and Undo

Every merge goes into **History** at the bottom of the Categories screen, which keeps the last
50. **Undo** brings the merged categories back with their favourite, hidden state, terms, the
articles you or the AI had put in them and the feeds that had them as default. What you have
changed since stays as you changed it: a term you moved or ignored, an article you gave another
category, or a feed you gave another default is not taken back. If a category's name has been
taken by another one, it is skipped and you are told.

## Full articles

Many feeds give only a headline and a teaser. To read the whole story inside Juttusihti:

1. Open the article in the reader.
2. Press **Read full article** next to **Open in browser**, or press **a**. The button shows
   **Fetching…** for about 5 to 10 seconds.
3. The whole text replaces the teaser and the button says **Fetched**. The main picture is
   shown faded behind the headline. The article now opens instantly, also offline.

Subscriber-only articles keep only the part the site shows everyone, with the note "The rest
of this article is for subscribers." Juttusihti never gets around a paywall. If a fetch does
not work, the reader says why: "Couldn't find the article text on the page." (this is also
what a site that refuses the visit looks like) or "The site took too long to answer." The
teaser and **Open in browser** stay as they were.

Fetched text is included in search, and in **AI analysis** when you choose **Archived
article text** there (**Change** under **3 How?**).

### Privacy

Nothing is fetched until you press the button. Then Juttusihti's built-in browser engine loads
the page in the background, with no window and a brand-new, empty profile, so the site sees a
stranger with no earlier cookies or logins:

- Known trackers and ads are blocked with the EasyList and EasyPrivacy lists, which ship with
  the app; no rules are downloaded at run time.
- Cookie banners are accepted automatically, including the free choice of "consent or pay"
  walls, so you never click one. This is deliberate: the alternative is often a page with no
  text. Because the profile is new, the cookies only live for that one visit.
- When the text and the main picture are saved, the whole profile, cookies, storage and cache
  included, is deleted, so the next visit cannot be linked to this one. If the engine crashes
  or hangs, the profile is still deleted, and any leftovers are cleared when the app starts.
- The site still sees your IP address, as with any visit.
- The text and picture are stored on this computer, apart from the feed. They are never sent
  to an AI provider unless you include the article in an AI run.

### Cache

Settings → **Full articles**:

- **Download pictures**: on by default. Off means text only; the picture is never requested.
- **Cache size limit**: 500 MB by default. When the cache is full, the oldest fetched articles
  fall back to their feed teaser first; they can be fetched again. Saved articles are never
  removed to make room.
- **Clear cache now** removes all fetched text and pictures.

## Fact check

Press **Fact check** in the reader, after **Read full article**, to have an AI check the factual
claims of an article. It needs the full text: until the article is fetched (or the feed gave at
least 300 characters of full content) the button is disabled, and its tooltip says "Load the full
article first". Once there is a result it says **Check again**.

The button only opens a panel with the provider and its Quality model, what will be sent where,
an estimate and the limit for one check. Nothing is sent until you press
`Check with <provider>`:

- the article goes to your AI provider;
- the claims go to [Google Fact Check Tools](https://developers.google.com/fact-check/tools/api),
  only if you added a key;
- searches go to Wikipedia.

The AI picks up to 8 checkable factual claims (opinions are skipped), searches the web with the
provider's own search (up to 3 searches per claim), looks up Wikipedia and, with a key,
published fact checks. Each claim gets a verdict: **Supported**, **Contradicted**,
**Misleading**, **Unverified** or **Not checked (limit reached)**. Sources from the article's own
site or copies of the same story do not count, Wikipedia is only background, and a verdict needs
a real source found during the check, otherwise it becomes Unverified. Published fact checks
show the publisher and the rating as published.

The article is also checked against the Finnish journalists' guidelines
([Journalistin ohjeet](https://jsn.fi/journalistin-ohjeet/)): JSN 15 (the headline is backed by
the text), 12 (source criticism), 21 (right to reply) and 16 (hidden advertising).

The result appears above the article as a score, such as "Fact check: 2 of 8 supported ·
1 contradicted · 5 unverified"; click it to see each claim with its verdict, reason and sources,
and the guideline checks. Under the score a short note reminds that the check was made with AI and
is a helpful guide rather than a guarantee. "Reduced check: web search was not available." means
the model or plan could not search the web. A red **!** in the article list marks articles whose check found
contradicted or misleading claims.

![A fact check result, expanded (fictional example)](screenshots/fact-check.png)

**AI setup → Fact check settings** sets the limit per check ($1.00 by default) and the optional Google
Fact Check Tools API key (free from Google Cloud), kept in the system's secret store. Each claim
sets aside the most it could cost before it starts; if a check reaches the limit, the remaining
claims are marked Not checked, so raise the limit to check more. On a ChatGPT plan the limit does
not apply (a plan check costs no money) and the plan's own usage limits apply instead. Web
searches can run slightly over the limit with OpenAI, Gemini and Mistral. Any article language works;
explanations are in English. Only the latest check per article is kept, and if credit or sign-in
runs out the check stops without replacing an earlier result.

Fact check needs the provider's web search and a model with a known price, so it is not available
on a self-hosted server; the panel says so. If the model you picked has no known price, the check
uses the provider's recommended Quality model instead.

On Mistral, fact check uses Mistral's web search through its Conversations API. Mistral publishes
no price for web search, so its search results (about 6,000 tokens per search) are counted at the
model's input price and the cost shown is an estimate; the panel says so. These requests ask
Mistral not to store the conversation (`store: false`); Mistral's zero data retention option does
not cover the Conversations API.

How the check works in detail (prompts, evidence rules, cost limits, storage and code) is in
[fact-check.md](fact-check.md).

## Searching

Type in the search bar at the top (or press `/`) and press Enter. Search is local full-text search.
Each word you search for becomes a chip next to the search field, and articles must match all of
them. Type more words and press Enter to add chips; click a chip's × to remove it, and the list
updates straight away. A search that uses `OR`, `NOT` or `NEAR` stays one chip so its meaning does
not change. Text in the field does nothing until you press Enter.
The label menu next to it narrows the list to articles with one label (confirmed labels only,
not pending AI suggestions); it works with or without search text, and **Clear** resets both.

| Query | Finds |
| --- | --- |
| `tram strike` | both words (AND is implicit) |
| `"city council"` | the exact phrase |
| `tram OR bus` | either word |
| `-sports` or `NOT sports` | leaves out articles with the word |
| `työttömyysturva*` | prefix; needed for Finnish inflections such as `työttömyysturvaan` |
| `title:sää` | only in the title (also `author:`, `summary:`, `content:`) |
| `NEAR(rail budget, 10)` | words within 10 words of each other; `( )` groups terms |

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| `j` / `↓`, `k` / `↑` | next / previous article |
| `o` / `Enter` | open the article in the browser |
| `a` | read the full article in the reader |
| `s` | save or unsave |
| `m` | mark read or unread |
| `n` / `p` | next / previous page |
| `/` or `Ctrl+F` | search |
| `c` | show or hide the categories sidebar |
| `Ctrl+R` | refresh all feeds |
| `Esc` | close menus and panels |
| `F1` | help |

## AI for a list (✨)

Nothing is sent to an AI provider until you ask.

1. Connect a provider on **AI setup → Sign-in and API keys** (the robot icon): sign in with
   ChatGPT, or add an OpenAI, Anthropic (Claude), Gemini or Mistral API key. Open a service's row
   to see its key box; **How do I get a key?** explains the steps. Keys are stored in the
   system's secret store, never in the database. A server of your own goes on **Your own
   servers** (see below). Set the default provider, Fast/Quality model and per-run spending
   limits on **AI setup → Default AI and limits**, the tab the screen opens on. If the provider
   you pick isn't connected yet, **Connect it** takes you to its row.
2. Press **✨** above the article list. It works on what the list shows: a feed, a folder, a
   view or a search.
3. Pick tasks (clickbait headlines, labels, related stories, people and places, summary), check the
   local estimate of articles, requests, tokens and cost, and press **Send N articles to
   &lt;provider&gt;**. That button is your consent for that run.

A summary is written in the language most of the articles are in, or always in English: choose
under **Result language** on **AI setup → Default AI and limits**.

![The AI panel](screenshots/ai-panel.png)

Results show up in the list while the run goes on. Rewritten headlines carry an AI tag with
the original underneath. Runs can be paused, resumed and cancelled, and never exceed the
spending limits.

**Clickbait check.** With an OpenAI API key, headlines are checked before they are rewritten:
a fast, cheap classifier (OpenAI's Decisions API, `gpt-6-luna`) rates how likely each headline
is clickbait, in batches, and only those at or above the threshold (70% by default) are sent
to the rewriting model. Ratings are cached, so a new threshold costs nothing. Turn the check off
or change the threshold on **AI setup → Default AI and limits**. With any other
provider or your own server, headlines are rewritten in one step without the check.

**Ways to pay with OpenAI.** There are three, under **Pay with** on **AI setup → Default AI and
limits** and under **3 How?** → **Change** in **AI analysis**:

- **My ChatGPT plan**: everything counts against the plan, and headlines are rewritten in one
  step without the check.
- **API key**: everything is billed per token to the API account, including the check.
- **ChatGPT plan, with API credit for the clickbait check**: the check is billed to the API
  account and everything else counts against the plan. This needs both the sign-in and a key.

**API credit.** An API key is billed to the provider account behind it, which needs credit; a
ChatGPT plan is not. If your OpenAI API account runs out of credit, the run pauses at once and
says so instead of retrying. The exception is the split choice above: the plan still pays for
the rewrites, so the run goes on without the check and sends every headline for a rewrite. Add
credit on
[OpenAI's billing page](https://platform.openai.com/settings/organization/billing/), then open the
run under **Earlier runs** in **AI analysis** and press **Resume with OpenAI**. Finished results
are kept and not paid for again, and so are the finished parts of a written summary.

**Mistral.** Add an API key from [console.mistral.ai](https://console.mistral.ai/api-keys). A
Mistral Pro or Team plan includes a monthly API allowance; when it is used up, Mistral refuses
requests (HTTP 402) and the run stops with a message saying so, until next month or until
pay-as-you-go is enabled in the Mistral console. Costs are shown at Mistral's list price, which
is what an API key pays after any allowance.

**Your own servers.** On **AI setup → Your own servers** you can add
any number of named servers, for example a Spark or AMD AI Max machine at home. Any server that
offers an OpenAI-compatible API works; Ollama, llama.cpp server and vLLM are known to work. Give
the server a name and its address (for example `http://192.168.1.50:11434`), add a key if it
wants one, and press **Test connection**, which lists the models it found. Each server can be
made the default with **Use as default**, and removing one that is not in use forgets it quietly.

- **Plain `http` is only accepted for home addresses**: your own network (such as 192.168.x.x),
  the computer itself, and Tailscale (100.64.x.x). For any other address the server must use
  `https`. The address is checked again before each run.
- **Cost.** A server at a home address costs $0. A server at a public address has an unknown
  cost, like any model without a known price.
- Big local models can be slow, so a request may take up to 15 minutes. Requests go one at a time
  by default, and "Waiting for the model to load…" shows while the server loads a model.
- The server's own key is kept in the system's secret store, one per server.
- Changing a server's address fetches its model list again. Results from earlier runs stay with
  the server, even those made at its old address.
- Fact check is not available on a server, because there is no web search (see
  [Fact check](#fact-check)).

![Your own servers on AI setup](screenshots/ai-servers.png)

**Choosing models.** The model pickers on **AI setup → Default AI and limits** and in **AI
analysis** list the models the provider itself reports. The list is fetched when you open AI setup,
or **Change** under **3 How?** in AI analysis, and kept for a day; **Refresh** fetches it again.
With a ChatGPT plan, AI setup asks for the plan's models each time it opens, and AI analysis
only when you press **Load my plan's models**.
Models that do not produce text (embeddings, speech, moderation and so on) are left out, except on
your own servers, which show everything. The list starts with the recommended models, then models
with a known price, then those whose cost is unknown.
Fetching a list sends your API key (or your ChatGPT sign-in) to that provider, even when nothing
else is running; no articles are sent. AI setup asks your default provider and every server you have
saved, AI analysis only the provider or server chosen there.

**Models without a known price.** A model whose price Juttusihti does not know can still be
used, but only with a token limit for the run, since there is no way to turn tokens into money.
In **AI analysis** the cost limit then gives way to the token limit, which cannot be left empty, and
you also tick **I accept running with unknown pricing** above the button.
Its cost shows as unknown in the estimate, in the organise views and in the usage report, which
also has a server column.

![AI setup](screenshots/ai-setup.png)

## AI analysis

**AI analysis** (the chart icon in the left rail) has AI go through many articles at once and
pull out what you need: an overview of last month's news, every article on a topic, or the answer
to a question of your own. You choose the dates and sources. The work is done by your AI provider,
or by a server of your own, not by Juttusihti. For just the list you are reading, **✨** above the
article list is enough.

The page asks three questions. Below them it shows how many articles would be sent and about what
that costs. This is worked out on your computer, again after every change.

![AI analysis, with a question of one's own](screenshots/analysis.png)

**1 What do you want to get?** Tick one or more, or [ask your own question](#ask-your-own-question):

| Result | What it does |
| --- | --- |
| **A written summary** | An overview of the main events, with the articles behind each point |
| **Linked stories** | Joins articles about the same event, on the Timeline and Relationship map |
| **People and places** | Finds who and what is mentioned, for the Map, the reports and searching the Relationship map |
| **Articles on a topic** | You name a topic; AI marks which articles fit it |
| **Label suggestions** | Suggests labels, which you can accept on **Labels** or on the article |
| **Clearer headlines** | Rewrites clickbait headlines; the original stays visible |

With a written summary or a question, **Result language** sets the language of the whole summary and
answer: **Same as the articles**, which is the language most of the articles are in, or
**English**. It starts from your choice on **AI setup → Default AI and limits**, and changing it here
does not change AI setup. Clearer headlines stay in each article's own language.

**2 Which articles?** Pick the last 7 or 30 days, this month or **Other dates**. All sources are
included until you press **Change** and tick folders, feeds or labels. **Only articles containing**
narrows the choice to articles with certain words; it works like the [search bar](#searching).

**3 How?** One line shows the provider, the model, what is sent of each article and the most the
run may cost, or its token limit when the run would reach that first or the model has no known
price. It starts from your choices on
**AI setup**, so you can often leave it as it is. **Change** opens the settings:

- the provider, the model and, with OpenAI, the way to pay;
- what is sent of each article: the headline, the headline and description, or the archived text;
- limits for the run: articles, tokens and cost. A run takes up to 500 articles unless you change it;
  if more match, the newest are used. (✨ has its own number.)
- **Reuse earlier results**: results an article already has from the same model are not asked for
  again. A written summary and your own question still read every chosen article.

### Ask your own question

Open **Ask your own question** in step 1 and type what you want to know, or click an example:

- "How do Yle and Helsingin Sanomat differ in how they cover Russia?"
- "Which companies announced layoffs, and how many?"

A good question names the thing you mean, the period, and what to compare. Then choose articles
that can answer it: to compare two papers, include both in step 2. For detailed questions, choose
**Archived article text** in step 3. It is used for the articles whose text is on your computer.

The AI answers only from the articles you chose, not from the web. Each point names its articles, so
you can open them and check. If the articles answer the question only partly, or not at all, the
answer says so. The answer is in the language chosen under **Result language**, whatever language you ask
in; if the question itself asks for a language ("answer in Swedish"), you get that one. You find the
answer in [Check AI findings](#check-ai-findings), on the **Answer** tab;
**Read the answer** takes you there when the run is done.

![The answer to a question: the arguments for and against, each with its articles](screenshots/answer.png)

### What is sent, and when

Articles are sent only when you press **Send N articles to &lt;provider&gt;**, or **Start** or
**Resume** on an earlier run. That press is your consent, and there is no other step. The line by the
button says what goes: the chosen part of each article; if you ask a question, the question and each
article's source and date; for **Articles on a topic**, your topic; and for **Label suggestions**,
the names of your labels. **Details** shows the whole estimate.

While the run goes on you can **Pause** or **Cancel** it. When it is done, buttons take you to the
results.

### Earlier runs

Your latest runs are listed at the bottom of the page, ✨ runs too. Click one to see what it sent,
what it used and why it stopped, and to open its findings.

A run that is paused, failed or was cut off by closing the app has a **Resume with
&lt;provider&gt;** button. Finished results are kept and not paid for again, and so are the finished
parts of a written summary and of an answer to your question. If one of the run's articles has been
deleted since, only its part and those of articles stored before it are made again. A run you
cancelled cannot be resumed. Requests that were on their way when the app was closed are not
counted, so each time that happens a resumed run can go over its limits by what they cost.

What a run has already used still counts towards its own limits. A run that stopped at its token or
cost limit shows both there, in boxes you can change, and says how much it needs at least.
**Resume with &lt;provider&gt;** works once the limits leave room, and saves them with the run. The app
never raises a limit by itself. If the model's price is not known, a cost limit could not stop the
run, so there is only the token box and it cannot be left empty; a run saved without a token limit
asks for one. Some runs were sent with a cost limit, and the price is not known now. A ✨ run with a
token limit goes on under that limit alone, and its cost limit no longer holds; the run says so. Any
other, and a ✨ run sent with version 0.8.2 or earlier, cannot go on: send a new one instead.

A run that an earlier version of the app stopped at a limit has no boxes at first: press **Resume
with &lt;provider&gt;** once, and they show if it stops there again.

## Check AI findings

This screen is optional. When you run an analysis, the AI notes who and what your articles
mention, which stories belong together, and which look like clickbait or repeats. The app uses
these notes either way. Look here when something seems wrong.

| Tab | What it holds | **Correct** | **Wrong** |
| --- | --- | --- | --- |
| **Clickbait & repeats** | Articles that look like clickbait, repeats, off topic or thin | The reading list can leave the article out with **Hide dismissed** | Takes the judgement out of the reports |
| **On topic** | The articles that fit the topic you named, relevant ones first, then possibly relevant; only for runs that looked for **Articles on a topic** | Hides nothing from the reading list | Takes the judgement out of the reports |
| **Names** | People, organisations, places and topics, one row per name | Counted as confirmed in the reports | Removes the name from those articles in the reports and in the relationship map's search, but not a pin on the Map |
| **Linked stories** | Articles that belong together; you can change the type of a link | The dashed line on the relationship map turns solid | Takes them out of the story on the timeline and separates them on the relationship map |
| **Answer** | The AI's answer to your own question, with the articles behind each point; only for runs that have one | Nothing to decide | |
| **Summary** | The AI's overview of the run | Nothing to decide | |

![Check AI findings: linked stories, each with Correct and Wrong](screenshots/findings.png)

- Click a name to see its articles and decide them one by one.
- **Undo** at the bottom takes back your latest choice, also after **Mark all correct** or
  **Mark all wrong**.
- **Show checked items** lists what you have already decided, where you can change it.

Labels are checked on **Labels** or on the article, categories on **Categories** and places on
the **Map**. AI never overrides a choice you have made. The ✨ on Uncategorized saves the
categories it finds directly.

## Reports

Charts of your news: volume per source, topics, labels, names that appear together,
relevance and clickbait trends, and AI usage and cost. Choose 7, 30, 90 or 365 days and day,
week or month buckets, and export any report as CSV.

![Reports](screenshots/reports.png)

## Timeline, map and relationship map

- **Timeline** shows how much news each category got, and when. Darker squares have more news.
  - Rows are your groups, in the sidebar's order; click a group to open its categories. Only rows
    with news in the period are shown. An article in several categories counts in each of them,
    but once in its group and once in **All news**.
  - A square is a day in **Week** and **Month**, a week in **Quarter** and a month in **Year**.
    **‹** and **›** move one period, **Today** returns.
  - Click a square to list its headlines beside the grid, the newest 200, and click a headline to
    read it. **Show in reading list** opens all of the square's articles, with a chip such as
    "Politics · 19.12."; its ✕ shows everything again. Click the square again or press Esc to
    clear it.
  - "part of a story, 3 articles" marks linked articles; click it to see the whole story from its
    first mention. **Only linked stories** counts only those.
  - The label and source lists hold only those with news in the period, with the number of
    articles. Labels suggested by AI count too, unless you marked them wrong.
  - Events with a known date get their own row (◆). Events without a date in the period are listed
    beside the grid when no square is selected.
  - Articles are placed by publication time, or by the time they were fetched when the feed gives
    no date. Articles in a hidden category are left out, also when they are in another category
    too, so a category can show fewer articles here than in the reading list. Articles that
    **Hide dismissed** leaves out of the reading list still count here.
- **Map** shows places from articles. Map tiles stay off until you turn them on, because the
  area you view is then sent to the tile server; without them a coordinate grid is shown.
  Places named by AI have no coordinates of their own, so Juttusihti can look them up; see
  below. Each place is one marker, with its number of stories ("Oulu · 5"). Click a marker, or a
  place in the list, to see its stories beside the map, newest first, with why each one is
  there and the quote it came from. Click a title to read the story; **Not this place** drops a
  wrong match. **Confirm all**, **Place on map** and **Clear** act on the whole place.
  **Show in reading list** opens the stories in the reading list with a "Place: Oulu ✕" chip.
  Only stories the AI has analysed for people and places are listed. Esc, **‹ All places** or a
  click on empty map goes back to all places.
- **Relationship map** shows which articles belong together. Each story is a row, the oldest
  article first, and the last updated story is on top.
  - The line between two cards says how they are linked and how much later the next one came. Solid
    lines are confirmed, dashed lines are AI suggestions. A thin line only shows the time: those two
    are not linked directly.
  - Click a line, or **Why?**, to see the AI's reason and mark the link **Correct** or **Wrong**.
    **Undo** takes it back.
  - Duplicates, the same event and follow-ups build a story. The Timeline follows the same rule.
    Looser links (related, citation, conflicting claim) join two articles that have no other story;
    the rest are lines under the story, such as "Related: War in Ukraine · 9 articles". Click one to
    go there.
  - A long story folds its middle. **+ N more** or **Show all** opens it.
  - When at least three sources tell the same news within a day, they share one card, such as
    "5 sources". Click it to see them all.
  - Choose the period, category or type of link, or search for a headline, a source or a name. A
    story that matches is always shown whole.
  - **Connections** on an article opens the page at its story.
  - Only articles that AI analysis has linked are here, with **Linked stories** on. Articles in a
    hidden category are left out.

![Timeline: news by category and day, with the headlines of one square](screenshots/timeline.png)
![Map: one marker per place, and the stories behind one of them](screenshots/map.png)
![Relationship map: a story from its first article to the latest, with the reason for a link](screenshots/relationship-map.png)

### Where map data comes from

- **The AI** finds the places when you run an analysis with **People & places** on. It reads
  the articles you chose and notes, for each place, the words that name it, whether the story
  happened there or only mentions it, and the country when it can tell. It also rewrites the
  names to their base form. It never gives coordinates. Articles you have not analysed are not
  on the map. The Map says this too, behind the "?" at the top.
- **Wikidata** (run by the Wikimedia Foundation) gives coordinates, and a built-in country
  list made from Wikidata needs no request at all. Place lookups are off until you turn them
  on: until then the Map shows only a notice with **Turn on place lookups**, and nothing is
  sent. Once on, the **Look up places on Wikidata** checkbox on the Map turns them off again.
- **OpenStreetMap** gives the map tiles, only when you turn them on.

With lookups on, places without coordinates are looked up after an AI run that finished and
included People & places, and when you press **Look up places** on the Map. Right after you
turn lookups on, that button reads **Look up the places already found**, so places found
earlier are placed too. The country list and places saved on this computer are tried first;
Wikidata is asked only for the rest, one request at a time. What is sent is the place name and
the language to search in, and in a second request the IDs of the Wikidata items that search
found. Article text, titles and links are never sent. Pause or Cancel stops a lookup after an
AI run.

Only towns, villages and municipalities with exactly that name count, and the most populous
one in the country the AI gave wins. When the AI gave no country, the one this name has in
other stories is used. Failing that, the news site's own country comes first (Finland for
yle.fi), and a town abroad is used only when it is well known. Each place shows its country
("Ruka, Finland"). If several are close, or the population is unknown, the place is flagged
"Several places have this name". Results are AI suggestions: confirm them, place them by
hand, or clear them. A cleared place stays cleared, and a place you placed by hand is never
moved.

Found places are saved on this computer so the same name is not asked twice. Places not
mentioned for 180 days are deleted, and names not found on Wikidata are tried again after 30
days. Each place says where its coordinates came from: **Wikidata** (with a link to the
item), **Country list (from Wikidata)**, **Placed by you**, **Not found on Wikidata**,
**Not placed (cleared)** or **Not placed**. The map's credit strip always shows
"Places: Wikidata".

## Settings and your data

Settings sets how long articles are kept (saved and researched articles are always kept), the
refresh interval, dark or light theme, the CPU renderer (far less memory), full-article
pictures and cache size (see [Full articles](#full-articles)), whether to check for new
versions, and the map tile server and its cache.

### Version and updates

The version you run is shown under **About** in Help and at the bottom of Settings. Once a day
Juttusihti asks GitHub for the newest published release. When it is newer, a small
"Update X.Y.Z available" notice appears in the top bar: click it to open the release notes and
downloads, or press its ✕ to hide it until the next version. Nothing is downloaded or installed
for you; on Linux, packages from a repository update with your package manager as usual.

The check sends one request to GitHub, which sees your IP address; nothing else is sent, and a
failed check is silently tried again later. Turn it off with **Check for new versions** under
Settings → Updates.

![Settings](screenshots/settings.png)

All data is in one SQLite database on this computer; its path is shown at the bottom of
Settings. Set `JUTTUSIHTI_DATA_DIR` to keep it somewhere else. Before an update changes the
database, a copy of it is saved next to it as `juttusihti-before-schema-N.db`; an older version
of Juttusihti can open that copy, but not the updated database.
