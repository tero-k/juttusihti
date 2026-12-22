//! The Help screen: how to use each part of the app, search syntax and keyboard shortcuts.

use iced::widget::{column, container, row, scrollable, text};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::style::{self, SIZE_BODY, SPACE};

/// Keyboard shortcuts in the reader, as (keys, action).
const SHORTCUTS: [(&str, &str); 12] = [
    ("j / ↓", "Next article"),
    ("k / ↑", "Previous article"),
    ("o / Enter", "Open the article in the browser"),
    ("a", "Read the full article in the reader"),
    ("s", "Save or unsave the article"),
    ("m", "Mark the article read or unread"),
    ("n / p", "Next or previous page of the list"),
    ("/ or Ctrl+F", "Search"),
    ("c", "Show or hide the categories sidebar"),
    ("Ctrl+R", "Refresh all feeds"),
    ("Esc", "Close menus and panels"),
    ("F1", "This help"),
];

/// Search syntax, as (example, meaning).
const SEARCH: [(&str, &str); 7] = [
    ("tram strike", "Both words (AND is implicit)"),
    ("\"city council\"", "The exact phrase"),
    ("tram OR bus", "Either word"),
    ("-sports, NOT sports", "Leave out articles with the word"),
    ("työttömyysturva*", "Prefix: also matches inflected forms such as työttömyysturvaan"),
    ("title:sää", "Only in the title (also author:, summary:, content:)"),
    ("NEAR(rail budget, 10)", "Words within 10 words of each other; ( ) groups terms"),
];

