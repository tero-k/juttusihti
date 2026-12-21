//! Wikidata lookups against a local server; no real service is contacted.

use std::sync::{Arc, Mutex};

use juttusihti_ai::places::{LookupSummary, Wikidata, WikidataError, lookup_places};
use juttusihti_core::places::{KEY_PLACE_LOOKUPS, SavedPlace};
use juttusihti_core::research::NewLocation;
use juttusihti_core::store::Store;
use juttusihti_core::{LocationRole, NewArticle, NewFeed, Origin};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves `replies` in order (the last one repeats) and records each request head.
async fn serve(replies: Vec<(u16, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            }
            let idx = {
                let mut l = log.lock().unwrap();
                l.push(String::from_utf8_lossy(&buf).to_string());
                l.len() - 1
            };
            let (status, body) = replies[idx.min(replies.len() - 1)];
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    (base, seen)
}

#[tokio::test]
async fn search_sends_one_polite_request() {
    let (base, seen) = serve(vec![(
        200,
        r#"{"search":[{"id":"Q485","match":{"text":"Oulu"}},{"id":"Q7","match":{"text":"oulu"}},
        {"id":"Q8","match":{"text":"Oulunkylä"}},{"id":"Q9"}]}"#,
    )])
    .await;
    let w = Wikidata::with_base(&base).unwrap();
    assert_eq!(w.search("Oulu", "fi").await.unwrap(), vec!["Q485".to_string(), "Q7".to_string()]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let head = seen[0].to_ascii_lowercase();
    let request_line = head.lines().next().unwrap();
    for part in
        ["action=wbsearchentities", "search=oulu", "language=fi", "type=item", "limit=20", "format=json", "maxlag=5"]
    {
        assert!(request_line.contains(part), "{part} missing in {request_line}");
    }
    let ua = format!("user-agent: juttusihti/{} (https://github.com/tero-k/juttusihti)", env!("CARGO_PKG_VERSION"));
    assert!(head.contains(&ua), "{head}");
    assert!(head.contains("accept-encoding: gzip"), "{head}");
}

const ENTITIES: &str = r#"{"entities":{
 "Q1":{"labels":{"fi":{"language":"fi","value":"Oulu"},"en":{"language":"en","value":"Oulu EN"}},
  "claims":{
   "P625":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"latitude":65.01,"longitude":25.47}}}}],
   "P17":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q33"}}}}],
   "P31":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q515"}}}},{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q486972"}}}}],
   "P1082":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"amount":"+200000"}}}},
            {"rank":"preferred","mainsnak":{"datavalue":{"value":{"amount":"+210000"}}}},
            {"rank":"deprecated","mainsnak":{"datavalue":{"value":{"amount":"+999999"}}}}]}},
 "Q2":{"labels":{"en":{"language":"en","value":"Only English"}},"claims":{}}}}"#;

#[tokio::test]
async fn candidates_batch_ids_and_parse_claims() {
    let (base, seen) = serve(vec![(200, ENTITIES)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let c = w.candidates(&["Q1".into(), "Q2".into()], "fi").await.unwrap();
    {
        let seen = seen.lock().unwrap();
        let line = seen[0].lines().next().unwrap();
        assert!(line.contains("ids=Q1%7CQ2") || line.contains("ids=Q1|Q2"), "{line}");
        assert!(line.contains("props=claims%7Clabels") || line.contains("props=claims|labels"), "{line}");
        assert!(line.contains("languages=fi%7Cen") || line.contains("languages=fi|en"), "{line}");
        assert!(line.contains("action=wbgetentities") && line.contains("maxlag=5"), "{line}");
    }
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].qid, "Q1");
    assert_eq!(c[0].label.as_deref(), Some("Oulu"));
    assert_eq!(c[0].coordinates, Some((65.01, 25.47)));
    assert_eq!(c[0].countries, vec!["Q33".to_string()]);
    assert_eq!(c[0].types, vec!["Q515".to_string(), "Q486972".to_string()]);
    assert_eq!(c[0].population, Some(210_000.0));
    assert_eq!(c[1].label.as_deref(), Some("Only English"));
    assert_eq!(c[1].coordinates, None);
    assert_eq!(c[1].population, None);
}

