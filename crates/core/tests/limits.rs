use juttusihti_core::category_limits::Detail;
use juttusihti_core::store::Store;
use juttusihti_core::*;

/// A group holding `n` new categories.
fn group_with(s: &mut Store, name: &str, n: usize) -> (i64, Vec<i64>) {
    let g = s.create_group(name).unwrap();
    let ids = (0..n)
        .map(|i| {
            let c = s.create_category(&format!("{name}{i}")).unwrap();
            s.move_category(c, Some(g), i).unwrap();
            c
        })
        .collect();
    (g, ids)
}

#[test]
fn detail_defaults_to_balanced_and_round_trips() {
    let s = Store::open_in_memory().unwrap();
    assert_eq!(s.category_detail().unwrap(), Detail::Balanced);
    assert_eq!(s.category_detail().unwrap().limit(), 8);
    s.set_category_detail(Detail::Simple).unwrap();
    assert_eq!(s.category_detail().unwrap(), Detail::Simple);
    assert_eq!(s.category_detail().unwrap().limit(), 4);
    s.set_setting("category_detail", "nonsense").unwrap();
    assert_eq!(s.category_detail().unwrap(), Detail::Balanced);
}

#[test]
fn custom_detail_round_trips_and_is_checked() {
    let s = Store::open_in_memory().unwrap();
    s.set_category_detail(Detail::Custom(10)).unwrap();
    assert_eq!(s.category_detail().unwrap(), Detail::Custom(10));
    assert_eq!(s.category_detail().unwrap().limit(), 10);
    assert_eq!(s.fill().unwrap().ungrouped.limit, 10);
    assert!(matches!(s.set_category_detail(Detail::Custom(0)), Err(Error::Invalid(_))));
    assert_eq!(s.category_detail().unwrap(), Detail::Custom(10), "a refused value saves nothing");
    s.set_category_detail(Detail::Custom(500)).unwrap();
    assert_eq!(s.category_detail().unwrap().limit(), 500, "no upper cap");
    s.set_category_detail(Detail::Custom(10)).unwrap();
    for raw in ["0", "-3", "99999999999", ""] {
        s.set_setting("category_detail", raw).unwrap();
        assert_eq!(s.category_detail().unwrap(), Detail::Balanced, "{raw:?}");
    }
    s.set_setting("category_detail", "simple").unwrap();
    assert_eq!(s.category_detail().unwrap(), Detail::Simple);
}

#[test]
fn a_custom_level_limits_moves() {
    let mut s = Store::open_in_memory().unwrap();
    s.set_category_detail(Detail::Custom(3)).unwrap();
    let (g, _) = group_with(&mut s, "Sport", 3);
    let extra = s.create_category("Extra").unwrap();
    let err = s.move_category(extra, Some(g), 0).unwrap_err();
    assert!(matches!(err, Error::GroupFull { count: 3, limit: 3, .. }), "{err:?}");
}

#[test]
fn group_limit_overrides_detail() {
    let s = Store::open_in_memory().unwrap();
    let g = s.create_group("Sport").unwrap();
    s.set_group_limit(g, Some(2)).unwrap();
    let fill = s.fill().unwrap().of(Some(g));
    assert_eq!((fill.limit, fill.own_limit), (2, Some(2)));
    assert!(matches!(s.set_group_limit(g, Some(0)), Err(Error::Invalid(_))));
    assert!(matches!(s.set_group_limit(g, Some(51)), Ok(())));
    assert_eq!(s.fill().unwrap().of(Some(g)).limit, 51, "no upper cap");
    s.set_group_limit(g, Some(2)).unwrap();
    assert!(matches!(s.set_group_limit(g + 100, Some(3)), Err(Error::NotFound)));
    s.set_group_limit(g, None).unwrap();
    assert_eq!(s.fill().unwrap().of(Some(g)).limit, 8);
}

#[test]
fn moving_into_a_full_group_is_refused() {
    let mut s = Store::open_in_memory().unwrap();
    s.set_category_detail(Detail::Simple).unwrap();
    let (g, ids) = group_with(&mut s, "Sport", 4);
    let extra = s.create_category("Extra").unwrap();
    let err = s.move_category(extra, Some(g), 0).unwrap_err();
    assert!(matches!(err, Error::GroupFull { count: 4, limit: 4, .. }), "{err:?}");
    assert_eq!(err.to_string(), "Sport is full (4 of 4)");
    s.move_category(ids[3], Some(g), 0).unwrap();
}

