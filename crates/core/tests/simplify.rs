use juttusihti_core::categories::*;
use juttusihti_core::category_compare::{COMPARE_KIND, CompareDraft};
use juttusihti_core::category_history::HistoryKind;
use juttusihti_core::category_simplify::*;
use juttusihti_core::normalize::normalize_text;
use juttusihti_core::pricing::Provider;
use juttusihti_core::store::{ListFilter, Store};
use juttusihti_core::*;

fn entry(guid: &str, terms: &[&str]) -> NewArticle {
    NewArticle {
        guid: guid.into(),
        url: Some(format!("https://news.example/{guid}")),
        title: format!("Title {guid}"),
        summary: Some("Body".into()),
        content: None,
        author: None,
        published_at: Some(1_790_812_800),
        terms: terms.iter().map(|t| NewTerm { name: (*t).into(), scheme: String::new() }).collect(),
    }
}

fn feed(s: &mut Store) -> FeedId {
    s.add_feed(&NewFeed { url: "https://a.example/rss".into(), title: "A".into(), ..Default::default() }).unwrap()
}

/// A category placed straight into a group, past any limit.
fn cat(s: &Store, name: &str, group: Option<GroupId>) -> CategoryId {
    s.conn()
        .execute(
            "INSERT INTO categories(name, normalized, group_id, position, created_at)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position) + 1, 0) FROM categories WHERE group_id IS ?3), 0)",
            rusqlite::params![name, normalize_text(name), group],
        )
        .unwrap();
    s.conn().last_insert_rowid()
}

/// `n` new articles, each filed by hand under `category`.
fn articles(s: &mut Store, f: FeedId, category: CategoryId, n: usize) {
    let start: i64 = s.conn().query_row("SELECT COUNT(*) FROM articles", [], |r| r.get(0)).unwrap();
    let tag = format!("c{category}-{start}-");
    let entries: Vec<NewArticle> = (0..n).map(|i| entry(&format!("{tag}{i}"), &[])).collect();
    s.ingest(f, &entries).unwrap();
    let ids: Vec<ArticleId> = {
        let mut stmt = s.conn().prepare("SELECT id FROM articles WHERE guid LIKE ?1").unwrap();
        stmt.query_map([format!("{tag}%")], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    for a in ids {
        s.set_article_category(a, Some(category)).unwrap();
    }
}

fn count(s: &Store, category: CategoryId) -> u64 {
    s.category_counts(ListFilter::default()).unwrap().categories.get(&category).copied().unwrap_or(0)
}

fn n_categories(s: &Store) -> usize {
    s.categories().unwrap().len()
}

fn name_of(s: &Store, id: CategoryId) -> Option<String> {
    s.categories().unwrap().into_iter().find(|c| c.id == id).map(|c| c.name)
}

fn target(name: &str, members: &[CategoryId], ticked: bool) -> DraftTarget {
    DraftTarget { name: name.into(), members: members.to_vec(), ticked }
}

fn draft(group: Option<GroupId>, targets: Vec<DraftTarget>) -> SimplifyDraft {
    SimplifyDraft { groups: vec![DraftGroup { group, reason: String::new(), targets }] }
}

#[test]
fn input_lists_group_categories_with_terms() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s);
    let g = s.create_group("Urheilu").unwrap();
    let names = ["t1", "t2", "t3", "t4", "t5", "t6", "t7"];
    // t1 is carried by most articles, t7 by the fewest.
    let mut entries = Vec::new();
    for (i, t) in names.iter().enumerate() {
        for j in 0..(8 - i) {
            entries.push(entry(&format!("{t}-{j}"), &[t]));
        }
    }
    s.ingest(f, &entries).unwrap();
    let hockey = cat(&s, "Jääkiekko", Some(g));
    for t in names {
        let id: TermId = s.conn().query_row("SELECT id FROM feed_terms WHERE name = ?1", [t], |r| r.get(0)).unwrap();
        s.map_term(id, Some(hockey)).unwrap();
    }
    let hidden = cat(&s, "Hiihto", Some(g));
    s.set_category_hidden(hidden, true).unwrap();
    let loose = cat(&s, "Sekalaiset", None);

    let input = s.simplify_input(&[None, Some(g)]).unwrap();
    assert_eq!(input.groups.len(), 2);
    let u = &input.groups[0];
    assert_eq!(u.group, Some(g));
    assert_eq!(u.name, "Urheilu");
    assert_eq!(u.limit, 8);
    let h = u.categories.iter().find(|c| c.id == hockey).unwrap();
    assert_eq!(h.name, "Jääkiekko");
    assert_eq!(h.terms, ["t1", "t2", "t3", "t4", "t5"]);
    assert_eq!(h.terms.len(), TERMS_PER_CATEGORY);
    assert_eq!(h.articles, entries.len() as u64);
    assert!(!h.hidden);
    assert!(u.categories.iter().find(|c| c.id == hidden).unwrap().hidden);

    let none = &input.groups[1];
    assert_eq!(none.group, None);
    assert_eq!(none.name, "Ungrouped");
    assert!(none.categories.iter().any(|c| c.id == loose));
    assert!(none.categories.iter().all(|c| c.id != hockey));
}

