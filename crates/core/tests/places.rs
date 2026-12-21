use juttusihti_core::places::{self, SavedPlace};
use juttusihti_core::research::NewLocation;
use juttusihti_core::search::{SearchQuery, matching_ids};
use juttusihti_core::store::Store;
use juttusihti_core::*;

#[test]
fn finds_countries_by_any_language_name() {
    assert_eq!(places::country_by_name("Ruotsi").unwrap().code, "SE");
    assert_eq!(places::country_by_name("sverige").unwrap().code, "SE");
    assert_eq!(places::country_by_name(" Suomi ").unwrap().code, "FI");
    assert!(places::country_by_name("Oulu").is_none());
}

#[test]
fn finds_countries_by_code_and_qid() {
    assert_eq!(places::country_by_code("fi").unwrap().qid, "Q33");
    assert!(places::country_by_code("XX").is_none());
    assert_eq!(places::country_by_qid("Q34").unwrap().code, "SE");
}

#[test]
fn knows_town_types() {
    assert!(places::is_town_type("Q515"));
    assert!(places::is_town_type("Q532"));
    assert!(!places::is_town_type("Q16970")); // church building
    assert!(!places::is_town_type("Q23397")); // lake
}

#[test]
fn a_label_beats_other_countries_aliases() {
    assert_eq!(places::country_by_name("China").unwrap().code, "CN");
    assert_eq!(places::country_by_name("Kiina").unwrap().code, "CN");
    // "Congo" is the label of CG and only an alias of CD.
    assert_eq!(places::country_by_name("Congo").unwrap().code, "CG");
    assert_eq!(places::country_by_name("Taiwan").unwrap().code, "TW");
}

#[test]
fn ambiguous_names_and_codes_match_no_name() {
    assert!(places::country_by_name("AND").is_none());
    assert!(places::country_by_name("fi").is_none());
}

fn store_with_article() -> (Store, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let f =
        s.add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "F".into(), ..Default::default() }).unwrap();
    let e = NewArticle {
        guid: "1".into(),
        url: Some("https://f.example/1".into()),
        title: "Artikkeli".into(),
        summary: None,
        content: None,
        author: None,
        published_at: Some(1_790_812_800),
        terms: vec![],
    };
    s.ingest(f, &[e]).unwrap();
    let id = matching_ids(s.conn(), &SearchQuery::default(), 10).unwrap()[0];
    (s, id)
}

fn add(s: &Store, article: i64, name: &str) -> i64 {
    s.add_location(
        article,
        &NewLocation {
            place_name: name.into(),
            country: Some("FI".into()),
            coordinates: None,
            role: LocationRole::Event,
            evidence: None,
            confidence: None,
            coordinate_source: None,
            ambiguous: false,
            lookup_name: None,
            town: None,
            language: None,
        },
        Origin::Ai,
    )
    .unwrap()
}

fn row(s: &Store, id: i64) -> (Option<f64>, Option<String>, String, bool, Option<String>) {
    s.conn()
        .query_row(
            "SELECT latitude, coordinate_source, status, ambiguous, lookup_note FROM article_locations WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
}

#[test]
fn pending_places_skip_placed_cleared_user_and_rejected() {
    let (s, a) = store_with_article();
    let plain = add(&s, a, "Oulu");
    let user = add(&s, a, "Kemi");
    let cleared = add(&s, a, "Tornio");
    let rejected = add(&s, a, "Rovaniemi");
    let not_found = add(&s, a, "Xyzzy");
    s.set_location_coordinates(user, Some((65.0, 25.5))).unwrap();
    s.set_location_coordinates(cleared, None).unwrap();
    s.decide_location(rejected, Status::Rejected).unwrap();
    assert!(s.apply_place(not_found, None, "not-found", false, None, None).unwrap());
    let ids: Vec<i64> = s.pending_places(200).unwrap().iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![plain, not_found]);
    assert_eq!(s.pending_places(1).unwrap().len(), 1);
    // Only the place never looked up counts; the not-found one waits for its retry.
    assert_eq!(s.count_places_to_look_up().unwrap(), 1);
}

