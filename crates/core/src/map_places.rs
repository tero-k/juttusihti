//! Groups the location rows of articles into places for the map: one place
//! per point (or per name when it has no coordinates), with the stories that
//! tied the place to the news.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::normalize::normalize_text;
use crate::review::LocationRow;
use crate::{ArticleId, LocationRole, Status};

/// One article in a place, however many location rows it has there.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceStory {
    pub article_id: ArticleId,
    pub title: String,
    pub feed_name: String,
    pub effective_at: i64,
    pub roles: Vec<LocationRole>,
    /// Confirmed only when all of its rows are.
    pub status: Status,
    pub evidence: Option<String>,
    pub row_ids: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapPlace {
    /// The most common name among the rows.
    pub name: String,
    /// `(latitude, longitude)` when known.
    pub coordinates: Option<(f64, f64)>,
    pub coordinate_source: Option<String>,
    /// ISO code: where a lookup found it or, while it is not placed, what the AI said.
    pub country: Option<String>,
    pub ambiguous: bool,
    pub lookup_note: Option<String>,
    /// Every row is confirmed.
    pub confirmed: bool,
    /// The most common role among the rows.
    pub role: LocationRole,
    pub row_ids: Vec<i64>,
    /// Newest first.
    pub stories: Vec<PlaceStory>,
}

#[derive(PartialEq, Eq, Hash)]
enum Key {
    Point(u64, u64),
    Name(String, Option<String>),
}

fn upper(country: &Option<String>) -> Option<String> {
    country.as_deref().filter(|c| !c.is_empty()).map(str::to_ascii_uppercase)
}

/// `countries` holds the countries each unplaced name was given; a row without one joins the
/// others when there is only one.
fn key(row: &LocationRow, countries: &HashMap<String, HashSet<String>>) -> Key {
    match row.coordinates {
        // Adding 0.0 turns -0.0 into 0.0, which are the same point.
        Some((lat, lon)) => Key::Point((lat + 0.0).to_bits(), (lon + 0.0).to_bits()),
        None => {
            let name = normalize_text(&row.place_name);
            let only = || countries.get(&name).filter(|c| c.len() == 1).and_then(|c| c.iter().next().cloned());
            let country = upper(&row.country).or_else(only);
            Key::Name(name, country)
        }
    }
}

/// The most common item; ties go to the one seen first.
fn most_common<T: Eq + Hash + Copy>(items: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: HashMap<T, (usize, usize)> = HashMap::new();
    for (i, item) in items.enumerate() {
        counts.entry(item).or_insert((0, i)).0 += 1;
    }
    counts.into_iter().max_by_key(|(_, (n, first))| (*n, std::cmp::Reverse(*first))).map(|(item, _)| item)
}

/// Places in display order: those on the map first, then by name.
pub fn group_places(rows: &[LocationRow]) -> Vec<MapPlace> {
    let mut newest_first: Vec<&LocationRow> = rows.iter().collect();
    newest_first.sort_by_key(|r| (std::cmp::Reverse(r.effective_at), std::cmp::Reverse(r.article_id), r.id));

    let mut countries: HashMap<String, HashSet<String>> = HashMap::new();
    for row in rows.iter().filter(|r| r.coordinates.is_none()) {
        if let Some(c) = upper(&row.country) {
            countries.entry(normalize_text(&row.place_name)).or_default().insert(c);
        }
    }

    let mut index: HashMap<Key, usize> = HashMap::new();
    let mut groups: Vec<Vec<&LocationRow>> = Vec::new();
    for row in newest_first {
        let i = *index.entry(key(row, &countries)).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[i].push(row);
    }
    let mut places: Vec<MapPlace> = groups.iter().filter_map(|g| place(g)).collect();
    places.sort_by_cached_key(|p| (p.coordinates.is_none(), normalize_text(&p.name)));
    places
}

fn place(rows: &[&LocationRow]) -> Option<MapPlace> {
    let first = rows.first()?;
    Some(MapPlace {
        name: most_common(rows.iter().map(|r| r.place_name.as_str()))?.to_string(),
        coordinates: first.coordinates,
        coordinate_source: first.coordinate_source.clone(),
        country: match first.coordinates {
            Some(_) => rows.iter().find_map(|r| upper(&r.found_country)),
            None => rows.iter().find_map(|r| upper(&r.country)),
        },
        ambiguous: rows.iter().any(|r| r.ambiguous),
        lookup_note: rows.iter().find_map(|r| r.lookup_note.clone()),
        confirmed: rows.iter().all(|r| r.status == Status::Confirmed),
        role: most_common(rows.iter().map(|r| r.role))?,
        row_ids: rows.iter().map(|r| r.id).collect(),
        stories: stories(rows),
    })
}

/// One story per article; an article's rows are next to each other in `rows`.
fn stories(rows: &[&LocationRow]) -> Vec<PlaceStory> {
    rows.chunk_by(|a, b| a.article_id == b.article_id)
        .map(|rows| {
            let first = rows[0];
            let mut roles = Vec::new();
            for r in rows {
                if !roles.contains(&r.role) {
                    roles.push(r.role);
                }
            }
            PlaceStory {
                article_id: first.article_id,
                title: first.article_title.clone(),
                feed_name: first.feed_name.clone(),
                effective_at: first.effective_at,
                roles,
                status: if rows.iter().all(|r| r.status == Status::Confirmed) {
                    Status::Confirmed
                } else {
                    Status::Suggested
                },
                evidence: rows.iter().filter_map(|r| r.evidence.clone()).find(|e| !e.trim().is_empty()),
                row_ids: rows.iter().map(|r| r.id).collect(),
            }
        })
        .collect()
}
