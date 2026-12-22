//! What AI would have found in the made-up news: labels, names, places, linked stories, rewritten
//! headlines, a fact check, and a finished run with a summary and an answer.

use juttusihti_core::ai_defaults::AiDefaults;
use juttusihti_core::analysis::Task;
use juttusihti_core::estimate::estimate;
use juttusihti_core::factcheck::{
    ClaimResult, FactCheck, Guideline, GuidelineCheck, GuidelineStatus, Source, SourceKind, Verdict,
};
use juttusihti_core::places::KEY_PLACE_LOOKUPS;
use juttusihti_core::pricing::{Billing, Catalog, Provider, Usage};
use juttusihti_core::research::{NewLocation, NewSuggestion};
use juttusihti_core::search::SearchQuery;
use juttusihti_core::servers::{ModelList, Server};
use juttusihti_core::store::Store;
use juttusihti_core::{EntityKind, LocationRole, Origin, RelationshipKind, Result, SessionStatus, Status, now};
use serde_json::{Value, json};

const MODEL: &str = "mistral-small-2603";
const QUESTION: &str = "What are the arguments for and against the new tram line?";

const COUNCIL: &str = "Council approves the new tram line to Saltmarsh";
const WHO_PAYS: &str = "Saltmarsh tram approved: who pays the 214 million";
const RADIO_YES: &str = "Council says yes to the Saltmarsh tram";
const VOTE_MOVES: &str = "Tram line vote moves to this week";
const DEPOT: &str = "Harbour authority offers land for a tram depot";
const PLANS: &str = "Residents see the first plans for the tram line";
const FERRIES: &str = "Shipyard wins order for two hybrid ferries";
const FINALISTS: &str = "Shipyard among two finalists for the ferry order";
const BIDS: &str = "Ferry company asks for bids on two hybrid ferries";
const DRAW: &str = "Linden United hold the league leaders to a draw";
const EXTENSION: &str = "Brandt signs a three-year extension";
const PIER: &str = "You won't believe what divers found under the old pier";
const WINDOWS: &str = "This one simple trick keeps your windows from freezing";

/// Labels: name, headline, and whether the user added or accepted it.
const LABELS: &[(&str, &str, bool)] = &[
    ("Tram line", COUNCIL, true),
    ("City council", COUNCIL, true),
    ("Tram line", WHO_PAYS, true),
    ("Tram line", RADIO_YES, true),
    ("Tram line", VOTE_MOVES, true),
    ("Tram line", PLANS, true),
    ("Tram line", DEPOT, false),
    ("City council", VOTE_MOVES, true),
    ("City council", RADIO_YES, false),
    ("City council", "Council debates parking fees until midnight", true),
    ("City council", "Mayor answers questions on the budget", false),
    ("Shipbuilding", FERRIES, true),
    ("Shipbuilding", FINALISTS, true),
    ("Shipbuilding", BIDS, false),
    ("Energy prices", "Small bakeries ask for relief on energy bills", true),
    ("Energy prices", "Electricity costs less than a year ago", false),
    ("Local history", PIER, false),
    ("Local history", "City archive digitises a century of council minutes", false),
    ("Local history", "Old crane in the harbour gets a new coat of paint", false),
];

/// Names: kind, name, and the headlines of the articles that mention it.
const NAMES: &[(EntityKind, &str, &[&str])] = &[
    (EntityKind::Place, "Port Linden", &[COUNCIL, WHO_PAYS, RADIO_YES, PIER, VOTE_MOVES]),
    (EntityKind::Person, "Mira Hollis", &[COUNCIL, RADIO_YES, VOTE_MOVES, PLANS]),
    (EntityKind::Organization, "Harbour authority", &[COUNCIL, DEPOT, PIER]),
    (EntityKind::Organization, "Grey Bay Shipyard", &[FERRIES, FINALISTS, BIDS]),
    (EntityKind::Organization, "Linden United", &[DRAW, EXTENSION, "Cup draw sends United to the island"]),
    (EntityKind::Person, "Tove Brandt", &[DRAW, EXTENSION]),
];