#[test]
fn apply_place_never_overwrites_a_users_decision() {
    let (s, a) = store_with_article();
    let placed = add(&s, a, "Oulu");
    let cleared = add(&s, a, "Tornio");
    let rejected = add(&s, a, "Kemi");
    s.set_location_coordinates(placed, Some((1.0, 2.0))).unwrap();
    s.set_location_coordinates(cleared, None).unwrap();
    s.decide_location(rejected, Status::Rejected).unwrap();
    for id in [placed, cleared, rejected] {
        assert!(!s.apply_place(id, Some((65.0, 25.5)), "wikidata:Q3315", false, None, None).unwrap());
    }
    let (lat, src, _, _, _) = row(&s, placed);
    assert_eq!((lat, src.as_deref()), (Some(1.0), Some("user")));
    let (lat, src, _, _, _) = row(&s, cleared);
    assert_eq!((lat, src.as_deref()), (None, Some("cleared")));
    assert_eq!(row(&s, rejected).1, None);
}

#[test]
fn apply_place_keeps_status_suggested() {
    let (s, a) = store_with_article();
    let id = add(&s, a, "Oulu");
    assert!(
        s.apply_place(id, Some((65.0, 25.5)), "wikidata:Q3315", true, Some("Also possible: Oulu, Texas"), None)
            .unwrap()
    );
    let (lat, src, status, amb, note) = row(&s, id);
    assert_eq!(lat, Some(65.0));
    assert_eq!(src.as_deref(), Some("wikidata:Q3315"));
    assert_eq!(status, "suggested");
    assert!(amb);
    assert_eq!(note.as_deref(), Some("Also possible: Oulu, Texas"));
    assert!(s.pending_places(10).unwrap().is_empty());
}

#[test]
fn clearing_coordinates_marks_cleared() {
    let (s, a) = store_with_article();
    let id = add(&s, a, "Oulu");
    assert!(
        s.apply_place(id, Some((65.0, 25.5)), "wikidata:Q3315", true, Some("Also possible: Oulu, Texas"), None)
            .unwrap()
    );
    s.set_location_coordinates(id, None).unwrap();
    let (lat, src, _, amb, note) = row(&s, id);
    assert_eq!((lat, src.as_deref()), (None, Some("cleared")));
    assert!(!amb);
    assert_eq!(note, None);

    assert!(!s.apply_place(id, Some((1.0, 2.0)), "wikidata:Q1", true, None, None).unwrap());
    s.conn().execute("UPDATE article_locations SET lookup_note = 'x', ambiguous = 1 WHERE id = ?1", [id]).unwrap();
    s.set_location_coordinates(id, Some((65.0, 25.5))).unwrap();
    let (_, src, _, amb, note) = row(&s, id);
    assert_eq!(src.as_deref(), Some("user"));
    assert!(!amb);
    assert_eq!(note, None);
}

#[test]
fn pending_places_list_never_looked_up_before_not_found() {
    let (s, a) = store_with_article();
    let old_not_found = add(&s, a, "Xyzzy");
    let fresh = add(&s, a, "Oulu");
    assert!(s.apply_place(old_not_found, None, "not-found", false, None, None).unwrap());
    let ids: Vec<i64> = s.pending_places(200).unwrap().iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![fresh, old_not_found]);
    assert_eq!(s.pending_places(1).unwrap()[0].id, fresh);
}

fn saved(query: &str, looked_up_at: i64) -> SavedPlace {
    SavedPlace {
        query: query.into(),
        country: "FI".into(),
        coordinates: Some((65.0, 25.5)),
        source: "wikidata:Q3315".into(),
        ambiguous: false,
        note: None,
        found_country: Some("FI".into()),
        looked_up_at,
    }
}

fn last_mentioned(s: &Store, query: &str) -> i64 {
    s.conn().query_row("SELECT last_mentioned_at FROM saved_places WHERE query = ?1", [query], |r| r.get(0)).unwrap()
}

