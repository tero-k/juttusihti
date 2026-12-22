# Custom analysis: three questions, one button, and your own question

## Intent

The author finds Custom analysis complex and hard to use, and wants it simple and intuitive, with
descriptions that tell a user what it does and what it is for.

Today the screen shows every setting at once with equal weight, never says what a run gives you,
and needs five steps to start: Preview estimate, Save session for approval, pick the session in a
list, tick a consent box, Start analysis. The ✨ panel does the same job with one button.

What the screen is for (proposed, accepted by the author): **have AI go through many articles at
once, from the dates and sources you choose.** ✨ stays the quick way for the list being read.

## Goals

- A first-time user can tell what the screen does, what each result is and where it will appear.
- A usual run needs only choices about results and articles, then one button.
- The user can ask a question in their own words and get an answer backed by articles.
- Every option that exists today stays reachable.

## Non-goals

- Chat or follow-up questions. One question per run; a follow-up is a new run.
- Changing what the existing tasks ask the AI, or the ✨ panel's choices. (Which earlier results
  are reused does change; see 6.)
- Saved or shared question templates.
- Web search or facts from outside the chosen articles.

## Anti-goals

- Sending anything before the user presses a button that says what goes to whom.
- An answer that reads as fact without its articles, or a guess where the articles are silent.
- Long help text. One line per choice; more behind "?" only where needed.

## Constraints

- Rust and Iced, in the existing style (`style.rs`): one amber main button, four text sizes.
- Spending limits, pause, resume, cancel and the article snapshot of a run work as today.
- Sessions saved by earlier versions still open, start and resume.

## Approaches

- **A. One short page, results first.** Three questions, a live estimate, one button; details
  behind "Change". Costs experienced users an extra click to reach the model and limits.
- **B. Step by step.** One question per screen. Most room to explain, slower every later time,
  and the choices are never seen together.
- **C. Ready-made goals.** Cards that open a pre-filled form. Friendly at first; combining goals
  is awkward and the goals would be guesses.

**Picked by the author: A**, plus a collapsed place to ask a question of one's own, with good
examples.

## Design

### 1. The page

One column, at most 760 wide. The right-hand pane goes away.

    Custom analysis
    Have AI go through many articles at once and pull out what you need.
    For just the list you are reading, use ✨ above the article list.

    1  What do you want to get?
       [x] A written summary        ...
       [ ] ...
       ▸ Ask your own question      AI answers from the chosen articles

    2  Which articles?
       [ 7 days | 30 days | This month | Other dates ]
       All sources   Change
       Only articles containing  [                    ]  ?

    3  How?
       OpenAI · gpt-6-luna · headlines and descriptions · at most $1.00   Change

       212 articles · about $0.04 · nothing sent yet      ▸ Details
       [ Send 212 articles to OpenAI ]

    Earlier runs
       ...

"Change", "Details" and "Ask your own question" open in place and stay open while the app runs.

### 2. What do you want to get?

| Task | Name on the page | Description |
|---|---|---|
| Summary | A written summary | An overview of the main events, with the articles behind each point |
| Related | Linked stories | Joins articles about the same event, on the Timeline and Relationship map |
| Entities | People and places | Finds who and what is mentioned, for the Map and Relationship map |
| Relevance | Articles on a topic | You name a topic; AI marks which articles fit it |
| Labels | Label suggestions | Suggests labels, which you can accept on Labels or on the article |
| Headlines | Clearer headlines | Rewrites clickbait headlines; the original stays visible |

The ticked tasks start from the AI defaults, as today. "Articles on a topic" shows its topic box
when ticked, and needs a topic before the run can start.

### 3. Ask your own question

Collapsed by default. Open, it has a multi-line box ("What do you want to know?", at most 500
characters) and four examples. Clicking an example puts it in the box, replacing what is there.

- What are the main arguments for and against the new energy tax?
- How do Yle and Helsingin Sanomat differ in how they cover Russia?
- What changed in this story, week by week?
- Which companies announced layoffs, and how many?

Below: "Answers use only the articles chosen in step 2. For detailed questions, include full
article text in step 3."

A non-empty box means the question is part of the run, alone or with other results. Collapsing
the row does not drop it: the collapsed row then shows the question's first line and a "Clear"
button. The question is not remembered after the app closes.

### 4. Which articles?

- "Other dates" shows the two date boxes and "Only articles with a publication date". The default
  is 30 days.