/// Links: the two headlines, the kind, why, how sure the AI was, and whether the user agreed.
type Link = (&'static str, &'static str, RelationshipKind, &'static str, f64, bool);

const LINKS: &[Link] = &[
    (
        PLANS,
        VOTE_MOVES,
        RelationshipKind::FollowUp,
        "The vote is on the plans that residents saw a few days before.",
        0.93,
        true,
    ),
    (
        DEPOT,
        VOTE_MOVES,
        RelationshipKind::FollowUp,
        "The land for the depot was the last open question before the vote.",
        0.84,
        false,
    ),
    (
        VOTE_MOVES,
        RADIO_YES,
        RelationshipKind::FollowUp,
        "The council held the vote that had been moved to this week.",
        0.95,
        false,
    ),
    (
        RADIO_YES,
        WHO_PAYS,
        RelationshipKind::SameEvent,
        "Both tell that the council approved the Saltmarsh line today.",
        0.97,
        false,
    ),
    (
        RADIO_YES,
        COUNCIL,
        RelationshipKind::SameEvent,
        "Both report the same vote, 31 to 20, on the same line.",
        0.98,
        false,
    ),
    (
        BIDS,
        FINALISTS,
        RelationshipKind::FollowUp,
        "The finalists were chosen from the bids the ferry company asked for.",
        0.91,
        true,
    ),
    (
        FINALISTS,
        FERRIES,
        RelationshipKind::FollowUp,
        "The shipyard named as a finalist has now won the order.",
        0.96,
        false,
    ),
    (
        DRAW,
        EXTENSION,
        RelationshipKind::Related,
        "Both are about Tove Brandt, who scored and then signed on.",
        0.71,
        false,
    ),
    (
        COUNCIL,
        "Night buses return to the northern suburbs",
        RelationshipKind::Related,
        "Both are about public transport in Port Linden.",
        0.62,
        false,
    ),
];

/// Real towns with their Wikidata items: name, country, ISO code, item and coordinates.
type Town = (&'static str, &'static str, &'static str, &'static str, (f64, f64));

const TOWNS: &[Town] = &[
    ("Tampere", "Finland", "FI", "Q40840", (61.4981, 23.76)),
    ("Turku", "Finland", "FI", "Q38511", (60.4517, 22.2669)),
    ("Oulu", "Finland", "FI", "Q47048", (65.0142, 25.4719)),
    ("Rovaniemi", "Finland", "FI", "Q103717", (66.5028, 25.7285)),
    ("Helsinki", "Finland", "FI", "Q1757", (60.1708, 24.9375)),
    ("Tallinn", "Estonia", "EE", "Q1770", (59.4372, 24.745)),
    ("Stockholm", "Sweden", "SE", "Q1754", (59.3294, 18.0686)),
    ("Gothenburg", "Sweden", "SE", "Q25287", (57.7075, 11.9675)),
    ("Bergen", "Norway", "NO", "Q26793", (60.3925, 5.3233)),
    ("Trondheim", "Norway", "NO", "Q25804", (63.44, 10.4)),
];

fn article(s: &Store, title: &str) -> Result<i64> {
    Ok(s.conn().query_row("SELECT id FROM articles WHERE title = ?1", [title], |r| r.get(0))?)
}

/// Records an AI suggestion of the run, for the results that belong to it.
fn suggest(s: &Store, session: i64, kind: &str, payload: Value) -> Result<i64> {
    s.record_suggestion(&NewSuggestion {
        session_id: Some(session),
        kind: kind.into(),
        payload,
        provider: "mistral".into(),
        model: MODEL.into(),
        prompt_version: "demo".into(),
        confidence: None,
        evidence: None,
    })
}

/// Mistral as the default provider, a server at home, and the model lists of both.
fn set_up_ai(s: &Store) -> Result<AiDefaults> {
    let defaults = AiDefaults {
        provider: Provider::Mistral,
        tasks: [Task::Headlines, Task::Labels, Task::Related, Task::Entities, Task::Summary].into(),
        max_articles: 100,
        ..AiDefaults::default()
    };
    s.set_ai_defaults(&defaults)?;
    let list = |models: &[&str]| ModelList {
        fetched_at: jiff::Timestamp::now(),
        models: models.iter().map(|m| m.to_string()).collect(),
    };
    s.set_model_list("models:mistral", &list(&[MODEL]))?;
    let server = s.save_server(Server {
        id: 0,
        name: "Home server".into(),
        base_url: "http://192.168.1.50:11434".into(),
        home: true,
    })?;
    s.set_model_list(&format!("models:openai_compatible:{}", server.id), &list(&["llama4:8b", "qwen3:14b"]))?;
    Ok(defaults)
}

/// A finished run over all the news, with a question. Returns its id.
fn finished_run(s: &mut Store, defaults: &AiDefaults) -> std::result::Result<i64, Box<dyn std::error::Error>> {
    let mut config = defaults.quick_config(SearchQuery::default(), "All articles", &defaults.tasks)?;
    config.question = Some(QUESTION.into());
    let scope = s.analysis_scope(&config)?;
    let mut stmt = s.conn().prepare("SELECT id FROM articles ORDER BY id")?;
    let articles = stmt.query_map([], |r| r.get(0))?.collect::<std::result::Result<Vec<i64>, _>>()?;
    drop(stmt);
    let labels = s.labels()?.len();
    let estimate = estimate(&config, &scope, labels, &Catalog::builtin(), jiff::ZonedDateTime::now().date());
    let id = s.save_estimated_session(&config, &articles, &estimate)?;
    s.set_session_status(id, SessionStatus::Running, None)?;
    let usage = Usage { input: 21_400, output: 6_200, ..Usage::default() };
    s.record_usage(Some(id), Provider::Mistral, MODEL, "analysis", &usage, 0, Some(6_930), None)?;
    s.set_session_status(id, SessionStatus::Completed, None)?;
    Ok(id)
}

fn summary_and_answer(s: &Store, run: i64) -> Result<()> {
    let point = |text: &str, titles: &[&str]| -> Result<Value> {
        let ids = titles.iter().map(|t| article(s, t)).collect::<Result<Vec<_>>>()?;
        Ok(json!({ "text": text, "article_ids": ids }))
    };
    let total = s.session_articles(run)?.len();
    suggest(
        s,
        run,
        "summary",
        json!({
            "summary": "Port Linden decided on its first tram line, and Grey Bay Shipyard secured years of work.",
            "key_points": [
                point("The council approved the tram line to Saltmarsh by 31 votes to 20.", &[COUNCIL, RADIO_YES])?,
                point("Grey Bay Shipyard won the order for two hybrid ferries.", &[FERRIES, FINALISTS])?,
            ],
            "open_questions": ["When will the passenger forecasts be published?"],
        }),
    )?;
    suggest(
        s,
        run,
        "answer",
        json!({
            "question": QUESTION,
            "answered": "yes",
            "answer": "Supporters say the line gives Saltmarsh the fast connection it has waited for, and ends a debate \
                       of more than ten years. Opponents say 214 million is too much for a city of this size, and doubt \
                       the passenger forecasts.",
            "key_points": [
                point("For: a fast way into town for Saltmarsh, replacing two bus routes.", &[COUNCIL, PLANS])?,
                point("For: the harbour authority gives land for the last stop and the depot.", &[COUNCIL, DEPOT])?,
                point("Against: the cost, 214 million, of which the city pays 60 percent.", &[COUNCIL, WHO_PAYS])?,
                point("Against: the passenger forecasts have not been reviewed independently.", &[COUNCIL])?,
            ],
            "open_points": ["None of the articles gives the forecasts themselves."],
            "articles_used": total,
            "articles_total": total,
        }),
    )?;
    Ok(())
}

fn fact_check(s: &Store) -> Result<()> {
    let claim = |quote: &str, verdict, reason: &str, sources: &[(&str, &str)]| ClaimResult {
        quote: quote.into(),
        verdict,
        reason: reason.into(),
        sources: sources
            .iter()
            .map(|(title, host)| Source {
                url: format!("https://{host}/"),
                title: title.to_string(),
                kind: SourceKind::Web,
                publisher: None,
                rating: None,
                site: None,
            })
            .collect(),
    };
    let guideline = |guideline, status, reason: &str| GuidelineCheck { guideline, status, reason: reason.into() };
    s.save_fact_check(&FactCheck {
        article_id: article(s, COUNCIL)?,
        checked_at: now() - 900,
        provider: Provider::Mistral,
        model: MODEL.into(),
        billing: Billing::ApiKey,
        prompt_version: 1,
        language: "en".into(),
        web_search: true,
        claims: vec![
            claim(
                "Port Linden's council voted 31 to 20 to build a tram line from the central market to the Saltmarsh \
                 district.",
                Verdict::Supported,
                "The council's own minutes and a radio report give the same vote.",
                &[("Council minutes", "portlinden.example"), ("Coast Radio News", "coastradio.example")],
            ),
            claim(
                "The line will have eleven stops and replace two bus routes.",
                Verdict::Misleading,
                "The plan has eleven stops, but it replaces one bus route and shortens the other.",
                &[("Tram line plan, page 14", "portlinden.example")],
            ),
            claim(
                "The cost is estimated at 214 million.",
                Verdict::Supported,
                "The budget appendix gives the same figure.",
                &[("Budget appendix", "portlinden.example")],
            ),
            claim(
                "The first trams are expected to carry passengers in the spring of 2030.",
                Verdict::Unverified,
                "No source outside the article gives a date for the first trams.",
                &[],
            ),
        ],
        guidelines: vec![
            guideline(Guideline::Headline15, GuidelineStatus::Ok, ""),
            guideline(Guideline::Sources12, GuidelineStatus::Ok, ""),
            guideline(Guideline::Reply21, GuidelineStatus::Ok, ""),
            guideline(Guideline::Advertising16, GuidelineStatus::NotApplicable, ""),
        ],
        cost: Some(41_000),
        lookup_problem: None,
    })
}

fn places(s: &Store) -> Result<()> {
    s.set_setting(KEY_PLACE_LOOKUPS, "1")?;
    for (town, country, code, item, coordinates) in TOWNS {
        let mut stmt = s.conn().prepare(
            "SELECT a.id, a.title FROM articles a JOIN feeds f ON f.id = a.feed_id
             WHERE f.title = 'Slow Rails' AND instr(a.title, ?1) > 0",
        )?;
        let rows = stmt.query_map([town], |r| Ok((r.get(0)?, r.get(1)?)))?;
        for (id, title) in rows.collect::<std::result::Result<Vec<(i64, String)>, _>>()? {
            let location = s.add_location(
                id,
                &NewLocation {
                    place_name: town.to_string(),
                    country: Some(country.to_string()),
                    coordinates: None,
                    role: LocationRole::Event,
                    evidence: Some(title),
                    confidence: Some(0.95),
                    coordinate_source: None,
                    ambiguous: false,
                    lookup_name: None,
                    town: None,
                    language: Some("en".into()),
                },
                Origin::Ai,
            )?;
            s.apply_place(location, Some(*coordinates), &format!("wikidata:{item}"), false, None, Some(code))?;
        }
    }
    Ok(())
}

pub fn write(s: &mut Store) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let defaults = set_up_ai(s)?;
    let run = finished_run(s, &defaults)?;
    summary_and_answer(s, run)?;

    for (name, title, accepted) in LABELS {
        let label = s.create_label(name)?;
        let origin = if *accepted { Origin::User } else { Origin::Ai };
        s.tag_article(article(s, title)?, label, origin, None)?;
    }
    for (kind, name, titles) in NAMES {
        let entity = s.resolve_entity(*kind, name)?;
        for title in *titles {
            let suggestion = suggest(s, run, "entity", json!({ "name": name }))?;
            s.link_entity(article(s, title)?, entity, "mentioned", None, Origin::Ai, Some(suggestion))?;
        }
    }
    for (a, b, kind, why, confidence, agreed) in LINKS {
        let suggestion = suggest(s, run, "relationship", json!({ "evidence": why }))?;
        let (a, b) = (article(s, a)?, article(s, b)?);
        let id = s.relate(a, b, *kind, Origin::Ai, Some(why), Some(*confidence), Some(suggestion))?;
        if *agreed {
            s.decide_review(juttusihti_core::review::ReviewTarget::Relationship(id), Status::Confirmed)?;
        }
    }
    let rewrites = [
        (PIER, "Divers find a 1920s fishing boat under Port Linden's old pier", "The headline hides what was found."),
        (WINDOWS, "A dry cloth and daily airing keep windows from freezing", "The headline hides the advice."),
    ];
    for (title, headline, why) in rewrites {
        let id = article(s, title)?;
        let suggestion = suggest(s, run, "headline", json!({ "headline": headline }))?;
        s.suggest_headline(id, headline, Some(run), Some(suggestion))?;
        let suggestion = suggest(s, run, "relevance", json!({ "class": "clickbait" }))?;
        s.record_relevance(id, Some(run), "clickbait", Some(why), Origin::Ai, Some(suggestion))?;
    }

    // The date of the vote, for the timeline.
    let event = s.create_event("Council vote on the tram line", None, Some(now() - 4 * 3_600), None, Origin::User)?;
    s.link_event(article(s, COUNCIL)?, event, Origin::User, None)?;

    fact_check(s)?;
    places(s)?;
    let usage = Usage { input: 12_800, output: 3_100, ..Usage::default() };
    s.record_usage(None, Provider::Mistral, MODEL, "fact check", &usage, 0, Some(41_000), None)?;
    let usage = Usage { input: 30_500, output: 7_400, ..Usage::default() };
    s.record_usage(None, Provider::OpenaiCompatible, "qwen3:14b", "analysis", &usage, 0, Some(0), Some("Home server"))?;
    Ok(())
}