/// Sections of the guide, as (heading, paragraphs).
const SECTIONS: [(&str, &[&str]); 12] = [
    (
        "Getting started",
        &[
            "Open News in the left rail, then the feed menu at the top of the article list. Paste a site address or a feed URL into \"Add a site or feed\" and press Add: Juttusihti finds the site's feeds for you.",
            "Already use another reader? Export OPML there and use Import OPML in the feed menu or in Settings.",
            "Feeds refresh on a schedule (Settings → Feeds) and with the refresh button in the top bar. Everything you fetch stays on this computer and can be read offline.",
        ],
    ),
    (
        "Reading",
        &[
            "The feed menu chooses what the list shows: all news, a folder or one feed. All / Unread filters the list. Click an article to read it on the right; the star saves it to Saved in the rail.",
            "The ⋯ menu marks the whole list read, hides articles you have dismissed as irrelevant, switches between AI and original headlines and, for one feed, edits (rename, move to a folder, set its default category and category group) or unsubscribes it.",
            "Labels can be added to an article from its preview. The Labels screen renames, merges and deletes them. The article's Category row shows its category and lets you change it; see Categories below.",
            "When a feed only gives a teaser, \"Read full article\" (or press a) loads the whole article; see Full articles below.",
            "The label menu next to the search box shows only articles with that label (labels you added or accepted, not pending AI suggestions). It combines with the search, the feed menu and All / Unread; Clear removes both the search and the label.",
            "The categories sidebar between the rail and the list picks a group or a category: All articles, Uncategorized, your ★ Favourites, then the groups (click the arrow to fold one) and Ungrouped. Feeds you put in a group are listed under it after its categories, with a feed icon; click one to see that feed's articles. Uncategorized lists the articles in no category (an article that is in a group only through its feed is still uncategorized); its ✨ has AI find categories for the next 100 uncategorized articles whose feed gave no categories and has no default category (articles with unsorted publisher categories wait until you map them; feeds that only give ignored ones count as giving none). You see what is sent and an estimate first; the AI gives each article one main category, may create new ones, filed under one of your groups (Ungrouped when none fits; it never creates groups), and saves the result directly, without asking you to check them; articles it has checked are not sent again. Each press handles the next articles. The numbers count articles and follow All / Unread and the feed menu. \"Find category…\" finds a category, group or feed by name; Esc or ✕ shows the whole list again. Only categories that hold stored articles (read or unread) are listed; empty ones stay on the Categories screen. Press the eye that appears on hover over a category (or right-click it, Hide from feed) to keep its articles out of All articles, the groups and the feeds; the category stays listed, greyed with a crossed-out eye, and clicking it still shows its articles. Press the eye again to show them. Right-click a row, or press the star that appears on hover, to add it to or remove it from Favourites; drag rows to reorder them. « hides the sidebar and » (or c) shows it again; the pick stays applied. Organise…, at the top of the sidebar, opens the Categories screen. Clear removes the search but keeps the category.",
        ],
    ),
    (
        "Categories",
        &[
            "Categories are a short list for quickly filtering the news; they are separate from labels, which serve search and analytics. Groups gather categories (for example Politics and Sport under News). The Categories screen in the left rail (also opened by Organise…) lists them. + New group and + New category add them; drag a category onto a group, or use Move to…, to file it, and drag to reorder. Rename, merge and delete are on the same screen. Deleting a category returns its terms to Unsorted.",
            "Publisher categories are the section names a feed gives its articles. Juttusihti collects them as terms and files them under the category with the same name when you have one, so \"Kotimaa\" from two feeds lands in your Kotimaa category. A refresh never creates a category: the other terms wait in Unsorted terms until you file them, or until ✨ Compare with AI proposes categories for them. The screen shows each term under its category. Move a term into another category with Move to… and it files that publisher's articles there; move it to Unsorted or Ignore it (under Ignored, so it is skipped) and it stays that way at later refreshes. Publisher categories are collected from now on; articles fetched earlier get them only if they are still in the feed at the next refresh.",
            "✨ Compare with AI shows what your AI would make of your feeds' publisher categories next to your own, so you can take the parts you like. Before anything is sent you see what goes: the publisher terms with their feed titles, up to 150 headlines from feeds that give no publisher categories, your group names with their limits, and your category names with the publisher terms filed under them, with an estimate; never article text. You press the button to consent. The AI proposes its own set of categories that fits your group limits, preferring yours. Whenever one of yours is a logical home for one of its categories (the same topic, or a broader one), it files it there, room or not. Those need no decision, so they are folded into one line at the bottom (your category takes their new terms); Show lists them, each with Join … or Add as new (a new category beside yours). Only when none of yours fits does it propose a new category, and when that would overfill a group it proposes merging some of your categories in that group (shown at the top under Make room, each member with its number of publisher terms; remove a member with its ×, add another of your categories in that group with + add, change the name, and choose Merge or Skip; merges go into History and can be undone), and only last a new group. Juttusihti pairs the AI's other categories with yours by shared publisher terms (or the same name); change a pairing with Pair with…. The result is a side-by-side view: for each pair choose Yours, AI or Both, and for each new AI category Add or Skip. Your categories the AI has no match for are kept, folded into one line (Show lists them). When there is nothing to add or merge, a note at the top says so. Use all AI and Keep all mine set every pair at once. Your ungrouped categories that pair with one of the AI's go into its group, whichever you choose; you can change that on the row. Choosing AI renames and reshapes your category but keeps it the same category, so categories you set by hand on articles stay. A publisher term only moves out of a category you also handed to the AI (AI or Both), or if it was unsorted; ignored terms are never touched. If the AI's set matches yours, it says so. Two new categories, or a new one and one of yours, cannot share a name: Apply waits until you rename, pair or skip. Nothing is saved until you press Apply, and the comparison is still there if you close the app. With no categories yet you get the AI's set (and its groups, if you have none) as a first-time setup. The ✨ on Uncategorized is separate and works as described above.",
            "Each group holds only so many categories, so the list stays short. The Detail control at the top of the Categories screen sets how many: Simple 4, Balanced 8, Detailed 12, or Custom for any number you choose. A group's menu has Limit for this group… for a number of its own, or the detail level again. Each heading shows its count against its limit, like 6 / 8, and when it is over, the count is shown in the attention colour with Simplify… next to it (Ungrouped offers Simplify… whenever it holds two or more categories). Lowering the level changes nothing by itself: categories stay where they are, and the top of the screen offers Simplify all…. A full group takes no more: moving a category into it is refused (Simplify… or Raise the limit is offered), ✨ on Uncategorized does not create categories there, and Compare with AI plans to fit, but if a row would still overfill a group (for example after you skip a merge), Apply waits until it is skipped or sent elsewhere. What you do yourself in Ungrouped is never limited, and a category you create starts there. Simplify… (also Simplify with AI… in a group's menu, and Simplify all…) asks the AI to merge similar categories. Before anything is sent you see what goes: your group names and limits, and the names of the categories in the groups with up to 5 publisher terms each, the article counts and whether each is hidden, never article text, with an estimate; you press Send to consent. The preview shows each group as before → after, and what each new category takes in. Untick a proposed category to leave its categories alone, rename it, or open it and Take out a category to keep that one as it is; a category that does not change says stays. A group still over its limit is marked, and a name that clashes with one of your categories waits until you change it. Nothing is saved until you press Apply. Only one of Compare and Simplify can be open at a time. Merge into one category… in a group's menu merges all of its categories into one you name, without the AI. Every merge goes into History at the bottom of the screen, which keeps the last 50. Undo brings the merged categories back with their favourite, hidden state, terms, the articles you or the AI had put in them and the feeds that had them as default. What you have changed since stays as you changed it: a term you moved or ignored, an article you gave another category, or a feed you gave another default is not taken back. If a category's name has been taken by another one, it is skipped and you are told.",
            "A feed can have a default category, for feeds that send no publisher categories but stay on one theme. Set it in the feed's edit form (Edit feed, in the feed menu or the ⋯ menu): it files the feed's articles whose publisher categories give no category, old articles too, and those articles are never sent to the ✨. Its publisher categories are not filed automatically while it has a default; clearing the default lets them be filed at the next refresh. Clearing the default brings back any category AI had given them. A feed can also sit in one group, so all of its articles show under that group whatever their categories. Pick the group in the feed's edit form, or type a name in \"or new group\" to create the group and file the feed in one step; on the Categories screen use Add feed… in a group, drag a feed row to another group or to Ungrouped, or use Remove from group. A category shows which feeds it is the default for (Default for: …).",
            "In the article view, the Category row shows the article's category and where it came from: from the feed, the default of its feed, from AI, or set by you. Pick another category to change it; the article then has exactly that one category. Choose Automatic to clear your choice and return to the feed's or the AI's.",
        ],
    ),
    (
        "Full articles",
        &[
            "Many feeds give only a headline and a teaser. Open the article and press \"Read full article\" next to \"Open in browser\", or press a. The button shows \"Fetching…\" for about 5 to 10 seconds, then the whole text replaces the teaser and the button says \"Fetched\". The main picture is shown faded behind the headline. A fetched article opens instantly and offline after that.",
            "Nothing is fetched until you press the button. A hidden browser starts with a brand-new, empty profile, so the site sees a stranger with no earlier cookies or logins. Known trackers and ads are blocked (EasyList and EasyPrivacy). Cookie banners are accepted for you, including the free choice of \"consent or pay\" walls, so you never have to click one. When the text and picture are saved, the whole profile, cookies included, is deleted, so the next visit cannot be linked to this one.",
            "Subscriber-only articles keep only the part the site shows everyone, with the note \"The rest of this article is for subscribers.\" Juttusihti never gets around a paywall.",
            "If it does not work, the reader says why: \"Couldn't find the article text on the page.\" (also what a site that refuses the visit looks like) or \"The site took too long to answer.\" The teaser and \"Open in browser\" stay as they were.",
            "Fetched text is searchable and is used by AI analysis when you choose \"Archived article text\" there (Change under \"3 How?\"). It is never sent to an AI provider unless you include the article in an AI run.",
            "Settings → Full articles: \"Download pictures\" (turn it off for text only; the picture is then never requested), the cache size limit (500 MB by default; the oldest fetched articles fall back to their teaser first, and Saved articles are never removed to make room) and \"Clear cache now\".",
        ],
    ),
    (
        "AI for a list (✨)",
        &[
            "Nothing is sent to an AI provider until you ask. Connect a provider first on AI setup: sign in with ChatGPT, add an OpenAI, Anthropic (Claude), Gemini or Mistral API key (\"Sign-in and API keys\"), or add a server of your own (\"Your own servers\"). Keys are kept in the system's secret store.",
            "Your own servers: any server with an OpenAI-compatible API works, such as Ollama, llama.cpp or vLLM. Give it a name and its address, add a key if it wants one, and press \"Test connection\" to see its models. Plain http is accepted only for home addresses (your network, this computer, Tailscale); others need https. A server at a home address costs $0. Fact check is not available on a server, because it has no web search.",
            "Choosing models: AI setup lists the models the provider reports, the recommended ones first. The list is kept for a day; Refresh fetches it again. A model without a known price can be used under a token limit, and its cost shows as unknown.",
            "The ✨ button above the article list works on what the list shows. Pick tasks (clickbait headlines, labels, related stories, people and places, summary), check the local estimate of requests, tokens and cost, then press \"Send N articles\". That button is your consent for that run; the Setup button opens AI setup. A summary is written in the language most of the articles are in, or always in English: choose under \"Result language\" on AI setup.",
            "Results arrive while the run goes on. Rewritten headlines show an AI tag with the original underneath. Runs can be paused, resumed and cancelled, and the spending limits from AI setup are never exceeded.",
            "With an OpenAI API key, clickbait headlines are checked first: a fast, cheap classifier (OpenAI's Decisions API) rates how likely each headline is clickbait, and only those at or above the threshold (70% by default) are sent for a rewrite. Ratings are remembered, so a new threshold costs nothing. Turn the check off or change the threshold on AI setup. The check needs API credit, so on a ChatGPT plan you can choose: \"Pay with\" on AI setup offers the plan alone (headlines are rewritten in one step without the check), or the plan with API credit for the check only, which needs both the sign-in and a key. With any other provider or your own server, headlines are rewritten in one step without the check.",
            "An API key is billed to the provider account behind it, which needs credit; a ChatGPT plan is not. If the account runs out of credit, the run pauses and says so. Add credit on the provider's billing page, then open the run under Earlier runs in AI analysis and press \"Resume with <provider>\". Finished results are kept and not paid for again, and so are the finished parts of a written summary.",
        ],
    ),
    (
        "Fact check",
        &[
            "Press \"Fact check\" in the reader, after \"Read full article\", to have an AI check the factual claims of an article. It needs the full text: until the article is fetched (or the feed gave at least 300 characters of full content) the button is disabled, and its tooltip says \"Load the full article first\". Once a result exists the button says \"Check again\".",
            "The button only opens a panel. It shows the provider and its Quality model, what will be sent where, an estimate and the limit for one check. Nothing is sent until you press \"Check with <provider>\". The article goes to your AI provider; the claims go to Google Fact Check only if you added a key, and searches go to Wikipedia.",
            "The AI picks up to 8 checkable factual claims (opinions are skipped), searches the web with the provider's own search (up to 3 searches per claim), looks up Wikipedia and, with a key, published fact checks. Each claim gets a verdict: Supported, Contradicted, Misleading, Unverified or Not checked (limit reached). Sources from the article's own site or copies of the same story do not count, Wikipedia is only background, and a verdict needs a real source found during the check, otherwise it becomes Unverified. Published fact checks show the publisher and the rating as published.",
            "It also checks the article against the Finnish journalists' guidelines (Journalistin ohjeet, https://jsn.fi/journalistin-ohjeet/): JSN 15 (the headline is backed by the text), 12 (source criticism), 21 (right to reply) and 16 (hidden advertising).",
            "The result appears above the article as a score, such as \"Fact check: 2 of 8 supported · 1 contradicted · 5 unverified\". Click it to see each claim with its verdict, reason and sources and the guideline checks. Under the score is a reminder that the check was made with AI and is a helpful guide rather than a guarantee, so look at the sources before relying on it. \"Reduced check: web search was not available.\" means the model or plan could not search the web, so the verdicts rest on the article, Wikipedia and published fact checks only. A red ! in the article list marks articles with contradicted or misleading claims.",
            "AI setup → Fact check settings sets the limit per check ($1.00 by default; each claim sets aside the most it could cost before it starts, and if a check reaches the limit the remaining claims are marked Not checked, so raise the limit to check more; on a ChatGPT plan the plan's own usage limits apply instead) and the optional Google Fact Check Tools API key (free from Google Cloud; if Google rejects it, the result card says so), kept in the system's secret store. Web searches can run slightly over the limit with OpenAI, Gemini and Mistral. Mistral publishes no search price, so its cost is an estimate, and the panel says so. A check needs a model with a known price. Articles in any language work; explanations are in English. Only the latest check per article is kept. If credit or sign-in runs out, the check stops and an earlier result is kept.",
        ],
    ),
    (
        "AI analysis",
        &[
            "AI analysis (the chart icon in the left rail) has AI go through many articles at once and pull out what you need: an overview of last month's news, every article on a topic, or the answer to a question of your own. You choose the dates and sources. The work is done by your AI provider, or by a server of your own, not by Juttusihti. For just the list you are reading, ✨ above the article list is enough.",
            "The page asks three questions. 1, what do you want to get: tick one or more results, such as a written summary, linked stories or people and places; the line beside each says what it does and where it appears. With a written summary or a question, \"Result language\" sets the language of the whole summary and answer: \"Same as the articles\", which is the language most of the articles are in, or \"English\". It starts from your choice on AI setup, and changing it here does not change AI setup; clearer headlines stay in each article's own language. 2, which articles: pick the dates; all sources are included until you press Change and tick folders, feeds or labels, and \"Only articles containing\" narrows the choice to articles with certain words. 3, how: one line shows the provider, the model, what is sent of each article and the most the run may cost, or its token limit when the run would reach that first or the model has no known price (a token limit is then required, as a cost limit could not hold). It starts from your choices on AI setup, so you can often leave it as it is; Change opens the settings, asks the provider for its list of models and keeps it for a day; with a ChatGPT plan it asks only when you press \"Load my plan's models\". No articles are sent. A run takes up to 500 articles unless you change it there (✨ has its own number); if more match, the newest are used.",
            "Ask your own question, in step 1, gets you an answer from the articles you chose. For example: \"How do Yle and Helsingin Sanomat differ in how they cover Russia?\" or \"Which companies announced layoffs, and how many?\" A good question names the thing you mean, the period, and what to compare. Then choose articles that can answer it: to compare two papers, include both in step 2. For detailed questions, choose \"Archived article text\" in step 3; it is used for the articles whose text is on this computer.",
            "The AI answers only from the articles you chose, not from the web. Each point names its articles, so you can open them and check. If the articles answer the question only partly, or not at all, the answer says so. The answer is in the language chosen under \"Result language\", whatever language you ask in; if the question itself asks for a language (\"answer in Swedish\"), you get that one. You find the answer under Check AI findings, on the Answer tab; \"Read the answer\" takes you there when the run is done.",
            "Below the questions you see how many articles would be sent and about what that costs. This is worked out on this computer, again after every change. Articles are sent only when you press \"Send N articles to <provider>\", or Start or Resume on an earlier run. That press is your consent, and there is no other step. The line by the button says what goes: the chosen part of each article; if you ask a question, the question and each article's source and date; for Articles on a topic, your topic; and for Label suggestions, the names of your labels.",
            "Earlier runs, at the bottom of the page, lists your latest runs, ✨ runs too. Click one to see what it sent, what it used and why it stopped, and to open its findings. A run that is paused, failed or was cut off by closing the app has a \"Resume with <provider>\" button. Finished results are kept and not paid for again, and so are the finished parts of a written summary and of an answer to your question; if one of the run's articles has been deleted since, only its part and those of articles stored before it are made again. A run you cancelled cannot be resumed. What a run has already used still counts towards its own limits. A run that stopped at its token or cost limit shows both there, in boxes you can change, and says how much it needs at least; Resume works once the limits leave room, and saves them with the run. The app never raises a limit by itself. If the model's price is not known, only the token limit can stop the run, so only that box shows and it cannot be left empty. Some runs were sent with a cost limit, and the price is not known now: a ✨ run with a token limit goes on under that limit alone, its cost limit no longer holds, and the run says so; any other, and a ✨ run sent with version 0.8.2 or earlier, cannot go on, so send a new one instead. A run that an earlier version of the app stopped at a limit has no boxes at first: press Resume once, and they show if it stops there again.",
        ],
    ),
    (
        "Check AI findings",
        &[
            "Optional. When you run an analysis, the AI notes who and what your articles mention, which stories belong together, and which look like clickbait or repeats. The app uses these notes either way, so you can skip this screen. Look here when something seems wrong.",
            "Clickbait & repeats: Correct lets the reading list leave out clickbait, repeats and off-topic or thin articles with Hide dismissed, Wrong takes the judgement out of the reports. On topic: the articles that fit the topic you named, relevant ones first; the tab is there only for runs that looked for one, and Correct there hides nothing from the reading list. Names: one row per name; click it to see its articles and decide them one by one. Wrong removes the name from those articles in the reports and in the relationship map's search, but not a pin on the Map. Linked stories: Wrong separates two articles, Correct turns their dashed line solid, and the list on each link changes its type. Answer: the AI's answer to your own question, with the articles behind each point; the tab is there only for runs that have one. Summary: the AI's overview of the run. Neither has anything to decide.",
            "Undo at the bottom takes back your latest choice, also after Mark all. Show checked items lists what you have already decided, where you can change it.",
            "Labels are checked on the Labels screen or on the article, categories on the Categories screen and places on the Map. AI never overrides a choice you have made. The ✨ on Uncategorized saves the categories it finds directly, and never changes a category you chose.",
        ],
    ),
    (
        "Reports",
        &[
            "Charts of what you read: volume per source, topics, labels, names that appear together, relevance and clickbait trends, and AI usage and cost. Choose 7, 30, 90 or 365 days and day, week or month buckets, and export any report as CSV.",
        ],
    ),
    (
        "Timeline, map and relationship map",
        &[
            "Timeline shows how much news each category got, and when: darker squares have more. Click a group to open its categories, and a square to list its headlines beside the grid, the newest 200. \"Show in reading list\" opens all of the square's articles with a chip; ✕ on the chip shows everything again. A square is a day in Week and Month, a week in Quarter and a month in Year. Click the square again or press Esc to clear it.",
            "An article in several categories counts in each, but once in its group and in All news. Articles in a hidden category are left out, also when they are in another category too. The label and source lists hold only those with news in the period, with the number of articles; labels suggested by AI count unless you marked them wrong. \"part of a story\" marks the articles of a story: click it to see the whole story from its first mention. Events with a known date get their own row.",
            "Map shows places from articles. Map tiles stay off until you turn them on, because the viewed area is then sent to the tile server; without them a coordinate grid is shown. Places named by AI come without coordinates; see below.",
            "Each place on the map is one marker, with its number of stories. Click a marker, or a place in the list, to see its stories beside the map, newest first, with why each one is there. Click a title to read the story; \"Not this place\" drops a wrong match. \"Confirm all\", \"Place on map\" and \"Clear\" act on the whole place. \"Show in reading list\" opens the stories in the reading list with a place chip; ✕ on the chip shows everything again. Only stories the AI has analysed for people and places are listed. Esc or a click on empty map goes back to all places.",
            "Where map data comes from: the AI finds the places in articles and rewrites their names, but never gives coordinates. Wikidata (run by the Wikimedia Foundation) gives coordinates, and a built-in country list made from Wikidata needs no request. OpenStreetMap gives the map tiles, only when you turn them on.",
            "Place lookups are off until you turn them on; until then the Map shows only a notice with \"Turn on place lookups\" and nothing is sent. Once on, the \"Look up places on Wikidata\" checkbox turns them off again. Places without coordinates are looked up after an AI run that finished and included People & places, and when you press \"Look up places\" (right after you turn lookups on it reads \"Look up the places already found\"): first the country list, then places saved on this computer, then Wikidata, one request at a time. Sent: the place name and the language to search in, and in a second request the IDs of the Wikidata items the search found; never article text, titles or links. Only towns, villages and municipalities with exactly that name count, and the most populous in the country the AI gave wins. Without a country from the AI, the news site's own country comes first, and a town abroad is used only when it is well known. Each place shows its country; close matches are flagged \"Several places have this name\". Results are suggestions, a cleared place stays cleared, and places you placed by hand are never moved.",
            "Found places are saved on this computer. Places not mentioned for 180 days are deleted, and names not found on Wikidata are tried again after 30 days. Each place shows its source: Wikidata (with a link to the item), Country list (from Wikidata), Placed by you, Not found on Wikidata, Not placed (cleared) or Not placed. The map's credit strip always shows \"Places: Wikidata\".",
            "Relationship map shows which articles belong together: each story is a row, the oldest article first, and the last updated story is on top. The line between two cards says how they are linked and how much later the next one came. Solid lines are confirmed, dashed lines are AI suggestions, and a thin line only shows the time. Click a line, or \"Why?\", to see the AI's reason and mark the link Correct or Wrong; Undo takes it back.",
            "Duplicates, the same event and follow-ups build a story, here and on the Timeline. Looser links (related, citation, conflicting claim) join two articles that have no other story; the rest are lines under the story, which you can click. A long story folds its middle: \"+ N more\" or \"Show all\" opens it. When at least three sources tell the same news within a day, they share one card. The search finds headlines, sources and names. Only articles that AI analysis has linked are here; those in a hidden category are left out.",
        ],
    ),
    (
        "Settings",
        &[
            "How long to keep articles (saved and researched articles are always kept), the refresh interval, dark or light theme, the CPU renderer for lower memory use, full-article pictures and cache size, whether to check for new versions (once a day; a notice in the top bar opens the release notes, and its ✕ hides it until the next version), and the map tile server and its cache.",
        ],
    ),
    (
        "Your data",
        &[
            "All data is in one SQLite database on this computer; its path is shown at the bottom of Settings. Set JUTTUSIHTI_DATA_DIR to keep it elsewhere. Before an update changes the database, a copy of it is saved next to it (juttusihti-before-schema-N.db); an older version of Juttusihti can open that copy, but not the updated database.",
        ],
    ),
];