- "Change" beside the sources opens two lists: folders and feeds, and labels ("Only articles with
  these confirmed labels"). Closed, the line says what is chosen: "All sources", "Yle.fi |
  Tuoreimmat", "3 sources · 2 labels".
- The search box keeps its syntax; "?" explains it.

### 5. How?

One line sums up provider, model, content and cost limit. "Change" opens today's controls:
provider and server, model, way to pay, content depth, maximum articles, tokens and cost, and
reusing earlier results. They start from the AI defaults. Changes here apply to this screen only,
until the AI defaults are changed in AI setup: then step 3 starts from the new defaults.

If the provider is not connected, step 3 says so and offers **Open AI setup** in place of the
send button, as ✨ does.

"I accept running with unknown pricing" appears only when the chosen model has no known price,
beside the send button, with today's rule and note about the token limit. It is unticked again
when the model changes.

### 6. Estimate and sending

- The estimate updates by itself shortly after the last change. It is computed on the computer.
  While it is out of date the button is disabled and says "Estimating…", so a run always matches
  the numbers shown. Results of outdated estimates are ignored.
- Invalid input is explained next to its field, and the button is disabled.
- "Details" holds today's breakdown: matched, duplicates, reused, requests, stages, and the
  optimistic, expected and conservative costs. Warnings show without opening it.
- The article count is the number of distinct articles whose text would be sent: all of them for
  a summary or a question, otherwise those without a reusable result, and for linked stories
  those in the pairs to compare. If nothing needs sending, the page says why and there is no
  button.
- The run covers exactly the articles that were counted. Articles that arrive between the estimate
  and the press are not added.
- **Send N articles to <provider>** saves the session and starts it. The press is the consent, so
  the checkbox goes. A line under the button says what is sent: the chosen content of each
  article and, with a question, the question and each article's source and date. The notes about
  the ChatGPT plan, API credit and Wikidata lookups stay there when they apply.
- One run at a time on this screen, as today.

Reusing earlier results has three faults today that would make the button's number wrong. They are
fixed as part of this work:

- A result for "Articles on a topic" is reused only for the same topic. Today a new topic counts
  as already done. Topic results from before this change are kept but not reused.
- Switching reuse off really sends the articles again. Today only the estimate changes. Resuming
  such a run still does not repeat what that run has finished.
- The estimate for linked stories leaves out pairs that were already compared.

When some results are reused, the page says how many, and that they stay under the earlier run.

During the run, the button's place shows the stage, count, tokens and cost, with Pause and
Cancel. Afterwards it shows the outcome and a link for each result: "Read the answer", "Read the
summary", "Linked stories", "Open the Map" and so on. "New analysis" brings the button back with
the choices kept.

### 7. Earlier runs

The five newest, and "Show more" up to 20. A row gives the time, a plain status (Done, Paused,
Stopped, Failed, Not started, Running), what was asked for, the articles, and the model. A run with a
question shows the question. ✨ runs are listed too.

Clicking a row opens its details below it: content, estimate, use so far, why it stopped, the log,
**Check AI findings**, and **Resume** or **Start** where possible. Those buttons name the provider
and are the consent; the line on what is sent stands beside them. Sessions saved for approval by
an earlier version appear as "Not started".

A run cut off by closing the app stays "running" for ever today and cannot be resumed. When the
app starts, such runs become Paused, with "The app was closed during this run", and can be
resumed. A run that is still going, also in another window of the app, is not touched.

### 8. The answer

A new kind of result, made the way the summary is: the articles go in groups of 40, each group
gives a partial answer to the question, and a last request merges them. Up to 40 articles need
one request.

- Unlike the summary, each article is sent with its source's name and its date. Without them the
  AI cannot compare sources or follow a story over time. Partial answers keep the dates and
  sources they rely on, so the merge can use them.
- The question is the user's instruction and stands outside the article data, which stays marked
  as untrusted. The answer uses only the articles and is written in the question's language.
- The result has: whether the articles answer the question (yes, partly, no), a short answer, key
  points that each cite articles, and what the articles leave open. Points without a valid
  article are dropped, as in the summary. For "no", the answer says what is missing.
- The question is saved with the session. The estimate counts its requests as their own stage.
- "Yes" or "partly" without any point that cites an article is not a usable answer. It is asked
  again as other unusable output is; if that fails too, no answer is shown and the run fails with
  that reason. Other results of the run are kept.
- If some groups give no usable partial answer, the rest are still merged, and the answer says
  "Based on 160 of 200 articles; the rest could not be read." If none do, the run fails as above.
- In a run with several results the question goes first, so a spending limit is least likely to
  cut off what the user typed.
- Finished group answers are saved as they arrive. A resumed run asks only for what is missing.
  Answers are not reused between runs.
- With headlines only, the estimate warns that answers will be thin.

It appears in **Check AI findings** as a tab **Answer**, before Summary, only for runs that asked
something: the question as a heading, "Partly answered by these articles" or "These articles do
not answer this" when that is so, then the answer, key points with links to their articles, and
open points. Its note: "Written by the AI from the articles in this run. Check the cited articles
before relying on a point." "Read the answer" opens this tab directly. When a run is opened
without choosing a tab, Answer comes before Summary, after tabs with something unchecked.

### 9. Documentation

Rewrite the Custom analysis sections of `docs/guide.md` and the in-app help, mention the Answer
tab where Check AI findings is described, correct places that name the old buttons, add a
changelog entry, and retake `docs/screenshots/analysis.png`.

## Testing

- The form: validation, what "Send" would send, outdated estimates ignored, the unknown-price
  box, and that nothing starts without a press.
- Article counts for each kind of task, including linked stories alone and everything cached.
- The question: sent outside the article data, sources and dates included, one group and several,
  uncited points dropped, "no" accepted, resume without asking twice, budget limits held.
- Reuse: a new topic, reuse switched off, resuming such a run, and pairs already compared. The
  number on the button equals the number sent.
- New articles arriving between the estimate and the press.
- A question run stopped between groups, a group that fails, and an answer without citations.
- A run cut off by closing the app becomes resumable; a live one is left alone.
- Sessions saved before this change load, and show, start and resume.
- The screen itself, in both themes, at a narrow and a wide window.

## Calls made while writing, not discussed with the author

- The page is one column; run details open under the run instead of beside the form.
- The question comes first in a combined run, and its finished groups survive a pause.
- An answer that cites nothing is not shown; an answer that missed some articles says so.
- The three reuse fixes in 6, and the recovery of interrupted runs in 7.
- Changing the AI defaults resets step 3. The question box is limited to 500 characters and is
  not remembered after the app closes.

## Left to the builder

Exact spacing and wording of small notes, the delay before estimating, how the new result is
stored, prompt wording, output size limits, and how to split `research.rs`.
