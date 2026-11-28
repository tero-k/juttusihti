use juttusihti_core::categories::*;
use juttusihti_core::category_history::*;
use juttusihti_core::store::Store;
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

fn feed(s: &mut Store, url: &str) -> FeedId {
    s.add_feed(&NewFeed { url: url.into(), title: url.into(), ..Default::default() }).unwrap()
}

fn term(s: &Store, name: &str) -> TermId {
    s.conn().query_row("SELECT id FROM feed_terms WHERE name = ?1", [name], |r| r.get(0)).unwrap()
}

fn term_category(s: &Store, name: &str) -> Option<CategoryId> {
    s.conn().query_row("SELECT category_id FROM feed_terms WHERE name = ?1", [name], |r| r.get(0)).unwrap()
}

fn article_id(s: &Store, guid: &str) -> ArticleId {
    s.conn().query_row("SELECT id FROM articles WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
}

fn named(s: &Store, name: &str) -> Option<CategoryId> {
    s.categories().unwrap().into_iter().find(|c| c.name == name).map(|c| c.id)
}

fn node(s: &Store, id: CategoryId) -> CategoryNode {
    let t = s.category_tree().unwrap();
    t.groups
        .iter()
        .flat_map(|g| g.categories.iter())
        .chain(t.ungrouped.iter())
        .find(|n| n.category.id == id)
        .unwrap()
        .clone()
}

fn feed_default(s: &Store, f: FeedId) -> Option<CategoryId> {
    s.conn().query_row("SELECT default_category_id FROM feeds WHERE id = ?1", [f], |r| r.get(0)).unwrap()
}

/// Two feeds and categories A and B in group G (A first), each with a term, a manual article and
/// a feed default. Article "1" carries term "ta", "2" carries "tb"; "3" is A's manual article,
/// "4" B's.
struct Setup {
    s: Store,
    g: GroupId,
    a: CategoryId,
    b: CategoryId,
    fa: FeedId,
    fb: FeedId,
}

fn setup() -> Setup {
    let mut s = Store::open_in_memory().unwrap();
    let fa = feed(&mut s, "https://a.example/rss");
    let fb = feed(&mut s, "https://b.example/rss");
    s.ingest(fa, &[entry("1", &["ta"]), entry("3", &[])]).unwrap();
    s.ingest(fb, &[entry("2", &["tb"]), entry("4", &[])]).unwrap();
    let g = s.create_group("G").unwrap();
    let a = s.create_category("A").unwrap();
    let b = s.create_category("B").unwrap();
    s.move_category(a, Some(g), 0).unwrap();
    s.move_category(b, Some(g), 1).unwrap();
    s.map_term(term(&s, "ta"), Some(a)).unwrap();
    s.map_term(term(&s, "tb"), Some(b)).unwrap();
    s.set_article_category(article_id(&s, "3"), Some(a)).unwrap();
    s.set_article_category(article_id(&s, "4"), Some(b)).unwrap();
    s.set_feed_default_category(fa, Some(a)).unwrap();
    s.set_feed_default_category(fb, Some(b)).unwrap();
    Setup { s, g, a, b, fa, fb }
}

fn manual(s: &Store, guid: &str) -> Option<CategoryId> {
    s.article_category(article_id(s, guid)).unwrap().manual.map(|c| c.id)
}

#[test]
fn merge_is_recorded_and_undone() {
    let Setup { mut s, g, a, b, fa, fb } = setup();
    let c = s.create_category("C").unwrap();
    s.move_category(c, Some(g), 2).unwrap();
    s.merge_categories(b, a).unwrap();
    let h = s.history().unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].kind, HistoryKind::Merge);
    assert_eq!(h[0].summary, "Merged “B” into “A”.");
    assert_eq!(h[0].undone_at, None);
    assert_eq!(term_category(&s, "tb"), Some(a));

    let report = s.undo(h[0].id).unwrap();
    assert_eq!(report, UndoReport { restored: 1, stayed: 0, not_restored: vec![] });
    assert_eq!(undo_text(&report), "Restored 1 category.");
    assert_eq!(named(&s, "B"), Some(b));
    let n = node(&s, b);
    assert_eq!(n.group_id, Some(g));
    let t = s.category_tree().unwrap();
    let order: Vec<_> = t.groups[0].categories.iter().map(|n| n.category.name.clone()).collect();
    assert_eq!(order, ["A", "B", "C"]);
    assert_eq!(term_category(&s, "tb"), Some(b));
    assert_eq!(term_category(&s, "ta"), Some(a));
    assert_eq!(manual(&s, "4"), Some(b));
    assert_eq!(manual(&s, "3"), Some(a));
    assert_eq!(feed_default(&s, fb), Some(b));
    assert_eq!(feed_default(&s, fa), Some(a));
    assert!(s.history().unwrap()[0].undone_at.is_some());
    assert!(matches!(s.undo(h[0].id), Err(Error::NotFound)));
    assert!(matches!(s.undo(999), Err(Error::NotFound)));
}