#[test]
fn ungrouped_is_not_limited_for_the_user() {
    let mut s = Store::open_in_memory().unwrap();
    s.set_category_detail(Detail::Simple).unwrap();
    for i in 0..10 {
        s.create_category(&format!("Loose{i}")).unwrap();
    }
    let (g, _) = group_with(&mut s, "Sport", 4);
    s.delete_group(g).unwrap();
    assert_eq!(s.category_tree().unwrap().ungrouped.len(), 14);
}

#[test]
fn lowering_the_level_changes_nothing() {
    let mut s = Store::open_in_memory().unwrap();
    s.set_category_detail(Detail::Detailed).unwrap();
    let (g, ids) = group_with(&mut s, "Sport", 12);
    let other = s.create_group("Other").unwrap();
    let before = s.category_tree().unwrap();
    s.set_category_detail(Detail::Simple).unwrap();
    assert_eq!(s.category_tree().unwrap(), before);
    let fill = s.fill().unwrap();
    assert!(fill.of(Some(g)).over());
    assert_eq!(fill.over_groups(), [Some(g)]);
    s.move_category(ids[0], Some(other), 0).unwrap();
}

fn articles_in(s: &mut Store, guids: &[&str]) -> Vec<i64> {
    let f =
        s.add_feed(&NewFeed { url: "https://a.example/rss".into(), title: "A".into(), ..Default::default() }).unwrap();
    let entries: Vec<NewArticle> = guids
        .iter()
        .map(|g| NewArticle {
            guid: (*g).into(),
            url: Some(format!("https://news.example/{g}")),
            title: format!("Title {g}"),
            summary: Some("Body".into()),
            content: None,
            author: None,
            published_at: Some(1_790_812_800),
            terms: vec![],
        })
        .collect();
    s.ingest(f, &entries).unwrap();
    guids
        .iter()
        .map(|g| s.conn().query_row("SELECT id FROM articles WHERE guid = ?1", [g], |r| r.get(0)).unwrap())
        .collect()
}

fn ai_of(s: &Store, article: i64) -> Option<i64> {
    s.conn()
        .query_row("SELECT ai_category_id FROM article_categories WHERE article_id = ?1", [article], |r| r.get(0))
        .ok()
        .flatten()
}

#[test]
fn ai_does_not_create_a_category_in_a_full_group() {
    use juttusihti_core::categories::{AiCategory, ApplyStats};
    let mut s = Store::open_in_memory().unwrap();
    let ids = articles_in(&mut s, &["a", "b", "c"]);
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    s.set_category_detail(Detail::Simple).unwrap();
    let (g, in_group) = group_with(&mut s, "Sport", 4);
    for i in 0..4 {
        s.create_category(&format!("Loose{i}")).unwrap();
    }
    let ai = |n: &str, group| Some(AiCategory { name: n.into(), group });
    let results = vec![(a, ai("Brand new", Some(g))), (b, ai("Sport0", Some(g))), (c, ai("Also new", None))];
    let stats = s.apply_article_categories(&results, &[a, b, c]).unwrap();
    assert_eq!(stats, ApplyStats { categorized: 1, new_categories: 0, left_full: 2 });
    assert_eq!((ai_of(&s, a), ai_of(&s, b), ai_of(&s, c)), (None, Some(in_group[0]), None));
    let checked: i64 = s.conn().query_row("SELECT COUNT(*) FROM category_ai_checks", [], |r| r.get(0)).unwrap();
    assert_eq!(checked, 3);
    let made: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM categories WHERE name IN ('Brand new', 'Also new')", [], |r| r.get(0))
        .unwrap();
    assert_eq!(made, 0);
}

#[test]
fn ai_counts_what_it_created_in_the_same_run() {
    use juttusihti_core::categories::AiCategory;
    let mut s = Store::open_in_memory().unwrap();
    let ids = articles_in(&mut s, &["a", "b"]);
    let g = s.create_group("Sport").unwrap();
    s.set_group_limit(g, Some(1)).unwrap();
    let ai = |n: &str| Some(AiCategory { name: n.into(), group: Some(g) });
    let stats = s.apply_article_categories(&[(ids[0], ai("One")), (ids[1], ai("Two"))], &ids).unwrap();
    assert_eq!((stats.categorized, stats.new_categories, stats.left_full), (1, 1, 1));
}
