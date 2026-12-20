//! Places found by AI runs: the built-in country list and the Wikidata
//! types that count as towns. Both come from `packaging/make_places_data.py`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::normalize::normalize_text;

/// Setting key: "1" means place lookups on Wikidata are on.
pub const KEY_PLACE_LOOKUPS: &str = "place_lookups_enabled";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Country {
    pub code: String,
    pub qid: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    names: Vec<String>,
}

struct Data {
    countries: Vec<Country>,
    by_name: HashMap<String, usize>,
    by_code: HashMap<String, usize>,
    by_qid: HashMap<String, usize>,
    town_types: HashSet<String>,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let countries: Vec<Country> =
            serde_json::from_str(include_str!("../data/countries.json")).expect("countries.json");
        let town_types: Vec<String> =
            serde_json::from_str(include_str!("../data/town_types.json")).expect("town_types.json");
        let mut by_code = HashMap::new();
        let mut by_qid = HashMap::new();
        // None marks a name shared by two countries: it matches neither.
        let mut names: HashMap<String, Option<usize>> = HashMap::new();
        for (i, c) in countries.iter().enumerate() {
            by_code.insert(c.code.to_lowercase(), i);
            by_qid.insert(c.qid.clone(), i);
            for name in &c.names {
                let key = normalize_text(name);
                if key.is_empty() {
                    continue;
                }
                match names.get(&key) {
                    Some(Some(j)) if *j != i => {
                        names.insert(key, None);
                    }
                    Some(_) => {}
                    None => {
                        names.insert(key, Some(i));
                    }
                }
            }
        }
        let by_name = names.into_iter().filter_map(|(k, v)| v.map(|i| (k, i))).collect();
        Data { countries, by_name, by_code, by_qid, town_types: town_types.into_iter().collect() }
    })
}

/// The country with this name in any language (label or alias), if exactly one has it.
pub fn country_by_name(name: &str) -> Option<&'static Country> {
    let d = data();
    d.by_name.get(&normalize_text(name)).map(|&i| &d.countries[i])
}

/// The country with this ISO 3166-1 alpha-2 code, ignoring case.
pub fn country_by_code(code: &str) -> Option<&'static Country> {
    let d = data();
    d.by_code.get(&code.trim().to_lowercase()).map(|&i| &d.countries[i])
}

pub fn country_by_qid(qid: &str) -> Option<&'static Country> {
    let d = data();
    d.by_qid.get(qid).map(|&i| &d.countries[i])
}

/// Whether this Wikidata type is a settlement or municipality, or a subclass of one.
pub fn is_town_type(qid: &str) -> bool {
    data().town_types.contains(qid)
}
