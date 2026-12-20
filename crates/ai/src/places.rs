//! Looks up towns on Wikidata and picks the right one. Only the place name and
//! the language to search in are sent; the country is used locally to choose
//! among the results. Requests go one at a time, with `maxlag`, gzip and
//! back-off, as Wikidata's API etiquette asks.

use std::time::Duration;

use juttusihti_core::places::is_town_type;
use serde_json::Value;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_OTHERS: usize = 3;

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
    /// Labels of other qualifying candidates, at most 3.
    pub others: Vec<String>,
}

/// The most populous town among `candidates` (in the country, when given).
/// Equal or missing populations keep Wikidata's search order.
pub fn pick(candidates: &[Candidate], country_qid: Option<&str>) -> Option<Pick> {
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
    let (first, coordinates) = *qualifying.first()?;
    let ambiguous = match qualifying.get(1) {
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
        .map(|(c, _)| c.label.clone().unwrap_or_else(|| c.qid.clone()))
        .collect();
    Some(Pick { qid: first.qid.clone(), coordinates, ambiguous, others })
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

    /// QIDs matching `query`, in Wikidata's ranking order.
    pub async fn search(&self, query: &str, lang: &str) -> Result<Vec<String>, String> {
        let mut url = self.url()?;
        url.query_pairs_mut()
            .append_pair("action", "wbsearchentities")
            .append_pair("search", query)
            .append_pair("language", lang)
            .append_pair("type", "item")
            .append_pair("limit", "10")
            .append_pair("format", "json")
            .append_pair("maxlag", "5");
        let v = self.get_json(url).await?;
        Ok(v.get("search")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("id").and_then(Value::as_str).map(str::to_string))
            .collect())
    }

    /// Coordinates, country, types, population and label for each of `qids`.
    pub async fn candidates(&self, qids: &[String], lang: &str) -> Result<Vec<Candidate>, String> {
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
        Ok(qids
            .iter()
            .filter_map(|qid| entities?.get(qid).map(|e| parse_candidate(qid, e, lang)))
            .collect())
    }

    fn url(&self) -> Result<url::Url, String> {
        url::Url::parse(&self.base).map_err(|_| "invalid Wikidata address".to_string())
    }

    /// GET with retries on maxlag, rate limits, 429 and 503. Errors never carry the URL.
    async fn get_json(&self, url: url::Url) -> Result<Value, String> {
        let mut attempt = 0;
        loop {
            let (status, retry_after, body) = self.get(url.clone()).await?;
            let json: Option<Value> = serde_json::from_slice(&body).ok();
            let error_code = json
                .as_ref()
                .and_then(|v| v.get("error"))
                .map(|e| e.get("code").and_then(Value::as_str).unwrap_or("unknown").to_string());
            let retryable = matches!(status, 429 | 503) || matches!(error_code.as_deref(), Some("maxlag" | "ratelimited"));
            if retryable {
                let Some(&step) = self.backoff.get(attempt) else {
                    return Err("Wikidata is busy; giving up for now".into());
                };
                tokio::time::sleep(retry_after.map_or(step, |d| d.min(MAX_RETRY_AFTER))).await;
                attempt += 1;
                continue;
            }
            if let Some(code) = error_code {
                return Err(format!("Wikidata error: {code}"));
            }
            if !(200..300).contains(&status) {
                return Err(format!("request failed with HTTP {status}"));
            }
            return json.ok_or_else(|| "unreadable Wikidata reply".to_string());
        }
    }

    async fn get(&self, url: url::Url) -> Result<(u16, Option<Duration>, Vec<u8>), String> {
        let mut resp = self.http.get(url).send().await.map_err(|e| e.without_url().to_string())?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| e.without_url().to_string())? {
            if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                return Err("response too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, retry_after, bytes))
    }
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
    statements(entity, prop)
        .filter_map(|s| value_of(s)?.get("id")?.as_str().map(str::to_string))
        .collect()
}

fn parse_candidate(qid: &str, entity: &Value, lang: &str) -> Candidate {
    let label = |l: &str| {
        entity.get("labels")?.get(l)?.get("value")?.as_str().map(str::to_string).filter(|s| !s.is_empty())
    };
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
            coordinates: Some((1.0, 2.0)),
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
        let p = pick(&c, Some("Q33")).unwrap();
        assert_eq!(p.qid, "Q1");
        assert_eq!(p.coordinates, (1.0, 2.0));
        assert!(!p.ambiguous);
        assert_eq!(p.others, vec!["Q2 label".to_string()]);
    }

    #[test]
    fn skips_candidates_that_are_not_towns_or_have_no_coordinates() {
        let mut lake = town("Q1", "Q33", Some(1.0));
        lake.types = vec!["Q23397".into()];
        let mut nowhere = town("Q2", "Q33", Some(1.0));
        nowhere.coordinates = None;
        assert_eq!(pick(&[lake, nowhere], Some("Q33")), None);
    }

    #[test]
    fn close_populations_or_no_populations_are_ambiguous() {
        let close = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", Some(60_000.0))];
        assert!(pick(&close, None).unwrap().ambiguous);
        let far = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", Some(40_000.0))];
        assert!(!pick(&far, None).unwrap().ambiguous);
        let none = [town("Q1", "Q33", None), town("Q2", "Q33", None)];
        let p = pick(&none, None).unwrap();
        assert_eq!(p.qid, "Q1");
        assert!(p.ambiguous);
    }

    #[test]
    fn a_populated_town_beside_an_unpopulated_one_is_not_ambiguous() {
        let c = [town("Q1", "Q33", Some(100_000.0)), town("Q2", "Q33", None)];
        let p = pick(&c, None).unwrap();
        assert_eq!(p.qid, "Q1");
        assert!(!p.ambiguous);
    }

    #[test]
    fn equal_populations_keep_search_order() {
        let c = [town("Q7", "Q33", Some(5.0)), town("Q3", "Q33", Some(5.0))];
        assert_eq!(pick(&c, None).unwrap().qid, "Q7");
    }

    #[test]
    fn no_country_filter_when_none_given() {
        let c = [town("Q1", "Q33", Some(10.0)), town("Q3", "Q30", Some(9_000_000.0))];
        assert_eq!(pick(&c, None).unwrap().qid, "Q3");
    }

    #[test]
    fn others_are_capped_at_three() {
        let c: Vec<_> = (1..=6).map(|i| town(&format!("Q{i}"), "Q33", Some(1000.0 - i as f64))).collect();
        assert_eq!(pick(&c, None).unwrap().others.len(), 3);
    }
}
