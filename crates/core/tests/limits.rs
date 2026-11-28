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
fn group_limit_overrides_detail() {
    let s = Store::open_in_memory().unwrap();
    let g = s.create_group("Sport").unwrap();
    s.set_group_limit(g, Some(2)).unwrap();
    let fill = s.fill().unwrap().of(Some(g));
    assert_eq!((fill.limit, fill.own_limit), (2, Some(2)));
    assert!(matches!(s.set_group_limit(g, Some(0)), Err(Error::Invalid(_))));
    assert!(matches!(s.set_group_limit(g, Some(51)), Err(Error::Invalid(_))));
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
