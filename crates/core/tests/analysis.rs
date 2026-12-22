use std::collections::BTreeSet;

use juttusihti_core::analysis::{
    AnalysisConfig, ClickbaitCheck, Depth, Scope, Task, cache_key, clickbait_key, pair_key,
};
use juttusihti_core::budget::{Limits, WorstCase};
use juttusihti_core::estimate::{Scenario, Stage, approx_tokens, estimate};
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::search::SearchQuery;
use juttusihti_core::store::Store;
use juttusihti_core::*;

const OCT1: i64 = 1_790_812_800; // 2026-10-01T00:00:00Z
const DAY: i64 = 86_400;

fn today() -> jiff::civil::Date {
    "2026-10-25".parse().unwrap()
}

fn entry(guid: &str, url: &str, title: &str, summary: Option<&str>, at: Option<i64>) -> NewArticle {
    NewArticle {
        guid: guid.into(),
        url: Some(url.into()),
        title: title.into(),
        summary: summary.map(str::to_string),
        content: None,
        author: None,
        published_at: at,
        terms: vec![],
    }
}

fn seeded() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    let a =
        s.add_feed(&NewFeed { url: "https://a.example/rss".into(), title: "A".into(), ..Default::default() }).unwrap();
    let b =
        s.add_feed(&NewFeed { url: "https://b.example/rss".into(), title: "B".into(), ..Default::default() }).unwrap();
    s.ingest(
        a,
        &[
            entry(
                "1",
                "https://x/1",
                "Hallitus esittää muutoksia työttömyysturvaan",
                Some("Esitys koskee päivärahaa."),
                Some(OCT1),
            ),
            entry(
                "2",
                "https://x/2",
                "Lumisade jatkuu Lapissa",
                Some("Ilmatieteen laitos varoittaa."),
                Some(OCT1 + DAY),
            ),
            entry("3", "https://x/3", "Undated item", None, None),
            entry("4", "https://x/4", "Old news outside range", Some("x"), Some(OCT1 - 10 * DAY)),
        ],
    )
    .unwrap();
    // Syndicated copy of article 1 in another feed: same URL.
    s.ingest(
        b,
        &[
            entry(
                "s1",
                "https://x/1",
                "Hallitus esittää muutoksia työttömyysturvaan (STT)",
                Some("Esitys koskee päivärahaa."),
                Some(OCT1 + 60),
            ),
            entry(
                "5",
                "https://x/5",
                "Hallituksen esitys työttömyysturvasta herättää kritiikkiä",
                Some("Oppositio arvostelee."),
                Some(OCT1 + 2 * DAY),
            ),
        ],
    )
    .unwrap();
    s
}

fn config(tasks: &[Task]) -> AnalysisConfig {
    AnalysisConfig {
        scope: SearchQuery { from: Some(OCT1), to: Some(OCT1 + 31 * DAY), ..Default::default() },
        range_label: "1.10.2026 – 31.10.2026".into(),
        provider: Provider::Anthropic,
        server: None,
        model: "claude-haiku-5-5".into(),
        depth: Depth::HeadlinesAndDescriptions,
        tasks: tasks.iter().copied().collect::<BTreeSet<_>>(),
        limits: Limits { max_tokens: Some(1_000_000), max_cost: Some(1_000_000), ..Default::default() },
        max_articles: 1_000,
        reuse_cached: true,
        use_batch: false,
        billing: Default::default(),
        relevance_criteria: None,
        clickbait: juttusihti_core::analysis::ClickbaitCheck::off(),
        parallel_requests: 4,
        question: None,
    }
}

fn asking(tasks: &[Task], question: &str) -> AnalysisConfig {
    AnalysisConfig { question: Some(question.into()), ..config(tasks) }
}

/// 90 articles in the config's date range.
fn ninety() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    let f =
        s.add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "F".into(), ..Default::default() }).unwrap();
    let entries: Vec<NewArticle> = (0..90)
        .map(|i| entry(&format!("{i}"), &format!("https://f.example/{i}"), &format!("Story {i}"), None, Some(OCT1 + i)))
        .collect();
    s.ingest(f, &entries).unwrap();
    s
}

#[test]
fn scope_dedups_and_respects_ranges() {
    let s = seeded();
    let scope = s.analysis_scope(&config(&[Task::Labels])).unwrap();
    // In range: 1, 2, s1, 5, plus the undated article (falls back to fetch time = now, outside Oct... unless
    // fetched in range). Fetch time is "now" (2026-10-25 or later), so include it only if before Nov 1.
    let undated_in_range = now() < OCT1 + 31 * DAY;
    assert_eq!(scope.stats.matched, 4 + u64::from(undated_in_range));
    assert_eq!(scope.stats.local_duplicates, 1, "syndicated copy collapses");
    assert_eq!(scope.stats.distinct, scope.stats.matched - 1);
    assert_eq!(scope.stats.to_process, scope.stats.distinct);

    let mut dated = config(&[Task::Labels]);
    dated.scope.require_published_date = true;
    assert_eq!(s.analysis_scope(&dated).unwrap().stats.matched, 4);

    let mut capped = config(&[Task::Labels]);
    capped.max_articles = 2;
    let c = s.analysis_scope(&capped).unwrap();
    assert_eq!(c.stats.selected, 2);
    let e = estimate(&capped, &c, 0, &Catalog::builtin(), today());
    assert!(e.warnings.iter().any(|w| w.contains("maximum")), "{:?}", e.warnings);
}