/// A two-column table of (left, right) rows; `left` is drawn semibold.
fn table<'a>(rows: &[(&'a str, &'a str)]) -> Element<'a, Message> {
    column(rows.iter().map(|&(l, r)| {
        row![text(l).size(SIZE_BODY).font(style::SEMIBOLD).width(220), text(r).size(SIZE_BODY).width(Fill)]
            .spacing(SPACE[2])
            .into()
    }))
    .spacing(SPACE[1])
    .into()
}

/// The version of this build and where to read about releases.
fn about<'a>() -> Element<'a, Message> {
    use juttusihti_fetch::update::{RELEASES_URL, REPOSITORY_URL};
    column![
        style::heading("About"),
        row![
            text(format!("Juttusihti {}", crate::update_check::current_version())).size(SIZE_BODY).style(style::body),
            style::quiet_button(None, "Release notes", style::quiet, Some(Message::OpenLink(RELEASES_URL))),
            style::quiet_button(None, "Project page", style::quiet, Some(Message::OpenLink(REPOSITORY_URL))),
        ]
        .spacing(SPACE[2])
        .align_y(Center),
        style::note("A small notice in the top bar tells you when a newer version is out (Settings → Updates)."),
    ]
    .spacing(SPACE[1])
    .into()
}

pub fn view<'a>() -> Element<'a, Message> {
    let mut col = column![
        style::title("Help"),
        style::note("Juttusihti is a news reader that keeps everything on this computer, with optional AI research."),
        about(),
    ]
    .spacing(SPACE[4])
    .width(760);
    for (heading, paragraphs) in SECTIONS {
        let section = column![style::heading(heading)]
            .extend(paragraphs.iter().map(|p| text(*p).size(SIZE_BODY).style(style::body).into()))
            .spacing(SPACE[1]);
        col = col.push(section);
    }
    col = col
        .push(column![style::heading("Searching"), table(&SEARCH)].spacing(SPACE[1]))
        .push(column![style::heading("Keyboard shortcuts"), table(&SHORTCUTS)].spacing(SPACE[1]));
    scrollable(container(col).padding(SPACE[4])).width(Fill).into()
}
