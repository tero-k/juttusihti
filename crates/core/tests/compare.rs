use std::collections::{BTreeMap, BTreeSet};

use juttusihti_core::category_compare::*;
use juttusihti_core::pricing::Provider;
use juttusihti_core::store::Store;
use juttusihti_core::*;

fn entry(guid: &str, title: &str, terms: &[&str]) -> NewArticle {
    NewArticle {
        guid: guid.into(),
        url: Some(format!("https://news.example/{guid}")),
        title: title.into(),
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

/// Ingests like a refresh, then undoes the automatic filing of the terms it added.
fn ingest_unsorted(s: &mut Store, feed: FeedId, entries: &[NewArticle]) {
    let max = |s: &Store, table: &str| -> i64 {
        s.conn().query_row(&format!("SELECT COALESCE(MAX(id), 0) FROM {table}"), [], |r| r.get(0)).unwrap()
    };
    let (terms, categories) = (max(s, "feed_terms"), max(s, "categories"));
    s.ingest(feed, entries).unwrap();
    s.conn().execute("UPDATE feed_terms SET category_id = NULL WHERE id > ?1", [terms]).unwrap();
    s.conn().execute("DELETE FROM categories WHERE id > ?1", [categories]).unwrap();
}

fn term_id(s: &Store, name: &str) -> i64 {
    s.conn().query_row("SELECT id FROM feed_terms WHERE name = ?1", [name], |r| r.get(0)).unwrap()
}

fn category(s: &Store, name: &str) -> i64 {
    s.conn()
        .execute("INSERT INTO categories(name, normalized, position, created_at) VALUES (?1, ?1, 0, 0)", [name])
        .unwrap();
    s.conn().last_insert_rowid()
}

fn sample() -> CompareDraft {
    CompareDraft {
        proposal: AiProposal {
            groups: vec![AiGroup { temp: 1, name: "Sports".into() }],
            categories: vec![AiCategory {
                temp: 10,
                name: "Hockey".into(),
                group: Some(GroupRef::New(1)),
                terms: vec![1, 2],
            }],
            vague: vec![3],
        },
        edits: BTreeMap::new(),
    }
}

#[test]
fn input_sends_mapped_and_unsorted_but_not_ignored_terms() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s, "https://a.example/rss");
    ingest_unsorted(&mut s, f, &[entry("1", "T", &["a", "b", "c"])]);
    let x = category(&s, "X");
    s.conn().execute("UPDATE feed_terms SET category_id = ?1 WHERE name = 'a'", [x]).unwrap();
    s.conn().execute("UPDATE feed_terms SET ignored = 1 WHERE name = 'c'", []).unwrap();
    let input = s.compare_input(400, 150).unwrap();
    let names: BTreeSet<_> = input.terms.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["a", "b"]));
    assert_eq!(input.more_terms, 0);
}

#[test]
fn input_caps_terms_and_counts_the_rest() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s, "https://a.example/rss");
    ingest_unsorted(&mut s, f, &[entry("1", "T", &["a", "b", "c", "d", "e"])]);
    let input = s.compare_input(2, 150).unwrap();
    assert_eq!(input.terms.len(), 2);
    assert_eq!(input.more_terms, 3);
}

#[test]
fn headlines_come_only_from_feeds_without_terms() {
    let mut s = Store::open_in_memory().unwrap();
    let a = feed(&mut s, "https://a.example/rss");
    let b = feed(&mut s, "https://b.example/rss");
    ingest_unsorted(&mut s, a, &[entry("1", "Alpha", &["x"])]);
    ingest_unsorted(&mut s, b, &[entry("2", "Beta", &[])]);
    assert_eq!(s.compare_input(400, 150).unwrap().headlines, vec!["Beta"]);
    assert!(s.compare_input(400, 0).unwrap().headlines.is_empty());
}

#[test]
fn mine_lists_every_category_with_its_mapped_terms() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s, "https://a.example/rss");
    ingest_unsorted(&mut s, f, &[entry("1", "T", &["a"])]);
    let x = category(&s, "X");
    category(&s, "Y");
    let a = term_id(&s, "a");
    s.conn().execute("UPDATE feed_terms SET category_id = ?1 WHERE id = ?2", [x, a]).unwrap();
    s.conn().execute("UPDATE categories SET hidden = 1 WHERE id = ?1", [x]).unwrap();
    let mine = s.compare_mine().unwrap();
    assert!(mine.iter().any(|m| m.name == "X" && m.hidden && m.terms == vec![a]));
    assert!(mine.iter().any(|m| m.name == "Y" && !m.hidden && m.terms.is_empty()));
    assert_eq!(mine.len(), 2);
}

#[test]
fn draft_round_trips_and_discard_hides_it() {
    let s = Store::open_in_memory().unwrap();
    let draft = sample();
    let id = s.save_compare_draft(&draft, Provider::Anthropic, "m").unwrap();
    assert_eq!(s.pending_compare_draft().unwrap(), Some((id, draft.clone())));

    let mut edited = draft;
    edited.edits.insert(
        10,
        RowEdit {
            choice: Some(Choice::Both),
            name: Some("Ice hockey".into()),
            group: GroupEdit::Set(None),
            pairing: Pairing::With(7),
        },
    );
    edited.edits.insert(
        11,
        RowEdit { group: GroupEdit::Set(Some(GroupRef::New(1))), pairing: Pairing::None, ..Default::default() },
    );
    edited.edits.insert(
        12,
        RowEdit {
            group: GroupEdit::Set(Some(GroupRef::Existing(4))),
            choice: Some(Choice::Skip),
            ..Default::default()
        },
    );
    s.update_compare_draft(id, &edited).unwrap();
    assert_eq!(s.pending_compare_draft().unwrap(), Some((id, edited.clone())));

    s.discard_compare_draft(id).unwrap();
    assert_eq!(s.pending_compare_draft().unwrap(), None);
    assert!(matches!(s.update_compare_draft(id, &edited), Err(Error::NotFound)));
}

#[test]
fn upgrade_sets_aside_a_pending_category_plan() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    db::migrate(&conn).unwrap();
    conn.pragma_update(None, "user_version", 12).unwrap();
    conn.execute(
        "INSERT INTO ai_suggestions(kind, payload_json, provider, model, prompt_version, status, created_at)
         VALUES ('category_plan', '{}', 'anthropic', 'm', 'v', 'suggested', 0)",
        [],
    )
    .unwrap();
    db::migrate(&conn).unwrap();
    let status: String = conn.query_row("SELECT status FROM ai_suggestions", [], |r| r.get(0)).unwrap();
    assert_eq!(status, "rejected");
}