fn c(id: CategoryId, name: &str, articles: u64) -> SimplifyCategory {
    SimplifyCategory { id, name: name.into(), articles, terms: vec![], hidden: false }
}

fn sample_input() -> SimplifyInput {
    SimplifyInput {
        groups: vec![
            SimplifyGroup {
                group: Some(1),
                name: "Urheilu".into(),
                limit: 4,
                categories: vec![c(10, "Liiga", 30), c(11, "Hiihto", 2), c(12, "Urheilu", 5), c(13, "NHL", 7)],
            },
            SimplifyGroup { group: Some(2), name: "Kotimaa".into(), limit: 4, categories: vec![c(20, "Talous", 9)] },
        ],
    }
}

fn raw(group: Option<GroupId>, targets: &[(&str, &[i64])]) -> RawGroup {
    RawGroup {
        group,
        reason: "By sport".into(),
        targets: targets.iter().map(|(n, m)| ((*n).to_string(), m.to_vec())).collect(),
    }
}

#[test]
fn validation_rules() {
    let input = sample_input();

    // 1. Unknown ids and ids from another group are dropped; a duplicate stays in its first target.
    let d = validated(&input, vec![raw(Some(1), &[("Jääkiekko", &[10, 13, 999, 20]), ("Muut", &[11, 12, 13])])]);
    let g = &d.groups[0];
    assert_eq!(g.group, Some(1));
    assert_eq!(g.reason, "By sport");
    assert_eq!(g.targets[0], target("Jääkiekko", &[10, 13], true));
    assert_eq!(g.targets[1], target("Muut", &[11, 12], true));
    assert_eq!(g.targets.len(), 2);

    // 2. A category listed nowhere becomes its own target.
    let d = validated(&input, vec![raw(Some(1), &[("Jääkiekko", &[10, 13])])]);
    let t = &d.groups[0].targets;
    assert_eq!(t[0], target("Jääkiekko", &[10, 13], true));
    assert_eq!(t[1], target("Hiihto", &[11], false));
    assert_eq!(t[2], target("Urheilu", &[12], false));
    assert_eq!(t.len(), 3);

    // 3. A blank name becomes the biggest member's name.
    let d = validated(&input, vec![raw(Some(1), &[("  ", &[11, 10]), ("Muut", &[12, 13])])]);
    assert_eq!(d.groups[0].targets[0], target("Liiga", &[11, 10], true));

    // 4. Targets whose names normalise the same are joined.
    let d = validated(&input, vec![raw(Some(1), &[("Sport", &[10]), ("Muut", &[11]), ("sport", &[12, 13])])]);
    let t = &d.groups[0].targets;
    assert_eq!(t[0], target("Sport", &[10, 12, 13], true));
    assert_eq!(t[1], target("Muut", &[11], true));
    assert_eq!(t.len(), 2);

    // 5. A group the AI omitted gets every category as its own target.
    let d = validated(&input, vec![raw(Some(1), &[("Kaikki", &[10, 11, 12, 13])])]);
    assert_eq!(d.groups.len(), 2);
    assert_eq!(d.groups[1].group, Some(2));
    assert_eq!(d.groups[1].targets, [target("Talous", &[20], false)]);

    // 6. Ticked: two or more members, or a changed name.
    let d = validated(&input, vec![raw(Some(1), &[("Jääkiekko", &[10]), ("Hiihto", &[11]), ("U", &[12, 13])])]);
    let t = &d.groups[0].targets;
    assert!(t[0].ticked, "renamed single member");
    assert!(!t[1].ticked, "kept as it is");
    assert!(t[2].ticked, "two members");
}

