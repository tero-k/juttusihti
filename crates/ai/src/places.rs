//! Looks up towns on Wikidata and picks the right one. Only the place name and
//! the language to search in are sent; the country is used locally to choose
//! among the results. Requests go one at a time, with `maxlag`, gzip and
//! back-off, as Wikidata's API etiquette asks.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use juttusihti_core::normalize::normalize_text;
use juttusihti_core::places::{
    Country, KEY_PLACE_LOOKUPS, PendingPlace, SavedPlace, country_by_code, country_by_name, country_by_qid,
    is_town_type, language_of_country,
};
use juttusihti_core::store::Store;
use serde_json::Value;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_OTHERS: usize = 3;
/// Without a known country, a town abroad must have this many people to be meant by its name alone,
const WELL_KNOWN: f64 = 10_000.0;
/// and this many times those of a town of the same name in the news site's own country.
const FAR_LARGER: f64 = 10.0;
/// A place that was not found is searched for again after this many days.
const NOT_FOUND_RETRY_DAYS: i64 = 30;

/// Only one lookup pass runs at a time, however many callers there are.
static PASS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Why a Wikidata call failed. Neither variant ever carries the address.
#[derive(Debug, Clone, PartialEq)]
pub enum WikidataError {
    /// Wikidata found fault with this one request: other requests may still work.
    Request(String),
    /// Wikidata cannot be reached, is not answering (network, 5xx, still busy after back-off) or
    /// refuses this computer altogether (blocked, 401, 403).
    Unreachable(String),
}

impl std::fmt::Display for WikidataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Request(m) | Self::Unreachable(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for WikidataError {}

/// What Wikidata knows about one search hit.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub qid: String,
    pub label: Option<String>,
    pub coordinates: Option<(f64, f64)>,
    /// P17 country items.
    pub countries: Vec<String>,
    /// P31 instance-of items.
    pub types: Vec<String>,
    pub population: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub qid: String,
    pub coordinates: (f64, f64),
    pub ambiguous: bool,
    /// ISO code of the country it is in.
    pub country: Option<String>,
    /// Other qualifying candidates with their countries, at most 3.
    pub others: Vec<String>,
}

/// The most populous town among `candidates` (in the country, when given).
/// Equal or missing populations keep Wikidata's search order.
///
/// When the country is not known, `home_qid` (the news site's own country) comes first: a town
/// abroad is taken only when it is well known and far larger than the one at home.
pub fn pick(candidates: &[Candidate], country_qid: Option<&str>, home_qid: Option<&str>) -> Option<Pick> {
    let mut qualifying: Vec<(&Candidate, (f64, f64))> = candidates
        .iter()
        .filter_map(|c| Some((c, c.coordinates?)))
        .filter(|(c, _)| c.types.iter().any(|t| is_town_type(t)))
        .filter(|(c, _)| country_qid.is_none_or(|q| c.countries.iter().any(|x| x == q)))
        .collect();
    // Stable sort: ties keep the search order. None sorts last.
    qualifying.sort_by(|a, b| match (a.0.population, b.0.population) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let mut guessed = false;
    if let (None, Some(home)) = (country_qid, home_qid) {
        let in_home = |c: &Candidate| c.countries.iter().any(|x| x == home);
        let at_home = qualifying.iter().position(|(c, _)| in_home(c));
        let first = qualifying.first()?.0;
        let home_population = at_home.and_then(|i| qualifying[i].0.population).unwrap_or(0.0);
        let abroad = first.population.is_some_and(|p| p >= WELL_KNOWN && p >= FAR_LARGER * home_population);
        if !in_home(first) && !abroad {
            let best = qualifying.remove(at_home?);
            qualifying.insert(0, best);
            guessed = true;
        }
    }
    let (first, coordinates) = *qualifying.first()?;
    // A town and its municipality or centre are often separate items: they are the same place.
    let mut rank = 0;
    qualifying.retain(|(_, at)| {
        rank += 1;
        rank == 1 || !same_spot(coordinates, *at)
    });
    let ambiguous = guessed
        || match qualifying.get(1) {
            None => false,
            Some((second, _)) => match (first.population, second.population) {
                (Some(a), Some(b)) => b >= 0.5 * a,
                (Some(_), None) => false,
                _ => true,
            },
        };
    let others = qualifying
        .iter()
        .skip(1)
        .take(MAX_OTHERS)
        .map(|(c, _)| {
            let label = c.label.clone().unwrap_or_else(|| c.qid.clone());
            match country_of(c, None) {
                Some(country) => format!("{label}, {}", country.en),
                None => label,
            }
        })
        .collect();
    let country = country_of(first, country_qid).map(|c| c.code.clone());
    Some(Pick { qid: first.qid.clone(), coordinates, ambiguous, country, others })
}

/// Within about 25 km of each other.
fn same_spot(a: (f64, f64), b: (f64, f64)) -> bool {
    let north = (a.0 - b.0) * 111.0;
    let east = ((a.1 - b.1 + 540.0).rem_euclid(360.0) - 180.0) * 111.0 * a.0.to_radians().cos();
    north.hypot(east) <= 25.0
}

/// The country a candidate is in: the wanted one when it is among them, else the first known.
fn country_of(c: &Candidate, wanted: Option<&str>) -> Option<&'static Country> {
    let wanted = wanted.filter(|w| c.countries.iter().any(|x| x == w)).and_then(country_by_qid);
    wanted.or_else(|| c.countries.iter().find_map(|q| country_by_qid(q)))
}