#[test]
fn undo_restores_ai_articles() {
    let Setup { mut s, a, b, .. } = setup();
    s.conn()
        .execute("UPDATE article_categories SET ai_category_id = ?1 WHERE article_id = ?2", [b, article_id(&s, "3")])
        .unwrap();
    s.merge_categories(b, a).unwrap();
    let ai: Option<i64> = s
        .conn()
        .query_row("SELECT ai_category_id FROM article_categories WHERE article_id = ?1", [article_id(&s, "3")], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ai, Some(a));
    let id = s.history().unwrap()[0].id;
    s.undo(id).unwrap();
    let ai: Option<i64> = s
        .conn()
        .query_row("SELECT ai_category_id FROM article_categories WHERE article_id = ?1", [article_id(&s, "3")], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ai, Some(b));
    assert_eq!(manual(&s, "3"), Some(a));
}

#[test]
fn undo_restores_favourite_and_hidden() {
    let Setup { mut s, a, b, .. } = setup();
    let other = s.create_category("Other").unwrap();
    s.add_favourite(Favourite::Category(other)).unwrap();
    s.add_favourite(Favourite::Category(b)).unwrap();
    s.move_favourite(Favourite::Category(b), 0).unwrap();
    s.set_category_hidden(b, true).unwrap();
    s.merge_categories(b, a).unwrap();
    assert!(!node(&s, a).hidden, "a visible kept category stays visible");
    assert_eq!(s.category_tree().unwrap().favourites, [Favourite::Category(other)]);
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert!(node(&s, b).hidden);
    assert!(!node(&s, a).hidden);
    assert_eq!(s.category_tree().unwrap().favourites, [Favourite::Category(b), Favourite::Category(other)]);
}

#[test]
fn undo_keeps_later_moves() {
    let Setup { mut s, a, b, .. } = setup();
    let c = s.create_category("C").unwrap();
    s.merge_categories(b, a).unwrap();
    s.map_term(term(&s, "tb"), Some(c)).unwrap();
    let report = s.undo(s.history().unwrap()[0].id).unwrap();
    assert_eq!(term_category(&s, "tb"), Some(c));
    assert_eq!((report.restored, report.stayed), (1, 1));
    assert_eq!(undo_text(&report), "Restored 1 category. 1 term stays where you moved it.");
    assert_eq!(named(&s, "B"), Some(b));
}

#[test]
fn undo_follows_new_articles() {
    let Setup { mut s, a, b, fb, .. } = setup();
    s.merge_categories(b, a).unwrap();
    s.ingest(fb, &[entry("5", &["tb"])]).unwrap();
    let new = article_id(&s, "5");
    assert_eq!(s.article_category(new).unwrap().from_terms[0].id, a);
    s.undo(s.history().unwrap()[0].id).unwrap();
    let from: Vec<_> = s.article_category(new).unwrap().from_terms.into_iter().map(|c| c.id).collect();
    assert_eq!(from, [b]);
}

#[test]
fn terms_filed_after_the_merge_stay() {
    let Setup { mut s, a, b, fa, .. } = setup();
    s.merge_categories(b, a).unwrap();
    s.ingest(fa, &[entry("6", &["fresh"])]).unwrap();
    s.map_term(term(&s, "fresh"), Some(a)).unwrap();
    let report = s.undo(s.history().unwrap()[0].id).unwrap();
    assert_eq!(term_category(&s, "fresh"), Some(a));
    assert_eq!(term_category(&s, "tb"), Some(b));
    assert_eq!(report.stayed, 0);
}

#[test]
fn undo_with_the_name_taken() {
    let Setup { mut s, a, b, .. } = setup();
    s.merge_categories(b, a).unwrap();
    let new_b = s.create_category("B").unwrap();
    let report = s.undo(s.history().unwrap()[0].id).unwrap();
    assert_eq!(report.restored, 0);
    assert_eq!(report.not_restored, ["B"]);
    assert_eq!(undo_text(&report), "Restored 0 categories. “B” was not restored: its name is taken.");
    assert_eq!(named(&s, "B"), Some(new_b));
    assert_eq!(term_category(&s, "tb"), Some(a));
    assert_eq!(manual(&s, "4"), Some(a));
    assert_eq!(s.categories().unwrap().len(), 2);
}

#[test]
fn undo_with_the_group_gone() {
    let Setup { mut s, g, a, b, .. } = setup();
    let u = s.create_category("U").unwrap();
    s.merge_categories(b, a).unwrap();
    s.delete_group(g).unwrap();
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert_eq!(node(&s, b).group_id, None);
    let order: Vec<_> = s.category_tree().unwrap().ungrouped.iter().map(|n| n.category.id).collect();
    assert_eq!(order, [u, a, b]);
    assert_eq!(term_category(&s, "tb"), Some(b));
}