#[test]
fn take_out_makes_its_own_target() {
    let input = sample_input();
    let mut d = validated(&input, vec![raw(Some(1), &[("Kaikki", &[10, 11, 12]), ("NHL", &[13])])]);
    d.take_out(0, 0, 11);
    let t = &d.groups[0].targets;
    assert_eq!(t[0].members, [10, 12]);
    assert_eq!(t[1].members, [11]);
    assert!(!t[1].ticked);
    assert_eq!(t[2].members, [13]);
}

#[test]
fn preview_counts() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s);
    let g = s.create_group("Urheilu").unwrap();
    let k = s.create_group("Kotimaa").unwrap();
    let ids: Vec<CategoryId> = (0..41).map(|i| cat(&s, &format!("U{i}"), Some(g))).collect();
    let talous = cat(&s, "Talous", Some(k));
    articles(&mut s, f, ids[0], 3);
    articles(&mut s, f, ids[1], 2);
    // An article in two members counts once.
    s.ingest(f, &[entry("both", &["x", "y"])]).unwrap();
    for (t, c) in [("x", ids[0]), ("y", ids[1])] {
        let id: TermId = s.conn().query_row("SELECT id FROM feed_terms WHERE name = ?1", [t], |r| r.get(0)).unwrap();
        s.map_term(id, Some(c)).unwrap();
    }
    let mut d = draft(
        Some(g),
        vec![
            target("Jääkiekko", &ids[0..9], true),
            target("Jalkapallo", &ids[9..16], true),
            target("Urheilu", &ids[16..38], true),
            target("Formula 1", &ids[38..41], true),
        ],
    );
    let p = s.simplify_preview(&d).unwrap();
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].group, p[0].name.as_str(), p[0].limit), (Some(g), "Urheilu", 8));
    assert_eq!((p[0].before, p[0].after), (41, 4));
    assert_eq!(p[0].targets[0].articles, 6);
    assert_eq!(p[0].targets[1].articles, 0);
    assert!(p[0].targets.iter().all(|t| t.clash.is_none()));

    d.groups[0].targets[0].ticked = false;
    assert_eq!(s.simplify_preview(&d).unwrap()[0].after, 12);

    d.groups[0].targets[1].name = "talous".into();
    let p = s.simplify_preview(&d).unwrap();
    assert_eq!(p[0].targets[1].clash, Some(("Talous".to_string(), "Kotimaa".to_string())));
    let _ = talous;
}

/// Group "Urheilu" with Urheilu (5 articles), Hiihto (30) and Liiga (30), plus Kotimaa.
struct Sports {
    s: Store,
    f: FeedId,
    g: GroupId,
    k: GroupId,
    urheilu: CategoryId,
    hiihto: CategoryId,
    liiga: CategoryId,
}

fn sports() -> Sports {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s);
    let g = s.create_group("Urheilu").unwrap();
    let k = s.create_group("Kotimaa").unwrap();
    let urheilu = cat(&s, "Urheilu", Some(g));
    let hiihto = cat(&s, "Hiihto", Some(g));
    let liiga = cat(&s, "Liiga", Some(g));
    articles(&mut s, f, urheilu, 5);
    articles(&mut s, f, hiihto, 30);
    articles(&mut s, f, liiga, 30);
    Sports { s, f, g, k, urheilu, hiihto, liiga }
}

fn save(s: &Store, d: &SimplifyDraft) -> i64 {
    s.save_simplify_draft(d, Provider::Anthropic, "m").unwrap()
}

