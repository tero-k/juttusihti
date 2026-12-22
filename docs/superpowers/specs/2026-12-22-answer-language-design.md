# The language of summaries and answers

Approved on 2026-12-22. Extends `2026-12-22-custom-analysis-design.md`; built on the same branch.

## Why

The reader wants summaries and answers either always in English or in the language of the news
they come from. Today a summary has no language instruction, so the model chooses, and an answer
comes in the language of the question.

## What

- A choice with two values: **Same as the articles** (default) and **English**.
- *Same as the articles* is the language most of the run's articles are in.
- It covers all text of a summary and of an answer: the main text, key points, and open questions
  or points. Clearer headlines stay in each article's language. Names, labels, linked stories and
  article titles do not change.
- A question that itself asks for a language ("answer in Swedish") gets that language.
- **AI analysis**, step 1: `Result language ( Same as the articles | English )`, below the question, shown
  only when a summary is ticked or a question is typed. It starts from AI setup and holds for this run.
- **AI setup**: the usual choice. ✨ summaries follow it.
- Earlier runs show the choice of a run with a summary or a question.
- Runs saved before this keep today's prompts exactly, also when resumed.

Not included: other languages, translating earlier results, the fact check's reasons.

## Approaches

1. **On the page, with a default in AI setup** (chosen): visible where it matters, one place to set it for good.
2. Only in AI setup: simpler, but easy to miss and not per run.
3. A list of languages: more flexible, but a longer menu on a page made simple; can come later.
