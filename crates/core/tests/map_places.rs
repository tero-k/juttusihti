use juttusihti_core::map_places::group_places;
use juttusihti_core::research::NewLocation;
use juttusihti_core::review::LocationRow;
use juttusihti_core::search::{SearchQuery, matching_ids};
use juttusihti_core::store::Store;
use juttusihti_core::*;

const OULU: (f64, f64) = (65.0121, 25.4651);

fn row(id: i64, article: i64, name: &str, coordinates: Option<(f64, f64)>) -> LocationRow {
    LocationRow {
        id,
        article_id: article,
        article_title: format!("Story {article}"),
        feed_name: "Kaleva".into(),
        // A higher article number is a newer story.
        effective_at: article * 1000,
        place_name: name.into(),
        country: None,
        found_country: None,
        coordinates,
        role: LocationRole::Event,
        evidence: Some(format!("evidence {id}")),
        coordinate_source: coordinates.map(|_| "wikidata:Q47048".into()),
        ambiguous: false,
        origin: Origin::Ai,
        status: Status::Suggested,
        lookup_note: None,
    }
}

#[test]
fn rows_with_the_same_coordinates_are_one_place() {
    let rows = [row(1, 1, "Oulu", Some(OULU)), row(2, 2, "Oulu", Some(OULU)), row(3, 3, "Oulussa", Some(OULU))];
    let places = group_places(&rows);
    assert_eq!(places.len(), 1);
    assert_eq!(places[0].name, "Oulu");
    assert_eq!(places[0].coordinates, Some(OULU));
    assert_eq!(places[0].coordinate_source.as_deref(), Some("wikidata:Q47048"));
    let mut ids = places[0].row_ids.clone();
    ids.sort();
    assert_eq!(ids, vec![1, 2, 3]);
    assert_eq!(places[0].stories.len(), 3);
}

#[test]
fn a_name_tie_goes_to_the_newest_row() {
    let rows = [row(1, 1, "Oulu", Some(OULU)), row(2, 2, "Oulussa", Some(OULU))];
    assert_eq!(group_places(&rows)[0].name, "Oulussa");
}

#[test]
fn same_name_different_coordinates_are_two_places() {
    let rows = [row(1, 1, "Springfield", Some((39.8, -89.6))), row(2, 2, "Springfield", Some((37.2, -93.3)))];
    let places = group_places(&rows);
    assert_eq!(places.len(), 2);
    assert!(places.iter().all(|p| p.row_ids.len() == 1));
}

#[test]
fn unplaced_rows_group_by_normalised_name() {
    let rows = [
        row(1, 1, "Pohjantie", None),
        row(2, 2, "pohjantie ", None),
        row(3, 3, "Aurora", None),
        row(4, 4, "Oulu", Some(OULU)),
    ];
    let places = group_places(&rows);
    let names: Vec<_> = places.iter().map(|p| (p.name.trim().to_lowercase(), p.row_ids.len())).collect();
    // Placed places first, then by name.
    assert_eq!(names, vec![("oulu".into(), 1), ("aurora".into(), 1), ("pohjantie".into(), 2)]);
    assert_eq!(places[2].coordinates, None);
}

#[test]
fn unplaced_places_with_one_name_in_two_countries_stay_apart() {
    let with = |id, country: Option<&str>| {
        let mut r = row(id, id, "Lahti", None);
        r.country = country.map(Into::into);
        r
    };
    let places = group_places(&[with(1, Some("FI")), with(2, Some("SE")), with(3, None)]);
    assert_eq!(places.len(), 3);
    // One known country: the row without one belongs to it.
    let places = group_places(&[with(1, Some("FI")), with(3, None)]);
    assert_eq!((places.len(), places[0].country.as_deref()), (1, Some("FI")));
}

#[test]
fn a_placed_place_shows_the_country_it_was_found_in() {
    let mut r = row(1, 1, "Ruka", Some((66.2, 29.1)));
    r.found_country = Some("FI".into());
    assert_eq!(group_places(&[r.clone()])[0].country.as_deref(), Some("FI"));
    // Placed by hand: the AI's country may not hold there.
    r.found_country = None;
    r.country = Some("HR".into());
    assert_eq!(group_places(&[r])[0].country, None);
}

#[test]
fn one_article_with_two_roles_is_one_story() {
    let mut mentioned = row(2, 7, "Oulu", Some(OULU));
    mentioned.role = LocationRole::Mentioned;
    let mut first = row(1, 7, "Oulu", Some(OULU));
    first.evidence = None;
    let places = group_places(&[first, mentioned]);
    let stories = &places[0].stories;
    assert_eq!(stories.len(), 1);
    assert_eq!(stories[0].roles, vec![LocationRole::Event, LocationRole::Mentioned]);
    assert_eq!(stories[0].row_ids, vec![1, 2]);
    assert_eq!(stories[0].evidence.as_deref(), Some("evidence 2"), "the first non-empty evidence");
}