#[test]
fn apply_keeps_the_named_member() {
    let Sports { mut s, g, urheilu, hiihto, .. } = sports();
    let d = draft(Some(g), vec![target("Urheilu", &[urheilu, hiihto], true)]);
    let id = save(&s, &d);
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.merged, 1);
    assert_eq!(r.skipped, 0);
    assert_eq!(name_of(&s, urheilu).as_deref(), Some("Urheilu"));
    assert_eq!(name_of(&s, hiihto), None);
    assert_eq!(count(&s, urheilu), 35);
}

#[test]
fn apply_renames_the_biggest_member() {
    let Sports { mut s, f, g, hiihto, liiga, .. } = sports();
    // Liiga 30 + 2 = 32 articles, Hiihto 30: Liiga has more.
    articles(&mut s, f, liiga, 2);
    let d = draft(Some(g), vec![target("Talviurheilu", &[hiihto, liiga], true)]);
    let id = save(&s, &d);
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.merged, 1);
    assert_eq!(name_of(&s, liiga).as_deref(), Some("Talviurheilu"));
    assert_eq!(name_of(&s, hiihto), None);
    assert_eq!(count(&s, liiga), 62);
    assert_eq!(r.groups, [("Urheilu".to_string(), 3, 2)]);
}

#[test]
fn apply_breaks_a_tie_by_the_lower_id() {
    let Sports { mut s, g, hiihto, liiga, .. } = sports();
    let d = draft(Some(g), vec![target("Talviurheilu", &[liiga, hiihto], true)]);
    let id = save(&s, &d);
    s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(name_of(&s, hiihto.min(liiga)).as_deref(), Some("Talviurheilu"));
}

#[test]
fn a_member_moved_away_makes_a_clash() {
    let Sports { mut s, g, k, hiihto, liiga, .. } = sports();
    let d = draft(Some(g), vec![target("Hiihto", &[liiga, hiihto], true)]);
    let id = save(&s, &d);
    s.conn().execute("UPDATE categories SET group_id = ?1 WHERE id = ?2", [k, hiihto]).unwrap();
    let p = s.simplify_preview(&d).unwrap();
    assert_eq!(p[0].targets[0].clash, Some(("Hiihto".to_string(), "Kotimaa".to_string())));
    let before = n_categories(&s);
    match s.apply_simplify_draft(id, &d) {
        Err(Error::Invalid(m)) => assert!(m.starts_with("name taken"), "{m}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(n_categories(&s), before);
    assert!(s.pending_simplify_draft().unwrap().is_some());
}

#[test]
fn apply_skips_changed_members() {
    let Sports { mut s, f, g, k, urheilu, hiihto, liiga } = sports();
    let gone = cat(&s, "Pesäpallo", Some(g));
    let moved = cat(&s, "Golf", Some(g));
    articles(&mut s, f, gone, 1);
    articles(&mut s, f, moved, 1);
    let d = draft(Some(g), vec![target("Urheilu", &[urheilu, hiihto, liiga, gone, moved], true)]);
    let id = save(&s, &d);
    s.delete_category(gone).unwrap();
    s.conn().execute("UPDATE categories SET group_id = ?1 WHERE id = ?2", [k, moved]).unwrap();
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.skipped, 2);
    assert_eq!(r.merged, 2);
    assert_eq!(name_of(&s, urheilu).as_deref(), Some("Urheilu"));
    assert_eq!(count(&s, urheilu), 65);
    assert_eq!(name_of(&s, moved).as_deref(), Some("Golf"));
    assert_eq!(count(&s, moved), 1);
    assert!(simplify_text(&r).ends_with(" 2 skipped (changed since)."), "{}", simplify_text(&r));
}

#[test]
fn the_next_biggest_is_kept_when_the_kept_is_gone() {
    let Sports { mut s, f, g, urheilu, hiihto, liiga, .. } = sports();
    articles(&mut s, f, liiga, 1);
    let d = draft(Some(g), vec![target("Urheilu", &[urheilu, hiihto, liiga], true)]);
    let id = save(&s, &d);
    s.delete_category(urheilu).unwrap();
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!((r.merged, r.skipped), (1, 1));
    assert_eq!(name_of(&s, liiga).as_deref(), Some("Urheilu"));
    assert_eq!(count(&s, liiga), 61);
}

#[test]
fn apply_is_one_history_entry() {
    let Sports { mut s, g, k, urheilu, hiihto, liiga, .. } = sports();
    let a = cat(&s, "Talous", Some(k));
    let b = cat(&s, "Pörssi", Some(k));
    let d = SimplifyDraft {
        groups: vec![
            DraftGroup {
                group: Some(g),
                reason: String::new(),
                targets: vec![target("Urheilu", &[urheilu, hiihto, liiga], true)],
            },
            DraftGroup { group: Some(k), reason: String::new(), targets: vec![target("Raha", &[a, b], true)] },
        ],
    };
    let id = save(&s, &d);
    let before = n_categories(&s);
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.merged, 3);
    assert_eq!(n_categories(&s), before - 3);
    let h = s.history().unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].kind, HistoryKind::Simplify);
    assert_eq!(h[0].summary, simplify_text(&r));
    assert_eq!(
        h[0].summary,
        "Urheilu 3 → 1, Kotimaa 2 → 1. 3 categories merged; no articles removed. Undo is in History."
    );
    s.undo(h[0].id).unwrap();
    assert_eq!(n_categories(&s), before);
    for (id, name) in [(hiihto, "Hiihto"), (liiga, "Liiga"), (b, "Pörssi"), (a, "Talous")] {
        assert!(s.categories().unwrap().iter().any(|c| c.name == name), "{name} ({id}) restored");
    }
    assert_eq!(count(&s, urheilu), 5);
}