#[test]
fn undo_follows_later_merges() {
    let Setup { mut s, a, b, .. } = setup();
    let c = s.create_category("C").unwrap();
    s.merge_categories(b, a).unwrap();
    s.merge_categories(a, c).unwrap();
    let h = s.history().unwrap();
    assert_eq!(h[0].summary, "Merged “A” into “C”.");
    assert_eq!(term_category(&s, "tb"), Some(c));
    let report = s.undo(h[1].id).unwrap();
    assert_eq!(report.restored, 1);
    assert_eq!(term_category(&s, "tb"), Some(b));
    assert_eq!(manual(&s, "4"), Some(b));
    assert_eq!(term_category(&s, "ta"), Some(c));
    // Undoing the later merge now brings A back with what is still in C.
    let report = s.undo(h[0].id).unwrap();
    assert_eq!(report.restored, 1);
    assert_eq!(term_category(&s, "ta"), Some(a));
    assert_eq!(term_category(&s, "tb"), Some(b));
}

#[test]
fn undo_follows_a_category_restored_under_a_new_id() {
    let Setup { mut s, a, b, .. } = setup();
    let c = s.create_category("C").unwrap();
    s.merge_categories(b, a).unwrap();
    s.merge_categories(a, c).unwrap();
    let h = s.history().unwrap();
    // A's id is taken by a category made later, so undoing the second merge brings A back
    // under a new id.
    s.conn()
        .execute(
            "INSERT INTO categories(id, name, normalized, position, created_at) VALUES (?1, 'Taken', 'taken', 99, 5)",
            [a],
        )
        .unwrap();
    s.undo(h[0].id).unwrap();
    let a2 = named(&s, "A").unwrap();
    assert_ne!(a2, a);
    assert_eq!(term_category(&s, "tb"), Some(a2));
    let report = s.undo(h[1].id).unwrap();
    assert_eq!(report, UndoReport { restored: 1, stayed: 0, not_restored: vec![] });
    assert_eq!(term_category(&s, "tb"), Some(b));
    assert_eq!(manual(&s, "4"), Some(b));
    assert_eq!(term_category(&s, "ta"), Some(a2));
}

#[test]
fn undo_hides_the_kept_category_again() {
    let Setup { mut s, a, b, .. } = setup();
    s.set_category_hidden(a, true).unwrap();
    s.merge_categories(b, a).unwrap();
    assert!(!node(&s, a).hidden);
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert!(node(&s, a).hidden);
    assert!(!node(&s, b).hidden);

    // Hidden again by the user before the undo: it stays hidden.
    let Setup { mut s, a, b, .. } = setup();
    s.set_category_hidden(a, true).unwrap();
    s.merge_categories(b, a).unwrap();
    s.set_category_hidden(a, true).unwrap();
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert!(node(&s, a).hidden);

    // A visible kept category stays visible.
    let Setup { mut s, a, b, .. } = setup();
    s.set_category_hidden(b, true).unwrap();
    s.merge_categories(b, a).unwrap();
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert!(!node(&s, a).hidden);
    assert!(node(&s, b).hidden);
}

#[test]
fn reused_id_is_not_the_kept_category() {
    let Setup { mut s, a, b, .. } = setup();
    // A was made long ago, so a category made now is told apart from it even with its id.
    s.conn().execute("UPDATE categories SET created_at = 1000 WHERE id = ?1", [a]).unwrap();
    s.merge_categories(b, a).unwrap();
    s.delete_category(a).unwrap();
    let d = s.create_category("D").unwrap();
    s.map_term(term(&s, "tb"), Some(d)).unwrap();
    s.set_article_category(article_id(&s, "4"), Some(d)).unwrap();
    s.undo(s.history().unwrap()[0].id).unwrap();
    assert_eq!(term_category(&s, "tb"), Some(d));
    assert_eq!(manual(&s, "4"), Some(d));
}

#[test]
fn history_keeps_fifty() {
    let mut s = Store::open_in_memory().unwrap();
    let a = s.create_category("A").unwrap();
    for i in 0..55 {
        let c = s.create_category(&format!("C{i}")).unwrap();
        s.merge_categories(c, a).unwrap();
    }
    let h = s.history().unwrap();
    assert_eq!(h.len(), 50);
    assert_eq!(h[0].summary, "Merged “C54” into “A”.");
    assert_eq!(h[49].summary, "Merged “C5” into “A”.");
    let rows: i64 = s.conn().query_row("SELECT COUNT(*) FROM category_history", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 50);
}

#[test]
fn undo_text_counts() {
    let r = UndoReport { restored: 38, stayed: 2, not_restored: vec![] };
    assert_eq!(undo_text(&r), "Restored 38 categories. 2 terms stay where you moved them.");
}