#[tokio::test]
async fn no_ids_means_no_request() {
    let (base, seen) = serve(vec![(200, "{}")]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert!(w.candidates(&[], "fi").await.unwrap().is_empty());
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn backs_off_on_maxlag_and_ratelimited_then_gives_up() {
    let (base, seen) = serve(vec![
        (200, r#"{"error":{"code":"maxlag"}}"#),
        (200, r#"{"error":{"code":"ratelimited"}}"#),
        (503, ""),
        (200, r#"{"search":[{"id":"Q1","match":{"text":"x"}}]}"#),
    ])
    .await;
    let w = Wikidata::with_base(&base).unwrap();
    assert_eq!(w.search("x", "en").await.unwrap(), vec!["Q1".to_string()]);
    assert_eq!(seen.lock().unwrap().len(), 4);

    let (base, seen) = serve(vec![(200, r#"{"error":{"code":"maxlag"}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let err = w.search("x", "en").await.unwrap_err();
    assert!(matches!(err, WikidataError::Unreachable(_)));
    let err = err.to_string();
    assert_eq!(seen.lock().unwrap().len(), 4, "{err}");
    assert!(!err.contains("127.0.0.1"), "{err}");
}

#[tokio::test]
async fn a_busy_search_is_tried_again() {
    const BUSY: &str = r#"{"error":{"code":"cirrussearch-too-busy-error"}}"#;
    let (base, seen) =
        serve(vec![(200, BUSY), (200, BUSY), (200, r#"{"search":[{"id":"Q1","match":{"text":"x"}}]}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert_eq!(w.search("x", "en").await.unwrap(), vec!["Q1".to_string()]);
    assert_eq!(seen.lock().unwrap().len(), 3);

    // Still busy after every retry: the pass stops, and says so in plain words.
    let (base, seen) = serve(vec![(200, BUSY)]).await;
    let db = store_with(&[place("Oulu", Some("FI"))], true);
    let sum = run(&db, &base).await;
    assert_eq!(sum.stopped.as_deref(), Some("Wikidata is busy; giving up for now"));
    assert_eq!(seen.lock().unwrap().len(), 4);
    assert_eq!(db.lock().unwrap().count_places_to_look_up().unwrap(), 1);
}

#[tokio::test]
async fn other_errors_are_not_retried_and_hide_the_address() {
    let (base, seen) = serve(vec![(200, r#"{"error":{"code":"badvalue"}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    let err = w.search("x", "en").await.unwrap_err();
    assert!(matches!(err, WikidataError::Request(_)));
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(!err.to_string().contains("127.0.0.1"), "{err}");
    let dead = Wikidata::with_base("http://127.0.0.1:1").unwrap();
    let err = dead.search("x", "en").await.unwrap_err();
    assert!(matches!(err, WikidataError::Unreachable(_)));
    assert!(!err.to_string().contains("127.0.0.1"));

    let (base, _) = serve(vec![(400, "")]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert!(matches!(w.search("x", "en").await.unwrap_err(), WikidataError::Request(_)));
    let (base, _) = serve(vec![(500, "")]).await;
    let w = Wikidata::with_base(&base).unwrap();
    assert!(matches!(w.search("x", "en").await.unwrap_err(), WikidataError::Unreachable(_)));
}

#[tokio::test]
async fn english_searches_ask_for_english_labels_once() {
    let (base, seen) = serve(vec![(200, r#"{"entities":{}}"#)]).await;
    let w = Wikidata::with_base(&base).unwrap();
    w.candidates(&["Q1".into()], "en").await.unwrap();
    let seen = seen.lock().unwrap();
    let line = seen[0].lines().next().unwrap();
    assert!(line.contains("languages=en&") || line.contains("languages=en "), "{line}");
}

// ---- lookup_places ----------------------------------------------------------------

const NO_HITS: &str = r#"{"search":[]}"#;
const ONE_HIT: &str = r#"{"search":[{"id":"Q1","match":{"text":"Oulu"}}]}"#;
const OULU: &str = r#"{"entities":{"Q1":{"labels":{"en":{"language":"en","value":"Oulu"}},
 "claims":{"P625":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"latitude":65.01,"longitude":25.47}}}}],
  "P17":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q33"}}}}],
  "P31":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q515"}}}}],
  "P1082":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"amount":"+200000"}}}}]}}}}"#;
const SPRINGFIELDS: &str =
    r#"{"search":[{"id":"Q1","match":{"text":"Springfield"}},{"id":"Q2","match":{"text":"Springfield"}}]}"#;
const TWO_TOWNS: &str = r#"{"entities":{
 "Q1":{"labels":{"en":{"language":"en","value":"Springfield (Illinois)"}},
  "claims":{"P625":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"latitude":39.8,"longitude":-89.6}}}}],
   "P17":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q30"}}}}],
   "P31":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q515"}}}}],
   "P1082":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"amount":"+110000"}}}}]}},
 "Q2":{"labels":{"en":{"language":"en","value":"Springfield (Missouri)"}},
  "claims":{"P625":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"latitude":37.2,"longitude":-93.3}}}}],
   "P17":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q30"}}}}],
   "P31":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q515"}}}}],
   "P1082":[{"rank":"normal","mainsnak":{"datavalue":{"value":{"amount":"+100000"}}}}]}}}}"#;