#[test]
fn apply_twice_is_not_found() {
    let Sports { mut s, g, urheilu, hiihto, .. } = sports();
    let d = draft(Some(g), vec![target("Urheilu", &[urheilu, hiihto], true)]);
    let id = save(&s, &d);
    s.apply_simplify_draft(id, &d).unwrap();
    assert!(s.pending_simplify_draft().unwrap().is_none());
    assert!(matches!(s.apply_simplify_draft(id, &d), Err(Error::NotFound)));
}

#[test]
fn a_ticked_single_member_is_renamed_and_undone() {
    let Sports { mut s, g, hiihto, .. } = sports();
    let d = draft(Some(g), vec![target("Talvilajit", &[hiihto], true)]);
    let id = save(&s, &d);
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.merged, 0);
    assert_eq!(name_of(&s, hiihto).as_deref(), Some("Talvilajit"));
    let h = s.history().unwrap();
    s.undo(h[0].id).unwrap();
    assert_eq!(name_of(&s, hiihto).as_deref(), Some("Hiihto"));
}

#[test]
fn merge_group_into_one() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s);
    let g = s.create_group("Urheilu").unwrap();
    let mut ids: Vec<CategoryId> = (0..40).map(|i| cat(&s, &format!("Laji {i}"), Some(g))).collect();
    let urheilu = cat(&s, "Urheilu", Some(g));
    ids.push(urheilu);
    for (i, &id) in ids.iter().enumerate().take(5) {
        articles(&mut s, f, id, i + 1);
    }
    articles(&mut s, f, urheilu, 2);
    let total: u64 = 1 + 2 + 3 + 4 + 5 + 2;
    let before = n_categories(&s);

    let r = s.merge_group_into_one(g, "Urheilu").unwrap();
    assert_eq!(r.merged, 40);
    assert_eq!(r.groups, [("Urheilu".to_string(), 41, 1)]);
    let t = s.category_tree().unwrap();
    let left: Vec<_> = t.groups[0].categories.iter().map(|n| (n.category.id, n.category.name.clone())).collect();
    assert_eq!(left, [(urheilu, "Urheilu".to_string())]);
    assert_eq!(count(&s, urheilu), total);
    let h = s.history().unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].kind, HistoryKind::MergeGroup);
    // No draft is involved.
    let drafts: i64 = s.conn().query_row("SELECT COUNT(*) FROM ai_suggestions", [], |r| r.get(0)).unwrap();
    assert_eq!(drafts, 0);

    s.undo(h[0].id).unwrap();
    assert_eq!(n_categories(&s), before);
    assert_eq!(s.category_tree().unwrap().groups[0].categories.len(), 41);
    assert!(matches!(s.merge_group_into_one(999, "X"), Err(Error::NotFound)));
}