#[test]
fn saved_places_round_trip_and_bump_on_use() {
    let (s, _) = store_with_article();
    let p = saved("oulu", 1000);
    s.save_place(&p).unwrap();
    assert_eq!(s.saved_place("oulu", "FI").unwrap(), Some(p));
    assert_eq!(s.saved_place("oulu", "SE").unwrap(), None);
    s.conn().execute("UPDATE saved_places SET last_mentioned_at = 5", []).unwrap();
    s.touch_saved_place("oulu", "FI").unwrap();
    assert!(last_mentioned(&s, "oulu") >= now() - 5);
    assert_eq!(s.saved_place("oulu", "FI").unwrap().unwrap().looked_up_at, 1000);
}

#[test]
fn prune_removes_only_long_unused_saved_places() {
    let (s, a) = store_with_article();
    let loc = add(&s, a, "Oulu");
    s.apply_place(loc, Some((65.0, 25.5)), "wikidata:Q3315", false, None, None).unwrap();
    s.save_place(&saved("old", 1)).unwrap();
    s.save_place(&saved("recent", 1)).unwrap();
    let day = 86_400;
    s.conn()
        .execute("UPDATE saved_places SET last_mentioned_at = ?1 WHERE query = 'old'", [now() - 181 * day])
        .unwrap();
    s.conn()
        .execute("UPDATE saved_places SET last_mentioned_at = ?1 WHERE query = 'recent'", [now() - 179 * day])
        .unwrap();
    assert_eq!(s.prune_saved_places(180).unwrap(), 1);
    assert!(s.saved_place("old", "FI").unwrap().is_none());
    assert!(s.saved_place("recent", "FI").unwrap().is_some());
    assert_eq!(row(&s, loc).0, Some(65.0));
}

#[test]
fn countries_have_an_english_name() {
    assert_eq!(places::country_by_code("FI").unwrap().en, "Finland");
    assert_eq!(places::country_by_code("US").unwrap().en, "United States");
}

#[test]
fn a_sites_country_comes_from_its_address() {
    let code = |url| places::country_of_site(url).map(|c| c.code.as_str());
    assert_eq!(code("https://yle.fi/rss/tuoreimmat"), Some("FI"));
    assert_eq!(code("https://www.bbc.co.uk:443/news"), Some("GB"));
    assert_eq!(code("https://www.svt.se"), Some("SE"));
    for none in [
        "https://news.example/rss",
        "https://cnn.com",
        "https://tech.io/feed",
        "https://x.ai",
        "https://10.0.0.1/a",
        "",
    ] {
        assert_eq!(code(none), None, "{none}");
    }
}

#[test]
fn countries_have_a_language_to_search_in() {
    assert_eq!(places::language_of_country("FI"), Some("fi"));
    assert_eq!(places::language_of_country("SE"), Some("sv"));
    assert_eq!(places::language_of_country("CH"), None, "no single main language");
}

#[test]
fn pending_places_know_their_country_or_the_sites() {
    let (s, a) = store_with_article();
    let bare = |name: &str| {
        let id = add(&s, a, name);
        s.conn().execute("UPDATE article_locations SET country = NULL WHERE id = ?1", [id]).unwrap();
        id
    };
    add(&s, a, "Ruka");
    let same_name = bare("ruka");
    let unknown = bare("Levi");
    // Two countries for one name: neither is assumed.
    add(&s, a, "Lahti");
    let other = add(&s, a, "Lahti");
    s.conn().execute("UPDATE article_locations SET country = 'SE' WHERE id = ?1", [other]).unwrap();
    let torn = bare("Lahti");
    s.conn().execute("UPDATE feeds SET site_url = 'https://yle.fi/'", []).unwrap();
    let pending = s.pending_places(20).unwrap();
    let get = |id| pending.iter().find(|p| p.id == id).unwrap();
    assert_eq!(get(same_name).country.as_deref(), Some("FI"));
    assert_eq!((get(unknown).country.as_deref(), get(unknown).home.as_deref()), (None, Some("FI")));
    assert_eq!(get(torn).country, None);
}