/// Wikidata client. It does not serialise calls itself: callers must await
/// them one at a time, never in parallel.
pub struct Wikidata {
    http: reqwest::Client,
    base: String,
    backoff: [Duration; 3],
}

impl Wikidata {
    pub fn new() -> Result<Self, String> {
        Self::build(
            "https://www.wikidata.org/w/api.php",
            [Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(20)],
        )
    }

    /// For tests: points at a local server and backs off in milliseconds.
    pub fn with_base(base: &str) -> Result<Self, String> {
        Self::build(base, [Duration::from_millis(10); 3])
    }

    fn build(base: &str, backoff: [Duration; 3]) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Juttusihti/", env!("CARGO_PKG_VERSION"), " (https://github.com/tero-k/juttusihti)"))
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.without_url().to_string())?;
        Ok(Self { http, base: base.to_string(), backoff })
    }

    /// QIDs with exactly the name `query` (as a label or alias), in Wikidata's ranking order. The
    /// search itself also returns names that only begin with it, like Rukavac for Ruka.
    pub async fn search(&self, query: &str, lang: &str) -> Result<Vec<String>, WikidataError> {
        let mut url = self.url()?;
        url.query_pairs_mut()
            .append_pair("action", "wbsearchentities")
            .append_pair("search", query)
            .append_pair("language", lang)
            .append_pair("type", "item")
            .append_pair("limit", "20")
            .append_pair("format", "json")
            .append_pair("maxlag", "5");
        let v = self.get_json(url).await?;
        let wanted = normalize_text(query);
        let same_name = |hit: &&Value| {
            hit.get("match")
                .and_then(|m| m.get("text"))
                .and_then(Value::as_str)
                .is_some_and(|t| normalize_text(t) == wanted)
        };
        Ok(v.get("search")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(same_name)
            .filter_map(|e| e.get("id").and_then(Value::as_str).map(str::to_string))
            .collect())
    }

    /// Coordinates, country, types, population and label for each of `qids`.
    pub async fn candidates(&self, qids: &[String], lang: &str) -> Result<Vec<Candidate>, WikidataError> {
        if qids.is_empty() {
            return Ok(Vec::new());
        }
        let languages = if lang == "en" { "en".to_string() } else { format!("{lang}|en") };
        let mut url = self.url()?;
        url.query_pairs_mut()
            .append_pair("action", "wbgetentities")
            .append_pair("ids", &qids.join("|"))
            .append_pair("props", "claims|labels")
            .append_pair("languages", &languages)
            .append_pair("format", "json")
            .append_pair("maxlag", "5");
        let v = self.get_json(url).await?;
        let entities = v.get("entities");
        Ok(qids.iter().filter_map(|qid| entities?.get(qid).map(|e| parse_candidate(qid, e, lang))).collect())
    }

    fn url(&self) -> Result<url::Url, WikidataError> {
        url::Url::parse(&self.base).map_err(|_| WikidataError::Unreachable("invalid Wikidata address".to_string()))
    }

    /// GET with retries on maxlag, rate limits, 429 and 503. Errors never carry the URL.
    async fn get_json(&self, url: url::Url) -> Result<Value, WikidataError> {
        let mut attempt = 0;
        loop {
            let (status, retry_after, body) = self.get(url.clone()).await?;
            let json: Option<Value> = serde_json::from_slice(&body).ok();
            let error_code = json
                .as_ref()
                .and_then(|v| v.get("error"))
                .map(|e| e.get("code").and_then(Value::as_str).unwrap_or("unknown").to_string());
            let retryable = matches!(status, 429 | 503) || error_code.as_deref().is_some_and(is_busy);
            if retryable {
                let Some(&step) = self.backoff.get(attempt) else {
                    return Err(WikidataError::Unreachable("Wikidata is busy; giving up for now".into()));
                };
                tokio::time::sleep(retry_after.map_or(step, |d| d.min(MAX_RETRY_AFTER))).await;
                attempt += 1;
                continue;
            }
            if let Some(code) = error_code {
                let message = format!("Wikidata error: {code}");
                return Err(if refuses_everything(&code) {
                    WikidataError::Unreachable(message)
                } else {
                    WikidataError::Request(message)
                });
            }
            if !(200..300).contains(&status) {
                let message = format!("request failed with HTTP {status}");
                return Err(if matches!(status, 400 | 413 | 414 | 431) {
                    WikidataError::Request(message)
                } else {
                    WikidataError::Unreachable(message)
                });
            }
            return json.ok_or_else(|| WikidataError::Unreachable("unreadable Wikidata reply".to_string()));
        }
    }

    async fn get(&self, url: url::Url) -> Result<(u16, Option<Duration>, Vec<u8>), WikidataError> {
        let unreachable = |e: reqwest::Error| WikidataError::Unreachable(e.without_url().to_string());
        let mut resp = self.http.get(url).send().await.map_err(unreachable)?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(unreachable)? {
            if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(WikidataError::Unreachable("response too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, retry_after, bytes))
    }
}

/// API error codes for a passing overload: waiting and asking again is right.
fn is_busy(code: &str) -> bool {
    matches!(code, "maxlag" | "ratelimited") || code.contains("too-busy")
}

/// API error codes that say nothing about the place asked for: the next request would fail the
/// same way, so they must not be recorded as "not found".
fn refuses_everything(code: &str) -> bool {
    matches!(code, "blocked" | "autoblocked" | "permissiondenied" | "readapidenied" | "readonly")
        || code.starts_with("internal_api_error")
        || code.starts_with("globalblocking")
}

/// What one lookup pass did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LookupSummary {
    /// Places that got coordinates.
    pub placed: u32,
    /// Places recorded as not found.
    pub not_found: u32,
    /// Places answered from saved places, without a request.
    pub from_saved: u32,
    /// Wikidata calls made (search or candidates); retries are not counted.
    pub requests: u32,
    /// Why the pass ended early, when it did.
    pub stopped: Option<String>,
}

/// Looks up to `limit` pending places: country list first, then saved places,
/// then Wikidata. Calls go one at a time and the store lock is never held
/// across one. Passes never overlap: a second caller waits for the first.
/// `progress(done, total)` is called after each place.
pub async fn lookup_places(
    db: &Arc<Mutex<Store>>,
    wd: &Wikidata,
    limit: u32,
    mut progress: impl FnMut(usize, usize),
) -> LookupSummary {
    // Dropping this future while it waits for the lock is fine: nothing has started.
    let _one_pass_at_a_time = PASS_LOCK.lock().await;
    let mut summary = LookupSummary::default();
    if let Err(e) = run_pass(db, wd, limit, &mut progress, &mut summary).await {
        summary.stopped = Some(e);
    }
    summary
}

fn locked<T>(db: &Arc<Mutex<Store>>, f: impl FnOnce(&Store) -> juttusihti_core::Result<T>) -> Result<T, String> {
    let guard = db.lock().map_err(|_| "the store is unavailable".to_string())?;
    f(&guard).map_err(|e| e.to_string())
}

fn lookups_on(db: &Arc<Mutex<Store>>) -> Result<bool, String> {
    Ok(locked(db, |s| s.setting(KEY_PLACE_LOOKUPS))?.as_deref() == Some("1"))
}

async fn run_pass(
    db: &Arc<Mutex<Store>>,
    wd: &Wikidata,
    limit: u32,
    progress: &mut impl FnMut(usize, usize),
    summary: &mut LookupSummary,
) -> Result<(), String> {
    if !lookups_on(db)? {
        return Ok(());
    }
    let pending = locked(db, |s| s.pending_places(limit))?;
    let total = pending.len();
    for (i, place) in pending.iter().enumerate() {
        // The user may turn lookups off mid-pass: end quietly, keeping what is done.
        if !lookups_on(db)? {
            break;
        }
        lookup_one(db, wd, place, summary).await?;
        progress(i + 1, total);
    }
    Ok(())
}

/// Counts an applied result; a refused one (the user acted meanwhile) counts nothing.
fn record(summary: &mut LookupSummary, applied: bool, coordinates: Option<(f64, f64)>) {
    if !applied {
        return;
    }
    if coordinates.is_some() {
        summary.placed += 1;
    } else {
        summary.not_found += 1;
    }
}

async fn lookup_one(
    db: &Arc<Mutex<Store>>,
    wd: &Wikidata,
    place: &PendingPlace,
    summary: &mut LookupSummary,
) -> Result<(), String> {
    let non_empty = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let lookup_name = non_empty(&place.lookup_name);
    let hint = non_empty(&place.country).map(|c| c.to_ascii_uppercase());
    let hint_country = hint.as_deref().and_then(country_by_code);

    // A country is placed from the bundled list, unless the hint says it is something else.
    let names = lookup_name.iter().map(String::as_str).chain([place.name.as_str()]);
    let by_list = names.filter_map(country_by_name).find(|c| hint.as_deref().is_none_or(|h| h == c.code));
    if let Some(c) = by_list {
        let coordinates = Some((c.lat, c.lon));
        let applied = locked(db, |s| s.apply_place(place.id, coordinates, "country-list", false, None, Some(&c.code)))?;
        record(summary, applied, coordinates);
        return Ok(());
    }

    let query = non_empty(&place.town).or(lookup_name).unwrap_or_else(|| place.name.trim().to_string());
    let key = normalize_text(&query);
    // A result guessed from the site's own country holds only for sites of that country.
    let home = place.home.as_deref().and_then(country_by_code);
    let country_key = match (&hint, home) {
        (Some(code), _) => code.clone(),
        (None, Some(home)) => format!("?{}", home.code),
        (None, None) => String::new(),
    };

    let saved = locked(db, |s| s.saved_place(&key, &country_key))?;
    if let Some(saved) = saved {
        let fresh_enough =
            saved.source != "not-found" || juttusihti_core::now() - saved.looked_up_at < NOT_FOUND_RETRY_DAYS * 86_400;
        if fresh_enough && saved.source == "not-found" && place.coordinate_source.as_deref() == Some("not-found") {
            // Already recorded as not found and the saved answer is still fresh: nothing to do.
            return Ok(());
        }
        if fresh_enough {
            let applied = locked(db, |s| {
                let applied = s.apply_place(
                    place.id,
                    saved.coordinates,
                    &saved.source,
                    saved.ambiguous,
                    saved.note.as_deref(),
                    saved.found_country.as_deref(),
                )?;
                s.touch_saved_place(&key, &country_key)?;
                Ok(applied)
            })?;
            summary.from_saved += 1;
            record(summary, applied, saved.coordinates);
            return Ok(());
        }
    }

    let country_qid = hint_country.map(|c| c.qid.as_str());
    let mut languages = vec!["en".to_string()];
    let own = || home.and_then(|c| language_of_country(&c.code)).map(str::to_string);
    if let Some(l) = non_empty(&place.language).or_else(own).filter(|l| l != "en") {
        languages.push(l);
    }
    let mut found = None;
    for lang in &languages {
        // A refusal of this one request counts as "no result"; only an unreachable Wikidata stops the pass.
        let qids = match wd.search(&query, lang).await {
            Ok(q) => q,
            Err(WikidataError::Request(_)) => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        summary.requests += 1;
        let candidates = match wd.candidates(&qids, lang).await {
            Ok(c) => c,
            Err(WikidataError::Request(_)) => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        if !qids.is_empty() {
            summary.requests += 1;
        }
        found = pick(&candidates, country_qid, home.map(|c| c.qid.as_str()));
        if found.is_some() {
            break;
        }
    }

    let (coordinates, source, ambiguous, note) = match &found {
        Some(p) => (
            Some(p.coordinates),
            format!("wikidata:{}", p.qid),
            p.ambiguous,
            (!p.others.is_empty()).then(|| format!("Also possible: {}", p.others.join("; "))),
        ),
        None => (None, "not-found".to_string(), false, None),
    };
    let found_country = found.and_then(|p| p.country);
    let applied = locked(db, |s| {
        s.save_place(&SavedPlace {
            query: key.clone(),
            country: country_key.clone(),
            coordinates,
            source: source.clone(),
            ambiguous,
            note: note.clone(),
            found_country: found_country.clone(),
            looked_up_at: juttusihti_core::now(),
        })?;
        s.apply_place(place.id, coordinates, &source, ambiguous, note.as_deref(), found_country.as_deref())
    })?;
    record(summary, applied, coordinates);
    Ok(())
}

/// Non-deprecated statements of a property.
fn statements<'a>(entity: &'a Value, prop: &str) -> impl Iterator<Item = &'a Value> {
    entity
        .get("claims")
        .and_then(|c| c.get(prop))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| s.get("rank").and_then(Value::as_str) != Some("deprecated"))
}

