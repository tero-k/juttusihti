//! Places found by AI runs: the built-in country list and the Wikidata
//! types that count as towns. Both come from `packaging/make_places_data.py`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use rusqlite::{OptionalExtension, params};
use serde::Deserialize;

use crate::normalize::normalize_text;
use crate::store::Store;
use crate::{Result, now};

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
    #[serde(default)]
    aliases: Vec<String>,
}

struct Data {
    countries: Vec<Country>,
    by_name: HashMap<String, usize>,
    by_code: HashMap<String, usize>,
    by_qid: HashMap<String, usize>,
    town_types: HashSet<String>,
}

/// Two or three ASCII letters, like "FI", "fi" or "AND": a code, not a name.
fn is_code_like(s: &str) -> bool {
    (2..=3).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic())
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
        // A name that is the label of exactly one country belongs to it, even if
        // other countries list it as an alias. Otherwise it needs exactly one
        // alias owner; anything else is ambiguous and matches no country.
        let mut label_owners: HashMap<String, HashSet<usize>> = HashMap::new();
        let mut alias_owners: HashMap<String, HashSet<usize>> = HashMap::new();
        for (i, c) in countries.iter().enumerate() {
            by_code.insert(c.code.to_lowercase(), i);
            by_qid.insert(c.qid.clone(), i);
            for name in &c.names {
                let key = normalize_text(name);
                if !key.is_empty() {
                    label_owners.entry(key).or_default().insert(i);
                }
            }
            for alias in c.aliases.iter().filter(|a| !is_code_like(a)) {
                let key = normalize_text(alias);
                if !key.is_empty() {
                    alias_owners.entry(key).or_default().insert(i);
                }
            }
        }
        let only = |owners: &HashSet<usize>| (owners.len() == 1).then(|| *owners.iter().next().unwrap());
        let mut names: HashMap<String, Option<usize>> = HashMap::new();
        for (key, owners) in &alias_owners {
            names.insert(key.clone(), only(owners));
        }
        for (key, owners) in &label_owners {
            names.insert(key.clone(), only(owners));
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

/// A place still waiting for a lookup.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingPlace {
    pub id: i64,
    pub name: String,
    pub lookup_name: Option<String>,
    pub town: Option<String>,
    pub country: Option<String>,
    pub language: Option<String>,
    /// `None` when never looked up, `not-found` when a lookup found nothing.
    pub coordinate_source: Option<String>,
}

/// A remembered lookup result, keyed by normalized query and country code.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedPlace {
    pub query: String,
    pub country: String,
    pub coordinates: Option<(f64, f64)>,
    pub source: String,
    pub ambiguous: bool,
    pub note: Option<String>,
    pub looked_up_at: i64,
}

impl Store {
    /// AI places that have no coordinates yet and were never decided by the
    /// user (not rejected, placed, or cleared), oldest first. Places that
    /// were not found earlier are included so they can be retried.
    pub fn pending_places(&self, limit: u32) -> Result<Vec<PendingPlace>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, place_name, lookup_name, town, country, language,
                    coordinate_source FROM article_locations
             WHERE status <> 'rejected' AND latitude IS NULL
               AND (coordinate_source IS NULL OR coordinate_source = 'not-found')
             ORDER BY coordinate_source IS NOT NULL, id LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            Ok(PendingPlace {
                id: r.get(0)?,
                name: r.get(1)?,
                lookup_name: r.get(2)?,
                town: r.get(3)?,
                country: r.get(4)?,
                language: r.get(5)?,
                coordinate_source: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Places never looked up: no coordinates and no recorded outcome.
    pub fn count_places_to_look_up(&self) -> Result<u32> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*) FROM article_locations
             WHERE status <> 'rejected' AND latitude IS NULL AND coordinate_source IS NULL",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn saved_place(&self, query: &str, country: &str) -> Result<Option<SavedPlace>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT query, country, latitude, longitude, source, ambiguous, note, looked_up_at
                 FROM saved_places WHERE query = ?1 AND country = ?2",
                params![query, country],
                |r| {
                    let (lat, lon): (Option<f64>, Option<f64>) = (r.get(2)?, r.get(3)?);
                    Ok(SavedPlace {
                        query: r.get(0)?,
                        country: r.get(1)?,
                        coordinates: lat.zip(lon),
                        source: r.get(4)?,
                        ambiguous: r.get(5)?,
                        note: r.get(6)?,
                        looked_up_at: r.get(7)?,
                    })
                },
            )
            .optional()?)
    }

    /// Stores a lookup result (replacing any earlier one) and marks it as
    /// mentioned now.
    pub fn save_place(&self, p: &SavedPlace) -> Result<()> {
        self.conn().execute(
            "INSERT INTO saved_places(query, country, latitude, longitude, source, ambiguous, note,
                                      looked_up_at, last_mentioned_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(query, country) DO UPDATE SET
                 latitude = excluded.latitude, longitude = excluded.longitude, source = excluded.source,
                 ambiguous = excluded.ambiguous, note = excluded.note,
                 looked_up_at = excluded.looked_up_at, last_mentioned_at = excluded.last_mentioned_at",
            params![
                p.query,
                p.country,
                p.coordinates.map(|c| c.0),
                p.coordinates.map(|c| c.1),
                p.source,
                p.ambiguous,
                p.note,
                p.looked_up_at,
                now()
            ],
        )?;
        Ok(())
    }

    /// Marks a saved place as mentioned now, keeping when it was looked up.
    pub fn touch_saved_place(&self, query: &str, country: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE saved_places SET last_mentioned_at = ?3 WHERE query = ?1 AND country = ?2",
            params![query, country, now()],
        )?;
        Ok(())
    }

    /// Records a lookup result on a location. Only places that are still
    /// pending are touched, so a user's decision is never overwritten; the
    /// status stays as it was. Returns whether the location was updated.
    pub fn apply_place(
        &self,
        location: i64,
        coordinates: Option<(f64, f64)>,
        source: &str,
        ambiguous: bool,
        note: Option<&str>,
    ) -> Result<bool> {
        let n = self.conn().execute(
            "UPDATE article_locations SET latitude = ?2, longitude = ?3, coordinate_source = ?4,
                    ambiguous = ?5, lookup_note = ?6
             WHERE id = ?1 AND status <> 'rejected' AND latitude IS NULL
               AND (coordinate_source IS NULL OR coordinate_source = 'not-found')",
            params![location, coordinates.map(|c| c.0), coordinates.map(|c| c.1), source, ambiguous, note],
        )?;
        Ok(n > 0)
    }

    /// Deletes saved places not mentioned for `unused_days` days. Coordinates
    /// already on locations are not affected.
    pub fn prune_saved_places(&self, unused_days: u32) -> Result<usize> {
        let cutoff = now() - i64::from(unused_days) * 86_400;
        Ok(self.conn().execute("DELETE FROM saved_places WHERE last_mentioned_at < ?1", [cutoff])?)
    }
}