#[test]
fn cached_results_are_not_counted_again() {
    let s = seeded();
    let cfg = config(&[Task::Labels, Task::Entities]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let first = &scope.records[0];
    for t in [Task::Labels, Task::Entities] {
        let key = cache_key(&first.content_hash, cfg.provider, None, &cfg.model, t, cfg.depth, None);
        s.cache_result(&key, first.id, t, &serde_json::json!({"ok": true})).unwrap();
    }
    let again = s.analysis_scope(&cfg).unwrap();
    assert_eq!(again.stats.cached, 1);
    assert_eq!(again.stats.to_process, scope.stats.to_process - 1);
    assert!(!again.needs_processing.contains(&first.id));

    // Only partially cached (labels but not relevance) still needs work.
    let partial = s.analysis_scope(&config(&[Task::Labels, Task::Relevance])).unwrap();
    assert_eq!(partial.stats.cached, 0);
    // A different model never reuses the cache.
    let mut other = cfg.clone();
    other.model = "claude-opus-5-5".into();
    assert_eq!(s.analysis_scope(&other).unwrap().stats.cached, 0);
    // Reuse can be turned off.
    let mut fresh = cfg.clone();
    fresh.reuse_cached = false;
    assert_eq!(s.analysis_scope(&fresh).unwrap().stats.cached, 0);
}

#[test]
fn clickbait_check_plans_its_own_stage_and_settles_headlines() {
    let s = seeded();
    let mut cfg = config(&[Task::Headlines]);
    (cfg.provider, cfg.model, cfg.clickbait) = (Provider::Openai, "gpt-6-luna".into(), ClickbaitCheck::default());
    assert!(cfg.clickbait_check().is_some());
    let scope = s.analysis_scope(&cfg).unwrap();
    // Three distinct articles in range have a description; one does not
    // and needs nothing, as no rewrite could be grounded.
    assert_eq!(scope.needs_processing.len(), 3);
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    assert_eq!(e.stages[0].stage, Stage::ClickbaitCheck);
    assert_eq!((e.stages[0].requests, e.stages[0].expected_output), (1, 0), "one batch; output is not charged");
    assert_eq!(e.stages[1].stage, Stage::Extraction, "the rewrite stage stays an upper bound");
    assert!(e.price_known);
    assert!(e.warnings.iter().any(|w| w.contains("clickbait check")), "{:?}", e.warnings);
    assert!(e.warnings.iter().all(|w| !w.contains("  ")), "no runs of spaces: {:?}", e.warnings);

    // A cached probability below the threshold settles the headline task;
    // one at the threshold keeps it open, and so does a lower threshold.
    let (low, high) = (&scope.records[0], &scope.records[1]);
    let key = |r: &juttusihti_core::analysis::ArticleRecord| clickbait_key(&r.content_hash, &cfg.clickbait, cfg.depth);
    s.cache_result(&key(low), low.id, Task::Headlines, &serde_json::json!({"probability": 0.2})).unwrap();
    s.cache_result(&key(high), high.id, Task::Headlines, &serde_json::json!({"probability": 0.7})).unwrap();
    let any = s.reuse(&cfg, None).unwrap();
    let none = s.reuse(&AnalysisConfig { reuse_cached: false, ..cfg.clone() }, None).unwrap();
    assert_eq!(s.cached_clickbait(&key(low), any).unwrap(), Some(0.2));
    assert_eq!(s.cached_clickbait(&key(low), none).unwrap(), None);
    assert!(s.open_tasks(&cfg, low, any).unwrap().is_empty());
    assert!(s.open_tasks(&cfg, high, any).unwrap().contains(&Task::Headlines));
    assert!(s.open_tasks(&cfg, low, none).unwrap().contains(&Task::Headlines), "reuse can be turned off");
    let mut strict = cfg.clone();
    strict.clickbait.threshold_percent = 15;
    assert!(s.open_tasks(&strict, low, any).unwrap().contains(&Task::Headlines));
    assert_eq!(s.analysis_scope(&cfg).unwrap().needs_processing.len(), 2);

    // Not on other providers, on a ChatGPT plan, or with headlines only.
    for change in [
        |c: &mut AnalysisConfig| c.provider = Provider::Anthropic,
        |c: &mut AnalysisConfig| c.billing = Billing::ChatGptPlan,
        |c: &mut AnalysisConfig| c.depth = Depth::Headlines,
        |c: &mut AnalysisConfig| c.clickbait.enabled = false,
    ] {
        let mut other = cfg.clone();
        change(&mut other);
        assert!(other.clickbait_check().is_none());
        let scope = s.analysis_scope(&other).unwrap();
        let e = estimate(&other, &scope, 0, &Catalog::builtin(), today());
        assert!(e.stages.iter().all(|st| st.stage != Stage::ClickbaitCheck));
    }
}

#[test]
fn a_plan_run_can_pay_for_the_clickbait_check_with_api_credit() {
    let s = seeded();
    let mut cfg = config(&[Task::Headlines]);
    (cfg.provider, cfg.model, cfg.billing) = (Provider::Openai, "model-only-on-the-plan".into(), Billing::ChatGptPlan);
    cfg.clickbait = ClickbaitCheck::default();
    assert!(cfg.clickbait_check().is_none(), "plan runs have no check unless asked");
    assert!(!cfg.check_on_api_credit());
    let scope = s.analysis_scope(&cfg).unwrap();
    assert_eq!(estimate(&cfg, &scope, 0, &Catalog::builtin(), today()).expected().cost, Some(0));

    cfg.clickbait.on_api_credit = true;
    assert!(cfg.clickbait_check().is_some());
    assert!(cfg.check_on_api_credit());
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    assert_eq!(e.stages[0].stage, Stage::ClickbaitCheck);
    assert!(e.price_known);
    assert!(e.expected().cost.unwrap() > 0, "the check is real money; the plan part is a known zero");
    assert!(e.warnings.iter().any(|w| w.contains("paid with API credit")), "{:?}", e.warnings);
    assert!(e.warnings.iter().all(|w| !w.contains("  ")), "no runs of spaces: {:?}", e.warnings);

    // The cached ratings stay valid whichever way the check is paid for.
    let mut on_key = cfg.clickbait.clone();
    on_key.on_api_credit = false;
    assert_eq!(clickbait_key("h", &cfg.clickbait, cfg.depth), clickbait_key("h", &on_key, cfg.depth));

    // An API-key run is unaffected, and so is one that turned the check off.
    let mut key = cfg.clone();
    key.billing = Billing::ApiKey;
    assert!(key.clickbait_check().is_some() && !key.check_on_api_credit());
    cfg.clickbait.enabled = false;
    assert!(!cfg.check_on_api_credit());
    // So are other providers.
    cfg.clickbait.enabled = true;
    cfg.provider = Provider::Anthropic;
    assert!(cfg.clickbait_check().is_none());
}

#[test]
fn sessions_saved_before_the_split_stay_without_it() {
    let mut cfg = config(&[Task::Headlines]);
    (cfg.provider, cfg.billing, cfg.clickbait) = (Provider::Openai, Billing::ChatGptPlan, ClickbaitCheck::default());
    let mut v = serde_json::to_value(&cfg).unwrap();
    v["clickbait"].as_object_mut().unwrap().remove("on_api_credit");
    let old: AnalysisConfig = serde_json::from_value(v).unwrap();
    assert!(!old.clickbait.on_api_credit);
    assert!(old.clickbait_check().is_none(), "approved without a check, runs without one");
}

#[test]
fn sessions_saved_before_the_clickbait_check_run_without_it() {
    let mut v = serde_json::to_value(config(&[Task::Headlines])).unwrap();
    v.as_object_mut().unwrap().remove("clickbait");
    v.as_object_mut().unwrap().remove("parallel_requests");
    let old: AnalysisConfig = serde_json::from_value(v).unwrap();
    assert!(!old.clickbait.enabled);
    assert_eq!(old.parallel_requests(), 4);
    assert_eq!(ClickbaitCheck::default().threshold(), 0.70);
    assert_eq!(ClickbaitCheck { batch_size: 10_000, ..Default::default() }.batch_size(), 400);
}

#[test]
fn related_task_uses_local_candidates_only() {
    let s = seeded();
    let scope = s.analysis_scope(&config(&[Task::Related])).unwrap();
    assert_eq!(scope.candidates.len(), 1, "{:?}", scope.candidates);
    let e = estimate(&config(&[Task::Related]), &scope, 0, &Catalog::builtin(), today());
    assert_eq!(e.requests, 1);
    assert_eq!(e.stages[0].stage, Stage::RelationshipValidation);
}

#[test]
fn estimate_has_ordered_scenarios_and_known_cost() {
    let s = seeded();
    let cfg = config(&[Task::Labels, Task::Entities, Task::Relevance, Task::Summary]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 25, &Catalog::builtin(), today());
    assert!(e.price_known);
    assert_eq!(e.requests, 2, "one extraction batch + one summary");
    let opt = &e.scenarios[&Scenario::Optimistic];
    let exp = e.expected();
    let con = e.conservative();
    assert!(opt.usage.total() <= exp.usage.total() && exp.usage.total() <= con.usage.total());
    assert!(opt.cost.unwrap() <= exp.cost.unwrap() && exp.cost.unwrap() <= con.cost.unwrap());
    assert!(e.worst_case_tokens >= con.usage.total());
    assert!(e.price_source.as_deref().unwrap().contains("platform.claude.com"));

    // Runs are sent as normal requests and charged at standard prices, so a
    // (legacy) batch flag must not discount the estimate.
    let mut batch = cfg.clone();
    batch.use_batch = true;
    let b = estimate(&batch, &scope, 25, &Catalog::builtin(), today());
    assert_eq!(b.expected().cost, e.expected().cost, "estimate must match what a run is charged");
    assert_eq!(b.conservative().cost, e.conservative().cost);
    assert!(b.warnings.iter().any(|w| w.contains("Batch processing is not supported")), "{:?}", b.warnings);
}

#[test]
fn unknown_model_price_is_unknown_and_warned() {
    let s = seeded();
    let mut cfg = config(&[Task::Labels]);
    cfg.provider = Provider::Openai;
    cfg.model = "not-in-catalog".into();
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    assert!(!e.price_known);
    assert_eq!(e.expected().cost, None);
    assert!(e.warnings.iter().any(|w| w.contains("No price is known")));
}

#[test]
fn chatgpt_plan_has_zero_api_cost_and_a_warning() {
    let s = seeded();
    let mut cfg = config(&[Task::Labels]);
    cfg.provider = Provider::Openai;
    cfg.model = "model-only-on-the-plan".into();
    cfg.billing = Billing::ChatGptPlan;
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    assert!(e.price_known, "plan billing is a known zero, not an unknown price");
    assert_eq!(e.conservative().cost, Some(0));
    assert!(e.expected().usage.total() > 0, "tokens are still estimated");
    assert!(e.price_source.as_deref().unwrap().contains("ChatGPT plan"));
    assert!(e.warnings.iter().any(|w| w.contains("ChatGPT plan allowance")), "{:?}", e.warnings);

    // Only OpenAI can bill a ChatGPT plan.
    cfg.provider = Provider::Anthropic;
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    assert!(!e.price_known);
    assert!(e.warnings.iter().any(|w| w.contains("cannot be billed to a ChatGPT plan")), "{:?}", e.warnings);
}

#[test]
fn sessions_saved_before_billing_existed_load_as_api_key() {
    let mut v = serde_json::to_value(config(&[Task::Labels])).unwrap();
    v.as_object_mut().unwrap().remove("billing");
    let back: AnalysisConfig = serde_json::from_value(v).unwrap();
    assert_eq!(back.billing, Billing::ApiKey);
}

#[test]
fn budget_warnings_and_depth_warnings() {
    let s = seeded();
    let mut cfg = config(&[Task::Summary, Task::Entities]);
    cfg.limits.max_tokens = Some(10);
    cfg.limits.max_cost = Some(1);
    cfg.limits.max_calls = Some(1);
    cfg.depth = Depth::Headlines;
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let all = e.warnings.join("\n");
    assert!(all.contains("token limit"), "{all}");
    assert!(all.contains("cost limit"), "{all}");
    assert!(all.contains("call limit"), "{all}");
    assert!(all.contains("Headlines alone"), "{all}");
}

#[test]
fn estimated_session_snapshots_scope_and_awaits_approval() {
    let mut s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let id = s.save_estimated_session(&cfg, &scope.selected_ids, &e).unwrap();
    let rec = s.session(id).unwrap();
    assert_eq!(rec.status, SessionStatus::AwaitingApproval);
    let back: AnalysisConfig = serde_json::from_value(rec.config).unwrap();
    assert_eq!(back, cfg);
    let est: juttusihti_core::estimate::Estimate = serde_json::from_value(rec.estimate.unwrap()).unwrap();
    assert_eq!(est, e);
    assert_eq!(s.session_articles(id).unwrap().len(), scope.selected_ids.len());
    let list = s.recent_sessions(10).unwrap();
    assert_eq!(list[0].id, id);
    assert_eq!(list[0].range_label, "1.10.2026 – 31.10.2026");
}

#[test]
fn ledger_totals_feed_daily_budgets() {
    let s = seeded();
    s.conn()
        .execute_batch(&format!(
            "INSERT INTO usage_ledger(provider, model, operation, input_tokens, output_tokens, cost_microunits, created_at)
             VALUES ('anthropic','m','labels',100,50,700,{t}), ('openai','m','labels',10,5,NULL,{t}), ('openai','m','x',1,1,1,0);",
            t = OCT1
        ))
        .unwrap();
    let t = s.usage_since(OCT1).unwrap();
    assert_eq!((t.tokens, t.cost, t.calls), (165, 700, 2));
    assert!(t.cost_unknown);
}

#[test]
fn fulltext_depth_uses_fetched_text_and_new_cache_key() {
    let s = seeded();
    let mut cfg = config(&[Task::Labels]);
    cfg.depth = Depth::FullText;
    let before = s.analysis_scope(&cfg).unwrap();
    let first = before.records[0].clone();
    assert!(!first.body.contains("Arkistoitu"));
    let key = cache_key(&first.content_hash, cfg.provider, None, &cfg.model, Task::Labels, cfg.depth, None);
    s.cache_result(&key, first.id, Task::Labels, &serde_json::json!({"ok": true})).unwrap();
    assert_eq!(s.analysis_scope(&cfg).unwrap().stats.cached, 1);

    s.save_fulltext(first.id, "Arkistoitu koko teksti.", false, None).unwrap();
    let after = s.analysis_scope(&cfg).unwrap();
    let rec = after.records.iter().find(|r| r.id == first.id).unwrap();
    assert_eq!(rec.body, "Arkistoitu koko teksti.");
    assert_ne!(rec.content_hash, first.content_hash, "results from before the fetch are not reused");
    assert_eq!(after.stats.cached, 0);
    assert!(after.needs_processing.contains(&first.id));

    // Other depths keep the feed hash and description.
    let mut hd = cfg.clone();
    hd.depth = Depth::HeadlinesAndDescriptions;
    let hd_scope = s.analysis_scope(&hd).unwrap();
    let hd_rec = hd_scope.records.iter().find(|r| r.id == first.id).unwrap();
    assert_eq!(hd_rec.content_hash, first.content_hash);
    assert!(!hd_rec.body.contains("Arkistoitu"));
}

/// Stores a result of `task` for every record of the scope, as a run would.
fn cache_all(s: &Store, cfg: &AnalysisConfig, scope: &Scope, task: Task) {
    for r in &scope.records {
        let topic = cfg.relevance_criteria.as_deref();
        let key = cache_key(&r.content_hash, cfg.provider, None, &cfg.model, task, cfg.depth, topic);
        s.cache_result(&key, r.id, task, &serde_json::json!({"ok": true})).unwrap();
    }
}

/// The distinct articles in the scope's candidate pairs.
fn articles_in_pairs(scope: &Scope) -> u64 {
    scope.candidates.iter().flat_map(|c| [c.a, c.b]).collect::<BTreeSet<_>>().len() as u64
}

#[test]
fn a_new_topic_is_not_already_done() {
    let s = seeded();
    let about = |topic: &str| AnalysisConfig { relevance_criteria: Some(topic.into()), ..config(&[Task::Relevance]) };
    let cfg = about("energia");
    let scope = s.analysis_scope(&cfg).unwrap();
    cache_all(&s, &cfg, &scope, Task::Relevance);
    assert_eq!(s.analysis_scope(&cfg).unwrap().stats.to_process, 0);
    assert_eq!(s.analysis_scope(&about(" Energia ")).unwrap().stats.to_process, 0, "the same topic");
    assert_eq!(s.analysis_scope(&about("vaalit")).unwrap().stats.to_process, scope.stats.distinct);

    // Before the topic was part of it, the relevance key was built like the
    // other tasks' keys. Such a result never matches, with a topic or without.
    let s = seeded();
    let without_topic = |hash: &str, task: &str| {
        let version = juttusihti_core::analysis::PROMPT_VERSION;
        juttusihti_core::normalize::sha256_hex(&format!("{hash}|\"anthropic\"|{}|{task}|{version}|hd", cfg.model))
    };
    assert_eq!(
        without_topic("h", "labels"),
        cache_key("h", cfg.provider, None, &cfg.model, Task::Labels, cfg.depth, Some("energia")),
        "other tasks' keys are unchanged and ignore the topic"
    );
    for r in &scope.records {
        let before = without_topic(&r.content_hash, "relevance");
        s.cache_result(&before, r.id, Task::Relevance, &serde_json::json!({"ok": true})).unwrap();
    }
    for cfg in [cfg, config(&[Task::Relevance])] {
        assert_eq!(s.analysis_scope(&cfg).unwrap().stats.to_process, scope.stats.distinct);
    }
}

#[test]
fn reuse_off_ignores_earlier_results_but_not_the_runs_own() {
    let mut s = seeded();
    let mut cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    cache_all(&s, &cfg, &scope, Task::Labels);
    s.conn().execute("UPDATE ai_result_cache SET created_at = created_at - 100", []).unwrap();
    assert_eq!(s.analysis_scope(&cfg).unwrap().stats.to_process, 0);

    cfg.reuse_cached = false;
    let fresh = s.analysis_scope(&cfg).unwrap();
    assert_eq!(fresh.stats.to_process, scope.stats.distinct);
    let e = estimate(&cfg, &fresh, 0, &Catalog::builtin(), today());
    let id = s.save_estimated_session(&cfg, &fresh.selected_ids, &e).unwrap();
    assert_eq!(s.session_scope(id, &cfg).unwrap().stats.to_process, scope.stats.distinct);

    // The run repeats one result: done for this run, not for the next one.
    let first = &scope.records[0];
    let key = cache_key(&first.content_hash, cfg.provider, None, &cfg.model, Task::Labels, cfg.depth, None);
    s.cache_result(&key, first.id, Task::Labels, &serde_json::json!({"ok": true})).unwrap();
    let resumed = s.session_scope(id, &cfg).unwrap();
    assert_eq!(resumed.stats.to_process, scope.stats.distinct - 1);
    assert!(!resumed.needs_processing.contains(&first.id));
    assert_eq!(s.analysis_scope(&cfg).unwrap().stats.to_process, scope.stats.distinct);
}

#[test]
fn compared_pairs_leave_the_estimate() {
    let s = seeded();
    let cfg = config(&[Task::Related]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let n = scope.candidates.len();
    assert!(n > 0);
    assert_eq!(scope.stats.pairs_reused, 0);
    let find = |id| scope.records.iter().find(|r| r.id == id).unwrap();
    let c = scope.candidates[0];
    let key = pair_key(find(c.a), find(c.b), &cfg);
    s.cache_result(&key, c.a, Task::Related, &serde_json::json!({"suggestion": 1})).unwrap();

    let again = s.analysis_scope(&cfg).unwrap();
    assert_eq!(again.candidates.len(), n - 1);
    assert_eq!(again.stats.pairs_reused, 1);
    let e = estimate(&cfg, &again, 0, &Catalog::builtin(), today());
    assert_eq!(e.candidate_pairs, n as u64 - 1);

    let fresh = AnalysisConfig { reuse_cached: false, ..cfg };
    let all = s.analysis_scope(&fresh).unwrap();
    assert_eq!((all.candidates.len(), all.stats.pairs_reused), (n, 0), "reuse can be turned off");
}

#[test]
fn compared_pairs_are_kept_apart_per_server() {
    let s = seeded();
    let cloud = config(&[Task::Related]);
    let records = s.analysis_scope(&cloud).unwrap().records;
    let (a, b) = (&records[0], &records[1]);
    let before = juttusihti_core::normalize::sha256_hex(&format!(
        "pair|{}|{}|Anthropic|claude-haiku-5-5|{}|HeadlinesAndDescriptions",
        a.content_hash,
        b.content_hash,
        juttusihti_core::analysis::PROMPT_VERSION
    ));
    assert_eq!(pair_key(a, b, &cloud), before, "keys without a server must not change");

    let on = |id| AnalysisConfig {
        provider: Provider::OpenaiCompatible,
        server: Some(juttusihti_core::servers::ServerRef { id, name: "Home".into() }),
        ..cloud.clone()
    };
    assert_ne!(pair_key(a, b, &on(1)), pair_key(a, b, &on(2)));
}

#[test]
fn pairs_compared_before_keys_named_the_server_count_only_for_their_run() {
    let mut s = seeded();
    let mut cfg = config(&[Task::Related]);
    cfg.provider = Provider::OpenaiCompatible;
    let cloud_like = cfg.clone();
    cfg.server = Some(juttusihti_core::servers::ServerRef { id: 1, name: "Home".into() });
    let scope = s.analysis_scope(&cfg).unwrap();
    let n = scope.candidates.len();
    let run = s.create_session(&serde_json::to_value(&cfg).unwrap(), &scope.selected_ids).unwrap();
    let other = s.create_session(&serde_json::to_value(&cfg).unwrap(), &scope.selected_ids).unwrap();

    // As the released version stored a comparison: no server in the key, and the
    // suggestion says which run made it.
    let c = scope.candidates[0];
    let find = |id| scope.records.iter().find(|r| r.id == id).unwrap();
    let made = juttusihti_core::research::NewSuggestion {
        session_id: Some(run),
        kind: "relationship".into(),
        payload: serde_json::json!({}),
        provider: "openai_compatible".into(),
        model: cfg.model.clone(),
        prompt_version: juttusihti_core::analysis::PROMPT_VERSION.into(),
        confidence: None,
        evidence: None,
    };
    let sid = s.record_suggestion(&made).unwrap();
    let old = pair_key(find(c.a), find(c.b), &cloud_like);
    s.cache_result(&old, c.a, Task::Related, &serde_json::json!({"suggestion": sid})).unwrap();

    let left = |scope: Scope| (scope.candidates.len(), scope.stats.pairs_reused);
    assert_eq!(left(s.session_scope(run, &cfg).unwrap()), (n - 1, 1), "the run that made it");
    assert_eq!(left(s.session_scope(other, &cfg).unwrap()), (n, 0), "another run may be on another server");
    assert_eq!(left(s.analysis_scope(&cfg).unwrap()), (n, 0), "a new run");

    // The same when the other article is now the newer one.
    let flipped = pair_key(find(c.b), find(c.a), &cloud_like);
    s.conn().execute("UPDATE ai_result_cache SET cache_key = ?1", [&flipped]).unwrap();
    assert_eq!(left(s.session_scope(run, &cfg).unwrap()), (n - 1, 1));
    assert_eq!(left(s.session_scope(other, &cfg).unwrap()), (n, 0));

    // A damaged result is of no use, and does not stop every later try.
    s.conn().execute("UPDATE ai_result_cache SET result_json = 'not json'", []).unwrap();
    assert_eq!(left(s.session_scope(run, &cfg).unwrap()), (n, 0));
}

#[test]
fn to_send_counts_articles_for_every_kind_of_task() {
    let s = seeded();
    let to_send = |tasks: &[Task]| {
        let cfg = config(tasks);
        let scope = s.analysis_scope(&cfg).unwrap();
        (estimate(&cfg, &scope, 0, &Catalog::builtin(), today()).to_send, scope)
    };
    let (n, scope) = to_send(&[Task::Related]);
    assert!(n > 0);
    assert_eq!(n, articles_in_pairs(&scope));
    let (n, scope) = to_send(&[Task::Summary]);
    assert_eq!(n, scope.stats.distinct);
    let (n, scope) = to_send(&[Task::Labels, Task::Related]);
    assert_eq!(n, scope.stats.distinct, "an article in both is counted once");

    cache_all(&s, &config(&[Task::Labels]), &scope, Task::Labels);
    assert_eq!(to_send(&[Task::Labels]).0, 0);
    let (n, scope) = to_send(&[Task::Labels, Task::Related]);
    assert!(n > 0);
    assert_eq!(n, articles_in_pairs(&scope));
    let (n, scope) = to_send(&[Task::Labels, Task::Summary]);
    assert_eq!(n, scope.stats.distinct, "a summary reads every article again");
}

#[test]
fn a_deleted_article_does_not_stop_the_save() {
    let mut s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let mut ids = scope.selected_ids.clone();
    ids.push(999_999);
    let id = s.save_estimated_session(&cfg, &ids, &e).unwrap();
    assert_eq!(s.session_articles(id).unwrap().len(), scope.selected_ids.len());
}

#[test]
fn estimates_saved_before_to_send_still_load() {
    let s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let mut v = serde_json::to_value(estimate(&cfg, &scope, 0, &Catalog::builtin(), today())).unwrap();
    assert!(v.as_object_mut().unwrap().remove("to_send").is_some());
    assert!(v["stats"].as_object_mut().unwrap().remove("pairs_reused").is_some());
    let old: juttusihti_core::estimate::Estimate = serde_json::from_value(v).unwrap();
    assert_eq!((old.to_send, old.stats.pairs_reused), (0, 0));
}

#[test]
fn a_question_is_estimated_as_its_own_stage() {
    let s = seeded();
    let run = |cfg: &AnalysisConfig| {
        let scope = s.analysis_scope(cfg).unwrap();
        (estimate(cfg, &scope, 0, &Catalog::builtin(), today()), scope)
    };
    let stages = |e: &juttusihti_core::estimate::Estimate| e.stages.iter().map(|st| st.stage).collect::<Vec<_>>();

    let question = "What changed for the unemployed?";
    let (e, scope) = run(&asking(&[], question));
    assert_eq!(stages(&e), [Stage::Answer]);
    assert_eq!(Stage::Answer.label(), "Your question");
    assert_eq!(e.requests, 1);
    assert_eq!(e.to_send, scope.stats.distinct);
    assert!(!e.warnings.iter().any(|w| w.contains("No analysis tasks")), "{:?}", e.warnings);

    // Source and date per article and the question itself come on top of what a summary sends.
    let (summary, _) = run(&config(&[Task::Summary]));
    let extra = 15 * scope.stats.distinct + approx_tokens(question);
    assert_eq!(e.stages[0].expected_input, summary.stages[0].expected_input + extra);
    assert_eq!(e.stages[0].expected_output, summary.stages[0].expected_output);

    let s = ninety();
    let run = |cfg: &AnalysisConfig| {
        let scope = s.analysis_scope(cfg).unwrap();
        estimate(cfg, &scope, 0, &Catalog::builtin(), today())
    };
    let e = run(&asking(&[], question));
    assert_eq!((stages(&e), e.stages[0].requests), (vec![Stage::Answer], 4));
    let e = run(&asking(&[Task::Summary], question));
    assert_eq!(stages(&e), [Stage::Answer, Stage::ChunkSummaries, Stage::FinalSummary]);
    // The three groups and the merge each carry the question, and every article's
    // source and date go out twice: with its group and in the merge. The merge of a
    // summary has the dates of its three groups instead.
    let summary = run(&config(&[Task::Summary]));
    let of_summary: u64 = summary.stages.iter().map(|st| st.expected_input).sum();
    let of_question = 2 * 15 * 90 + 4 * approx_tokens(question);
    assert_eq!(e.stages[0].expected_input, of_summary - 3 * 20 + of_question);

    let thin = "Headlines alone give little to answer a question from; answers will be thin.";
    let headlines = |cfg| AnalysisConfig { depth: Depth::Headlines, ..cfg };
    assert!(run(&headlines(asking(&[], question))).warnings.iter().any(|w| w == thin));
    assert!(!run(&headlines(config(&[Task::Summary]))).warnings.iter().any(|w| w == thin));
    assert!(!run(&asking(&[], question)).warnings.iter().any(|w| w == thin));
    assert!(run(&asking(&[], "  ")).warnings.iter().any(|w| w == "No analysis tasks are selected."));
}

#[test]
fn configs_without_a_question_still_load() {
    let mut v = serde_json::to_value(asking(&[Task::Labels], "  Why?  ")).unwrap();
    let asked: AnalysisConfig = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(asked.question(), Some("Why?"));
    assert!(v.as_object_mut().unwrap().remove("question").is_some());
    let old: AnalysisConfig = serde_json::from_value(v).unwrap();
    assert_eq!(old.question(), None);
    assert_eq!(asking(&[], "  ").question(), None);
}

#[test]
fn answer_parts_belong_to_a_run_and_its_articles() {
    let mut s = seeded();
    let ids = s.analysis_scope(&config(&[])).unwrap().selected_ids;
    let first = s.create_session(&serde_json::json!({}), &ids).unwrap();
    let second = s.create_session(&serde_json::json!({}), &ids).unwrap();
    let part = serde_json::json!({"answer": "A"});
    s.cache_answer_part(first, &ids[..2], &part).unwrap();
    assert_eq!(s.answer_part(first, &ids[..2]).unwrap(), Some(part));
    assert_eq!(s.answer_part(second, &ids[..2]).unwrap(), None);
    assert_eq!(s.answer_part(first, &ids[..3]).unwrap(), None);
    // A repeated part replaces the stored one.
    let again = serde_json::json!({"answer": "B"});
    s.cache_answer_part(first, &ids[..2], &again).unwrap();
    assert_eq!(s.answer_part(first, &ids[..2]).unwrap(), Some(again));
}

#[test]
fn summary_parts_are_kept_apart_from_answer_parts() {
    let mut s = seeded();
    let ids = s.analysis_scope(&config(&[])).unwrap().selected_ids;
    let first = s.create_session(&serde_json::json!({}), &ids).unwrap();
    let second = s.create_session(&serde_json::json!({}), &ids).unwrap();
    let (summary, answer) = (serde_json::json!({"summary": "S"}), serde_json::json!({"answer": "A"}));
    s.cache_summary_part(first, &ids[..2], &summary).unwrap();
    assert_eq!(s.answer_part(first, &ids[..2]).unwrap(), None);
    s.cache_answer_part(first, &ids[..2], &answer).unwrap();
    assert_eq!(s.summary_part(first, &ids[..2]).unwrap(), Some(summary));
    assert_eq!(s.answer_part(first, &ids[..2]).unwrap(), Some(answer));
    assert_eq!(s.summary_part(second, &ids[..2]).unwrap(), None);
    assert_eq!(s.summary_part(first, &ids[..3]).unwrap(), None);
    // The keys of parts already stored must not change.
    let key = juttusihti_core::normalize::sha256_hex(&format!("answer|{first}|{},{}", ids[0], ids[1]));
    assert!(s.is_cached(&key).unwrap());
    // A damaged part is of no use to any resume, so it is asked for again.
    for damaged in ["'not json'", "x'00'"] {
        s.conn().execute_batch(&format!("UPDATE ai_result_cache SET result_json = {damaged}")).unwrap();
        assert_eq!(s.summary_part(first, &ids[..2]).unwrap(), None);
        assert_eq!(s.answer_part(first, &ids[..2]).unwrap(), None);
    }
    // One that could not be looked up is not a missing one.
    s.conn().execute_batch("ALTER TABLE ai_result_cache RENAME TO unreadable").unwrap();
    assert!(s.summary_part(first, &ids[..2]).is_err() && s.answer_part(first, &ids[..2]).is_err());
}

#[test]
fn limits_are_saved_only_for_the_run_that_was_shown() {
    let mut s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let id = s.save_estimated_session(&cfg, &scope.selected_ids, &e).unwrap();
    s.conn()
        .execute("UPDATE analysis_sessions SET config_json = json_set(config_json, '$.from_the_future', 1)", [])
        .unwrap();
    let saved = |s: &Store| serde_json::from_value::<AnalysisConfig>(s.session(id).unwrap().config).unwrap();
    let more = Limits { max_tokens: None, max_cost: Some(5_000_000), ..cfg.limits };
    let all = [SessionStatus::Running, SessionStatus::Paused];
    s.set_session_status(id, all[0], None).unwrap();
    assert!(!s.approve_limits(id, &cfg.limits, &more).unwrap(), "it is going in another window");
    assert_eq!(saved(&s), cfg);
    s.set_session_status(id, all[1], None).unwrap();
    assert!(s.approve_limits(id, &cfg.limits, &cfg.limits).unwrap(), "the same limits, for any resume");
    assert_eq!(saved(&s), cfg);
    assert!(s.approve_limits(id, &cfg.limits, &more).unwrap());
    assert_eq!(saved(&s), AnalysisConfig { limits: more, ..cfg.clone() }, "nothing but the limits changed");
    assert_eq!(s.session(id).unwrap().config["from_the_future"], 1);
    let most = Limits { max_cost: None, ..more };
    assert!(!s.approve_limits(id, &cfg.limits, &most).unwrap(), "another window has changed them since");
    assert!(s.approve_limits(id, &more, &most).unwrap() && s.approve_limits(id, &most, &more).unwrap());
    s.set_session_status(id, SessionStatus::Running, None).unwrap();
    s.set_session_status(id, SessionStatus::Completed, None).unwrap();
    assert!(!s.approve_limits(id, &more, &most).unwrap(), "it is done");
    assert_eq!(saved(&s).limits, more);
}

#[test]
fn a_run_without_a_known_price_is_never_saved_without_a_token_limit() {
    let mut s = seeded();
    let limits =
        Limits { max_tokens: Some(10_000), max_cost: Some(250_000), max_calls: None, allow_unknown_cost: true };
    let cfg = AnalysisConfig { limits, ..config(&[Task::Labels]) };
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let id = s.save_estimated_session(&cfg, &scope.selected_ids, &e).unwrap();
    let saved = |s: &Store| serde_json::from_value::<AnalysisConfig>(s.session(id).unwrap().config).unwrap().limits;
    let without = Limits { max_tokens: None, ..limits };
    s.set_refused_request(id, Some(WorstCase { tokens: 5_000, cost: None })).unwrap();
    let why = s.approve_limits(id, &limits, &without).unwrap_err().to_string();
    assert!(why.contains("token limit"), "{why}");
    assert_eq!(saved(&s), limits);
    let more = Limits { max_tokens: Some(20_000), ..limits };
    assert!(s.approve_limits(id, &limits, &more).unwrap());
    // With a known price the cost limit holds.
    s.set_refused_request(id, Some(WorstCase { tokens: 5_000, cost: Some(1) })).unwrap();
    assert!(s.approve_limits(id, &more, &without).unwrap());
    assert_eq!(saved(&s), without);
}

#[test]
fn a_refused_request_is_kept_with_the_estimate() {
    let mut s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let id = s.save_estimated_session(&cfg, &scope.selected_ids, &e).unwrap();
    let read = |s: &Store| -> juttusihti_core::estimate::Estimate {
        serde_json::from_value(s.session(id).unwrap().estimate.unwrap()).unwrap()
    };
    let refused = Some(WorstCase { tokens: 7_000, cost: None });
    s.set_refused_request(id, refused).unwrap();
    assert_eq!(read(&s), juttusihti_core::estimate::Estimate { refused, ..e.clone() });
    s.set_refused_request(id, None).unwrap();
    assert_eq!(read(&s), e);
    let mut old = serde_json::to_value(&e).unwrap();
    assert!(old.as_object_mut().unwrap().remove("refused").is_some());
    assert_eq!(serde_json::from_value::<juttusihti_core::estimate::Estimate>(old).unwrap(), e);
}

#[test]
fn the_token_limit_comes_first_only_when_it_would_be_reached_first() {
    let s = ninety();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let (tokens, cost) = (e.conservative().usage.total(), e.conservative().cost.unwrap());
    let first =
        |max_tokens, max_cost| e.reaches_token_limit_first(&Limits { max_tokens, max_cost, ..Default::default() });
    assert!(first(Some(tokens / 2), Some(cost)));
    assert!(first(Some(tokens / 2), None));
    assert!(first(Some(tokens / 4), Some(cost / 2)));
    assert!(!first(Some(tokens / 2), Some(cost / 4)), "the cost limit stops it sooner");
    assert!(!first(Some(tokens), Some(cost)), "neither is reached");
    assert!(!first(Some(tokens), Some(cost / 2)));
    assert!(!first(None, None));
    // Without a price only the token limit can stop it.
    let cfg = AnalysisConfig { model: "unpriced".into(), ..cfg };
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let limits = Limits { max_tokens: Some(1_000), max_cost: Some(1), ..Default::default() };
    assert!(e.reaches_token_limit_first(&limits));
}

#[test]
fn the_session_list_says_what_was_asked() {
    let mut s = seeded();
    let cfg = asking(&[Task::Labels, Task::Summary], " Why? ");
    let ids = s.analysis_scope(&cfg).unwrap().selected_ids;
    let mut old = serde_json::to_value(&cfg).unwrap();
    old.as_object_mut().unwrap().remove("question");
    old["tasks"] = serde_json::json!(["labels", "from_the_future"]);
    let asked = s.create_session(&serde_json::to_value(&cfg).unwrap(), &ids).unwrap();
    let older = s.create_session(&old, &ids[..1]).unwrap();
    let bare = s.create_session(&serde_json::json!({}), &[]).unwrap();

    let list = s.recent_sessions(10).unwrap();
    let row = |id| list.iter().find(|r| r.id == id).unwrap();
    let r = row(asked);
    assert_eq!(r.tasks, [Task::Labels, Task::Summary]);
    assert_eq!(r.question.as_deref(), Some("Why?"));
    assert_eq!(r.articles, ids.len() as u64);
    let r = row(older);
    assert_eq!((&r.tasks[..], r.question.as_deref(), r.articles), (&[Task::Labels][..], None, 1));
    let r = row(bare);
    assert_eq!((r.tasks.len(), r.question.as_deref(), r.articles), (0, None, 0));
}

#[test]
fn the_session_list_counts_what_the_button_did() {
    let mut s = seeded();
    let cfg = config(&[Task::Labels]);
    let scope = s.analysis_scope(&cfg).unwrap();
    let done = &scope.records[0];
    let key = cache_key(&done.content_hash, cfg.provider, None, &cfg.model, Task::Labels, cfg.depth, None);
    s.cache_result(&key, done.id, Task::Labels, &serde_json::json!({})).unwrap();
    let scope = s.analysis_scope(&cfg).unwrap();
    let e = estimate(&cfg, &scope, 0, &Catalog::builtin(), today());
    let all = scope.selected_ids.len() as u64;
    assert!(0 < e.to_send && e.to_send < all, "{} of {all}", e.to_send);
    let id = s.save_estimated_session(&cfg, &scope.selected_ids, &e).unwrap();
    let listed = |s: &Store| s.recent_sessions(10).unwrap().iter().find(|r| r.id == id).unwrap().articles;
    assert_eq!(listed(&s), e.to_send);
    // Saved before the articles sent were counted: all it covers, as before.
    s.conn()
        .execute("UPDATE analysis_sessions SET estimate_json = json_remove(estimate_json, '$.to_send')", [])
        .unwrap();
    assert_eq!(listed(&s), all);
    s.conn().execute("UPDATE analysis_sessions SET estimate_json = 'not json'", []).unwrap();
    assert_eq!(listed(&s), all);
}