fn value_of(statement: &Value) -> Option<&Value> {
    statement.get("mainsnak")?.get("datavalue")?.get("value")
}

fn ids(entity: &Value, prop: &str) -> Vec<String> {
    statements(entity, prop).filter_map(|s| value_of(s)?.get("id")?.as_str().map(str::to_string)).collect()
}

fn parse_candidate(qid: &str, entity: &Value, lang: &str) -> Candidate {
    let label =
        |l: &str| entity.get("labels")?.get(l)?.get("value")?.as_str().map(str::to_string).filter(|s| !s.is_empty());
    let coordinates = statements(entity, "P625").find_map(|s| {
        let v = value_of(s)?;
        Some((v.get("latitude")?.as_f64()?, v.get("longitude")?.as_f64()?))
    });
    let population = statements(entity, "P1082")
        .filter_map(|s| value_of(s)?.get("amount")?.as_str()?.trim_start_matches('+').parse::<f64>().ok())
        .max_by(f64::total_cmp);
    Candidate {
        qid: qid.to_string(),
        label: label(lang).or_else(|| label("en")),
        coordinates,
        countries: ids(entity, "P17"),
        types: ids(entity, "P31"),
        population,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CITY: &str = "Q515";

    fn town(qid: &str, country: &str, pop: Option<f64>) -> Candidate {
        Candidate {
            qid: qid.into(),
            label: Some(format!("{qid} label")),
            // Each item somewhere else.
            coordinates: Some((qid[1..].parse::<f64>().unwrap(), 2.0)),
            countries: vec![country.into()],
            types: vec![CITY.into()],
            population: pop,
        }
    }

    #[test]
    fn picks_the_most_populous_town_in_the_country() {
        let c = [
            town("Q2", "Q33", Some(5_000.0)),
            town("Q1", "Q33", Some(200_000.0)),
            town("Q3", "Q30", Some(9_000_000.0)),
        ];
        let p = pick(&c, Some("Q33"), None).unwrap();
        assert_eq!(p.qid, "Q1");
        assert_eq!(p.coordinates, (1.0, 2.0));
        assert!(!p.ambiguous);
        assert_eq!(p.others, vec!["Q2 label, Finland".to_string()]);
    }

    #[test]
    fn skips_candidates_that_are_not_towns_or_have_no_coordinates() {
        let mut lake = town("Q1", "Q33", Some(1.0));
        lake.types = vec!["Q23397".into()];
        let mut nowhere = town("Q2", "Q33", Some(1.0));
        nowhere.coordinates = None;
        assert_eq!(pick(&[lake, nowhere], Some("Q33"), None), None);
    }

    #[test]
    fn close_populations_or_no_populations_are_ambiguous() {
        let close = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", Some(60_000.0))];
        assert!(pick(&close, None, None).unwrap().ambiguous);
        let far = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", Some(40_000.0))];
        assert!(!pick(&far, None, None).unwrap().ambiguous);
        let none = [town("Q1", "Q33", None), town("Q2", "Q33", None)];
        let p = pick(&none, None, None).unwrap();
        assert_eq!(p.qid, "Q1");
        assert!(p.ambiguous);
    }

    #[test]
    fn a_populated_town_beside_an_unpopulated_one_is_not_ambiguous() {
        let c = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", None)];
        let p = pick(&c, None, None).unwrap();
        assert_eq!(p.qid, "Q1");
        assert!(!p.ambiguous);
    }

    #[test]
    fn equal_populations_keep_search_order() {
        let c = [town("Q7", "Q33", Some(5.0)), town("Q3", "Q33", Some(5.0))];
        assert_eq!(pick(&c, None, None).unwrap().qid, "Q7");
    }

    #[test]
    fn no_country_filter_when_none_given() {
        let c = [town("Q1", "Q33", Some(10.0)), town("Q3", "Q30", Some(9_000_000.0))];
        assert_eq!(pick(&c, None, None).unwrap().qid, "Q3");
    }

    #[test]
    fn others_are_capped_at_three() {
        let c: Vec<_> = (1..=6).map(|i| town(&format!("Q{i}"), "Q33", Some(1000.0 - i as f64))).collect();
        assert_eq!(pick(&c, None, None).unwrap().others.len(), 3);
    }
}