#[test]
fn stories_are_newest_first_and_status_needs_all_rows_confirmed() {
    let mut a = row(1, 1, "Oulu", Some(OULU));
    a.status = Status::Confirmed;
    let mut b = row(2, 2, "Oulu", Some(OULU));
    b.status = Status::Confirmed;
    let places = group_places(&[a, b, row(3, 2, "Oulu", Some(OULU)), row(4, 3, "Oulu", Some(OULU))]);
    let stories: Vec<_> = places[0].stories.iter().map(|s| (s.article_id, s.status)).collect();
    assert_eq!(stories, vec![(3, Status::Suggested), (2, Status::Suggested), (1, Status::Confirmed)]);
}

#[test]
fn place_is_confirmed_only_when_every_row_is() {
    let mut a = row(1, 1, "Oulu", Some(OULU));
    a.status = Status::Confirmed;
    assert!(group_places(std::slice::from_ref(&a))[0].confirmed);
    assert!(!group_places(&[a, row(2, 2, "Oulu", Some(OULU))])[0].confirmed);
}

#[test]
fn place_role_is_the_most_common_role() {
    let mut a = row(1, 1, "Oulu", Some(OULU));
    a.role = LocationRole::Mentioned;
    let mut b = row(2, 2, "Oulu", Some(OULU));
    b.role = LocationRole::Mentioned;
    let places = group_places(&[a, b, row(3, 3, "Oulu", Some(OULU))]);
    assert_eq!(places[0].role, LocationRole::Mentioned);
}

fn store_with_rows(n: usize) -> (Store, i64, Vec<i64>) {
    let mut s = Store::open_in_memory().unwrap();
    let feed = s
        .add_feed(&NewFeed { url: "https://a.example/rss".into(), title: "Kaleva".into(), ..Default::default() })
        .unwrap();
    s.ingest(
        feed,
        &[NewArticle {
            guid: "1".into(),
            url: None,
            title: "Tulva".into(),
            summary: None,
            content: None,
            author: None,
            published_at: Some(1_790_812_800),
            terms: vec![],
        }],
    )
    .unwrap();
    let article = matching_ids(s.conn(), &SearchQuery::default(), 10).unwrap()[0];
    let ids = (0..n)
        .map(|_| {
            s.add_location(
                article,
                &NewLocation {
                    place_name: "Oulu".into(),
                    country: None,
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
        })
        .collect();
    (s, article, ids)
}

fn state(s: &Store, id: i64) -> (String, Option<f64>, Option<String>) {
    s.conn()
        .query_row("SELECT status, latitude, coordinate_source FROM article_locations WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
}

#[test]
fn bulk_actions_skip_rejected_rows() {
    let (mut s, _, ids) = store_with_rows(3);
    s.decide_location(ids[1], Status::Confirmed).unwrap();
    s.decide_location(ids[2], Status::Rejected).unwrap();

    assert_eq!(s.confirm_locations(&ids).unwrap(), 1);
    assert_eq!(state(&s, ids[0]).0, "confirmed");
    assert_eq!(state(&s, ids[2]).0, "rejected");

    assert!(s.set_locations_coordinates(&ids, Some((91.0, 0.0))).is_err());
    assert_eq!(s.set_locations_coordinates(&ids, Some(OULU)).unwrap(), 2);
    assert_eq!(state(&s, ids[0]), ("confirmed".into(), Some(OULU.0), Some("user".into())));
    assert_eq!(state(&s, ids[2]), ("rejected".into(), None, None));

    assert_eq!(s.set_locations_coordinates(&ids, None).unwrap(), 2);
    assert_eq!(state(&s, ids[1]), ("confirmed".into(), None, Some("cleared".into())));
    assert!(s.locations(None, 10).unwrap().iter().all(|r| r.found_country.is_none()));
    assert_eq!(state(&s, ids[2]), ("rejected".into(), None, None));

    assert_eq!(s.reject_locations(&ids[..2]).unwrap(), 2);
    assert_eq!(state(&s, ids[0]).0, "rejected");
    assert_eq!(state(&s, ids[1]).0, "rejected");
}

#[test]
fn locations_carry_feed_name_and_date() {
    let (s, article, _) = store_with_rows(1);
    let rows = s.locations(None, 10).unwrap();
    assert_eq!((rows[0].article_id, rows[0].feed_name.as_str()), (article, "Kaleva"));
    assert_eq!(rows[0].effective_at, 1_790_812_800);
}