#[test]
fn merge_group_into_one_refuses_a_name_taken_elsewhere() {
    let Sports { mut s, g, k, .. } = sports();
    cat(&s, "Talous", Some(k));
    let before = n_categories(&s);
    match s.merge_group_into_one(g, "Talous") {
        Err(Error::Invalid(m)) => assert!(m.starts_with("name taken"), "{m}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(n_categories(&s), before);
}

#[test]
fn draft_round_trips_and_discard_hides_it() {
    let s = Store::open_in_memory().unwrap();
    let mut d = draft(Some(1), vec![target("Urheilu", &[1, 2], true)]);
    let id = save(&s, &d);
    assert_eq!(s.pending_simplify_draft().unwrap(), Some((id, d.clone())));
    d.groups[0].targets[0].ticked = false;
    s.update_simplify_draft(id, &d).unwrap();
    assert_eq!(s.pending_simplify_draft().unwrap(), Some((id, d.clone())));
    s.discard_simplify_draft(id).unwrap();
    assert_eq!(s.pending_simplify_draft().unwrap(), None);
    assert!(matches!(s.update_simplify_draft(id, &d), Err(Error::NotFound)));
    assert!(matches!(s.discard_simplify_draft(id), Err(Error::NotFound)));
}

#[test]
fn only_one_draft() {
    let s = Store::open_in_memory().unwrap();
    assert_eq!(s.pending_draft_kind().unwrap(), None);
    let id = save(&s, &draft(None, vec![]));
    assert_eq!(s.pending_draft_kind().unwrap(), Some(SIMPLIFY_KIND));
    s.discard_simplify_draft(id).unwrap();
    let id = s.save_compare_draft(&CompareDraft::default(), Provider::Anthropic, "m").unwrap();
    assert_eq!(s.pending_draft_kind().unwrap(), Some(COMPARE_KIND));
    s.discard_compare_draft(id).unwrap();
    assert_eq!(s.pending_draft_kind().unwrap(), None);
}

#[test]
fn simplify_text_copy() {
    let r =
        SimplifyReport { groups: vec![("Urheilu".into(), 41, 4), ("Kotimaa".into(), 31, 6)], merged: 62, skipped: 0 };
    assert_eq!(
        simplify_text(&r),
        "Urheilu 41 → 4, Kotimaa 31 → 6. 62 categories merged; no articles removed. Undo is in History."
    );
    let r = SimplifyReport { skipped: 2, ..r };
    assert_eq!(
        simplify_text(&r),
        "Urheilu 41 → 4, Kotimaa 31 → 6. 62 categories merged; no articles removed. Undo is in History. \
         2 skipped (changed since)."
    );
}

#[test]
fn merge_group_into_one_keeps_the_category_named_like_the_group() {
    let Sports { mut s, g, urheilu, hiihto, liiga, .. } = sports();
    s.add_favourite(Favourite::Category(urheilu)).unwrap();
    let r = s.merge_group_into_one(g, "Sport").unwrap();
    assert_eq!(r.merged, 2);
    assert_eq!(name_of(&s, urheilu).as_deref(), Some("Sport"));
    assert_eq!(name_of(&s, hiihto), None);
    assert_eq!(name_of(&s, liiga), None);
    assert_eq!(count(&s, urheilu), 65);
    assert_eq!(s.category_tree().unwrap().favourites, [Favourite::Category(urheilu)]);
}

#[test]
fn a_member_listed_twice_merges_once() {
    let Sports { mut s, g, urheilu, hiihto, liiga, .. } = sports();
    let d = draft(Some(g), vec![target("Urheilu", &[urheilu, hiihto], true), target("Liiga", &[liiga, hiihto], true)]);
    assert_eq!(s.simplify_preview(&d).unwrap()[0].after, 2);
    let id = save(&s, &d);
    let r = s.apply_simplify_draft(id, &d).unwrap();
    assert_eq!(r.merged, 1);
    assert_eq!(count(&s, urheilu), 35);
    assert_eq!(count(&s, liiga), 30);
}