struct Place<'a> {
    name: &'a str,
    town: Option<&'a str>,
    country: Option<&'a str>,
    language: Option<&'a str>,
}

fn place<'a>(name: &'a str, country: Option<&'a str>) -> Place<'a> {
    Place { name, town: None, country, language: None }
}

/// A store with one article per place and the lookup setting on or off.
fn store_with(places: &[Place], enabled: bool) -> Arc<Mutex<Store>> {
    store_from("https://f.example/rss", places, enabled)
}

fn store_from(feed: &str, places: &[Place], enabled: bool) -> Arc<Mutex<Store>> {
    let mut s = Store::open_in_memory().unwrap();
    if enabled {
        s.set_setting(KEY_PLACE_LOOKUPS, "1").unwrap();
    }
    let f = s.add_feed(&NewFeed { url: feed.into(), title: "F".into(), ..Default::default() }).unwrap();
    let entries: Vec<NewArticle> = (0..places.len())
        .map(|i| NewArticle {
            guid: format!("g{i}"),
            url: Some(format!("https://f.example/{i}")),
            title: format!("Uutinen {i}"),
            summary: None,
            content: None,
            author: None,
            published_at: Some(1_700_000_000 + i as i64),
            terms: vec![],
        })
        .collect();
    s.ingest(f, &entries).unwrap();
    let ids: Vec<i64> = {
        let mut stmt = s.conn().prepare("SELECT id FROM articles ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    for (id, p) in ids.iter().zip(places) {
        s.add_location(
            *id,
            &NewLocation {
                place_name: p.name.into(),
                country: p.country.map(str::to_string),
                coordinates: None,
                role: LocationRole::Mentioned,
                evidence: None,
                confidence: None,
                coordinate_source: None,
                ambiguous: false,
                lookup_name: None,
                town: p.town.map(str::to_string),
                language: p.language.map(str::to_string),
            },
            Origin::Ai,
        )
        .unwrap();
    }
    Arc::new(Mutex::new(s))
}

/// (source, coordinates, ambiguous, note)
type Located = (Option<String>, Option<(f64, f64)>, bool, Option<String>);

/// Every location, by id.
fn locations(db: &Arc<Mutex<Store>>) -> Vec<Located> {
    let s = db.lock().unwrap();
    let mut stmt = s
        .conn()
        .prepare(
            "SELECT coordinate_source, latitude, longitude, ambiguous, lookup_note FROM article_locations ORDER BY id",
        )
        .unwrap();
    stmt.query_map([], |r| {
        let (lat, lon): (Option<f64>, Option<f64>) = (r.get(1)?, r.get(2)?);
        Ok((r.get(0)?, lat.zip(lon), r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .map(|r| r.unwrap())
    .collect()
}

async fn run(db: &Arc<Mutex<Store>>, base: &str) -> LookupSummary {
    let w = Wikidata::with_base(base).unwrap();
    lookup_places(db, &w, 200, |_, _| {}).await
}

fn saved_count(db: &Arc<Mutex<Store>>) -> i64 {
    db.lock().unwrap().conn().query_row("SELECT COUNT(*) FROM saved_places", [], |r| r.get(0)).unwrap()
}

#[tokio::test]
async fn does_nothing_when_lookups_are_off() {
    let (base, seen) = serve(vec![(200, NO_HITS)]).await;
    let db = store_with(&[place("Oulu", Some("FI")), place("Ruotsi", None)], false);
    let sum = run(&db, &base).await;
    assert_eq!(sum, LookupSummary::default());
    assert!(seen.lock().unwrap().is_empty());
    assert!(locations(&db).iter().all(|l| l.0.is_none() && l.1.is_none()));
}

#[tokio::test]
async fn countries_never_reach_wikidata() {
    let (base, seen) = serve(vec![(200, NO_HITS)]).await;
    let db = store_with(&[place("Ruotsi", None)], true);
    let sum = run(&db, &base).await;
    assert_eq!((sum.placed, sum.requests, sum.from_saved), (1, 0, 0));
    assert!(seen.lock().unwrap().is_empty());
    let l = &locations(&db)[0];
    assert_eq!(l.0.as_deref(), Some("country-list"));
    assert!(l.1.is_some());
    assert_eq!(saved_count(&db), 0);
}

#[tokio::test]
async fn a_hint_for_another_country_keeps_a_country_name_off_the_country_list() {
    let (base, seen) = serve(vec![(200, NO_HITS)]).await;
    let db = store_with(&[place("Georgia", Some("US"))], true);
    let sum = run(&db, &base).await;
    assert_eq!(sum.not_found, 1);
    assert!(!seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn one_town_in_many_articles_is_looked_up_once() {
    let (base, seen) = serve(vec![(200, ONE_HIT), (200, OULU)]).await;
    let db = store_with(&[place("Oulu", Some("FI")), place("Oulu", Some("FI")), place("Oulu", Some("FI"))], true);
    let mut calls = Vec::new();
    let w = Wikidata::with_base(&base).unwrap();
    let sum = lookup_places(&db, &w, 200, |d, t| calls.push((d, t))).await;
    assert_eq!((sum.placed, sum.from_saved, sum.requests, sum.not_found), (3, 2, 2, 0));
    assert_eq!(sum.stopped, None);
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(saved_count(&db), 1);
    assert_eq!(calls, vec![(1, 3), (2, 3), (3, 3)]);
    for l in locations(&db) {
        assert_eq!(l.0.as_deref(), Some("wikidata:Q1"));
        assert_eq!(l.1, Some((65.01, 25.47)));
    }
}

#[tokio::test]
async fn falls_back_to_the_article_language_then_records_not_found() {
    let (base, seen) = serve(vec![(200, NO_HITS)]).await;
    let db = store_with(&[Place { name: "Nowhere", town: None, country: None, language: Some("fi") }], true);
    let sum = run(&db, &base).await;
    assert_eq!((sum.not_found, sum.placed, sum.requests), (1, 0, 2));
    {
        let seen = seen.lock().unwrap();
        assert!(seen[0].lines().next().unwrap().contains("language=en"));
        assert!(seen[1].lines().next().unwrap().contains("language=fi"));
    }
    assert_eq!(locations(&db)[0].0.as_deref(), Some("not-found"));
    assert_eq!(db.lock().unwrap().saved_place("nowhere", "").unwrap().unwrap().source, "not-found");

    // A second pass finds it already recorded: nothing is applied, counted or sent.
    let sum = run(&db, &base).await;
    assert_eq!((sum.placed, sum.not_found, sum.from_saved, sum.requests), (0, 0, 0, 0));
    assert_eq!(seen.lock().unwrap().len(), 2);

    let old = juttusihti_core::now() - 31 * 86_400;
    db.lock().unwrap().conn().execute("UPDATE saved_places SET looked_up_at = ?1", [old]).unwrap();
    let sum = run(&db, &base).await;
    assert_eq!((sum.requests, sum.from_saved), (2, 0));
    assert_eq!(seen.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn uses_the_town_for_places_smaller_than_a_town() {
    let (base, seen) = serve(vec![(200, ONE_HIT), (200, OULU)]).await;
    let db = store_with(&[Place { name: "Pohjantie", town: Some("Oulu"), country: Some("FI"), language: None }], true);
    let sum = run(&db, &base).await;
    assert_eq!(sum.placed, 1);
    assert!(seen.lock().unwrap()[0].lines().next().unwrap().contains("search=Oulu"));
}

#[tokio::test]
async fn stops_on_network_failure_and_leaves_places_pending() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let db = store_with(&[place("Oulu", Some("FI")), place("Tampere", Some("FI"))], true);
    let sum = run(&db, &base).await;
    assert!(sum.stopped.is_some());
    assert_eq!((sum.placed, sum.not_found), (0, 0));
    assert_eq!(db.lock().unwrap().pending_places(10).unwrap().len(), 2);
}

#[tokio::test]
async fn ambiguity_and_alternatives_reach_the_location() {
    let (base, _) = serve(vec![(200, SPRINGFIELDS), (200, TWO_TOWNS)]).await;
    let db = store_with(&[place("Springfield", Some("US"))], true);
    let sum = run(&db, &base).await;
    assert_eq!(sum.placed, 1);
    let l = &locations(&db)[0];
    assert!(l.2);
    assert_eq!(l.3.as_deref(), Some("Also possible: Springfield (Missouri), United States"));
}

/// Wikidata's reply for towns named `name`: (item, country item, latitude, population).
fn towns(name: &str, towns: &[(&str, &str, f64, Option<u32>)]) -> Vec<(u16, &'static str)> {
    let hits: Vec<_> = towns.iter().map(|t| serde_json::json!({"id": t.0, "match": {"text": name}})).collect();
    let claim = |v: serde_json::Value| serde_json::json!([{"rank": "normal", "mainsnak": {"datavalue": {"value": v}}}]);
    let entities: serde_json::Map<String, serde_json::Value> = towns
        .iter()
        .map(|(qid, country, lat, population)| {
            let mut claims = serde_json::json!({
                "P625": claim(serde_json::json!({"latitude": lat, "longitude": 1.0})),
                "P17": claim(serde_json::json!({"id": country})),
                "P31": claim(serde_json::json!({"id": "Q515"})),
            });
            if let Some(p) = population {
                claims["P1082"] = claim(serde_json::json!({"amount": format!("+{p}")}));
            }
            (qid.to_string(), serde_json::json!({"labels": {"en": {"value": name}}, "claims": claims}))
        })
        .collect();
    let leak = |v: serde_json::Value| -> &'static str { Box::leak(v.to_string().into_boxed_str()) };
    vec![(200, leak(serde_json::json!({"search": hits}))), (200, leak(serde_json::json!({"entities": entities})))]
}

const YLE: &str = "https://yle.fi/rss/tuoreimmat";
const FINLAND: &str = "Q33";
const RUSSIA: &str = "Q159";
const ESTONIA: &str = "Q191";

async fn source_of(feed: &str, places: &[Place<'_>], replies: Vec<(u16, &'static str)>) -> Vec<Located> {
    let (base, _) = serve(replies).await;
    let db = store_from(feed, places, true);
    let _ = run(&db, &base).await;
    locations(&db)
}

#[tokio::test]
async fn without_a_country_the_news_sites_own_country_comes_first() {
    let ruka = towns("Ruka", &[("Q1", RUSSIA, 42.0, Some(900)), ("Q2", FINLAND, 66.0, None)]);
    let l = source_of(YLE, &[place("Ruka", None)], ruka.clone()).await;
    assert_eq!(l[0].0.as_deref(), Some("wikidata:Q2"));
    assert!(l[0].2, "a guess between countries is flagged");
    assert_eq!(l[0].3.as_deref(), Some("Also possible: Ruka, Russia"));
    // A site that says nothing about a country: the most populous, as before.
    let l = source_of("https://f.example/rss", &[place("Ruka", None)], ruka).await;
    assert_eq!(l[0].0.as_deref(), Some("wikidata:Q1"));
}

#[tokio::test]
async fn without_a_language_the_news_sites_own_is_searched_too() {
    let mut replies = vec![(200, NO_HITS)];
    replies.extend(towns("Ruka", &[("Q2", FINLAND, 66.0, None)]));
    let (base, seen) = serve(replies).await;
    let db = store_from(YLE, &[place("Ruka", None)], true);
    assert_eq!(run(&db, &base).await.placed, 1);
    assert!(seen.lock().unwrap()[1].lines().next().unwrap().contains("language=fi"));
}

#[tokio::test]
async fn a_second_entry_for_the_same_town_is_no_alternative() {
    let lahti = towns("Lahti", &[("Q1", FINLAND, 61.0, None), ("Q2", FINLAND, 61.1, None)]);
    let l = source_of(YLE, &[place("Lahti", None)], lahti).await;
    assert_eq!((l[0].2, l[0].3.clone()), (false, None));
}

#[tokio::test]
async fn a_well_known_foreign_town_beats_a_small_one_at_home() {
    let narva = towns("Narva", &[("Q1", ESTONIA, 59.4, Some(53_000)), ("Q2", FINLAND, 61.3, None)]);
    assert_eq!(source_of(YLE, &[place("Narva", None)], narva).await[0].0.as_deref(), Some("wikidata:Q1"));
}

#[tokio::test]
async fn an_obscure_foreign_town_is_not_guessed() {
    let levi = towns("Levi", &[("Q1", RUSSIA, 42.0, Some(900))]);
    assert_eq!(source_of(YLE, &[place("Levi", None)], levi).await[0].0.as_deref(), Some("not-found"));
}

#[tokio::test]
async fn the_country_given_by_the_ai_beats_the_sites_own() {
    let ruka = towns("Ruka", &[("Q1", RUSSIA, 42.0, Some(900)), ("Q2", FINLAND, 66.0, None)]);
    let l = source_of(YLE, &[place("Ruka", Some("RU")), place("Ruka", None)], ruka).await;
    assert_eq!(l[0].0.as_deref(), Some("wikidata:Q1"));
    // The other story names no country: it takes the one this name has elsewhere.
    assert_eq!(l[1].0.as_deref(), Some("wikidata:Q1"));
}

#[tokio::test]
async fn the_country_found_is_kept_with_the_place_and_in_saved_places() {
    let (base, _) = serve(towns("Ruka", &[("Q2", FINLAND, 66.0, None)])).await;
    let db = store_from(YLE, &[place("Ruka", None), place("Ruka", None)], true);
    let sum = run(&db, &base).await;
    assert_eq!((sum.placed, sum.from_saved), (2, 1));
    let rows = db.lock().unwrap().locations(None, 10).unwrap();
    assert!(rows.iter().all(|r| r.found_country.as_deref() == Some("FI")), "{rows:?}");
}

#[tokio::test]
async fn a_saved_match_is_used_without_a_request() {
    let (base, seen) = serve(vec![(200, NO_HITS)]).await;
    let db = store_with(&[place("Oulu", Some("FI"))], true);
    db.lock()
        .unwrap()
        .save_place(&SavedPlace {
            query: "oulu".into(),
            country: "FI".into(),
            coordinates: Some((1.0, 2.0)),
            source: "wikidata:Q9".into(),
            ambiguous: false,
            note: None,
            found_country: Some("FI".into()),
            looked_up_at: 0,
        })
        .unwrap();
    let sum = run(&db, &base).await;
    assert_eq!((sum.placed, sum.from_saved, sum.requests), (1, 1, 0));
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(locations(&db)[0].1, Some((1.0, 2.0)));
}

#[tokio::test]
async fn turning_lookups_off_mid_pass_sends_nothing_more() {
    let (base, seen) = serve(vec![(200, ONE_HIT), (200, OULU)]).await;
    let db = store_with(&[place("Oulu", Some("FI")), place("Kemi", Some("FI"))], true);
    let w = Wikidata::with_base(&base).unwrap();
    let off = db.clone();
    let sum = lookup_places(&db, &w, 200, move |_, _| {
        off.lock().unwrap().set_setting(KEY_PLACE_LOOKUPS, "0").unwrap();
    })
    .await;
    assert_eq!((sum.placed, sum.requests, sum.stopped), (1, 2, None));
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(locations(&db)[1].0, None);
}

#[tokio::test]
async fn old_not_found_places_do_not_crowd_out_new_ones() {
    let (base, seen) = serve(vec![(200, ONE_HIT), (200, OULU)]).await;
    let db = store_with(&[place("Aaa", None), place("Bbb", None), place("Ccc", None), place("Oulu", Some("FI"))], true);
    {
        let s = db.lock().unwrap();
        for (id, q) in [(1, "aaa"), (2, "bbb"), (3, "ccc")] {
            s.save_place(&SavedPlace {
                query: q.into(),
                country: String::new(),
                coordinates: None,
                source: "not-found".into(),
                ambiguous: false,
                note: None,
                found_country: None,
                looked_up_at: juttusihti_core::now(),
            })
            .unwrap();
            assert!(s.apply_place(id, None, "not-found", false, None, None).unwrap());
        }
    }
    let w = Wikidata::with_base(&base).unwrap();
    let sum = lookup_places(&db, &w, 3, |_, _| {}).await;
    assert_eq!((sum.placed, sum.not_found, sum.from_saved, sum.requests), (1, 0, 0, 2));
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(locations(&db)[3].0.as_deref(), Some("wikidata:Q1"));
}

#[tokio::test]
async fn a_blanket_refusal_stops_the_pass_and_marks_nothing_not_found() {
    for reply in [
        (403, ""),
        (401, ""),
        (404, ""),
        (200, r#"{"error":{"code":"blocked"}}"#),
        (200, r#"{"error":{"code":"readonly"}}"#),
        (200, r#"{"error":{"code":"internal_api_error_DBQueryError"}}"#),
    ] {
        let (base, seen) = serve(vec![reply]).await;
        let db = store_with(&[place("Oulu", Some("FI")), place("Kemi", Some("FI"))], true);
        let sum = run(&db, &base).await;
        assert!(sum.stopped.is_some(), "{reply:?}");
        assert_eq!((sum.placed, sum.not_found), (0, 0), "{reply:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "{reply:?}");
        assert_eq!(db.lock().unwrap().count_places_to_look_up().unwrap(), 2, "{reply:?}");
    }
}

#[tokio::test]
async fn a_request_the_api_refuses_means_no_result_and_the_pass_goes_on() {
    let (base, seen) =
        serve(vec![(200, NO_HITS), (200, r#"{"error":{"code":"badvalue"}}"#), (200, ONE_HIT), (200, OULU)]).await;
    let db = store_with(
        &[Place { name: "Nowhere", town: None, country: None, language: Some("xx") }, place("Oulu", Some("FI"))],
        true,
    );
    let sum = run(&db, &base).await;
    assert_eq!(sum.stopped, None);
    assert_eq!((sum.not_found, sum.placed), (1, 1));
    assert_eq!(locations(&db)[0].0.as_deref(), Some("not-found"));
    assert_eq!(locations(&db)[1].0.as_deref(), Some("wikidata:Q1"));
    assert_eq!(seen.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn two_passes_never_overlap() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let now = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let max = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (n, m) = (now.clone(), max.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let (n, m) = (n.clone(), m.clone());
            tokio::spawn(async move {
                use std::sync::atomic::Ordering::SeqCst;
                m.fetch_max(n.fetch_add(1, SeqCst) + 1, SeqCst);
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(k) => buf.extend_from_slice(&tmp[..k]),
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                let body = NO_HITS;
                let resp = format!(
                    "HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
                n.fetch_sub(1, SeqCst);
            });
        }
    });
    let (a, b) = (store_with(&[place("Aaa", None)], true), store_with(&[place("Bbb", None)], true));
    let (wa, wb) = (Wikidata::with_base(&base).unwrap(), Wikidata::with_base(&base).unwrap());
    let (sa, sb) = tokio::join!(lookup_places(&a, &wa, 200, |_, _| {}), lookup_places(&b, &wb, 200, |_, _| {}));
    assert_eq!((sa.not_found, sb.not_found), (1, 1));
    assert_eq!(max.load(std::sync::atomic::Ordering::SeqCst), 1);
}
