use std::collections::{BTreeMap, BTreeSet};

use juttusihti_core::category_compare::*;
use juttusihti_core::category_limits::{Detail, Fill};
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
                into: None,
            }],
            vague: vec![3],
            merges: vec![],
        },
        edits: BTreeMap::new(),
        merges: BTreeMap::new(),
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
fn input_sends_categories_limits_and_fill() {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s, "https://a.example/rss");
    ingest_unsorted(&mut s, f, &[entry("1", "T", &["jääkiekko"])]);
    let sport = s.create_group("Sport").unwrap();
    s.set_group_limit(sport, Some(3)).unwrap();
    let hockey = category(&s, "Hockey");
    s.move_category(hockey, Some(sport), 0).unwrap();
    let t = term_id(&s, "jääkiekko");
    s.map_term(t, Some(hockey)).unwrap();
    let input = s.compare_input(400, 150).unwrap();
    let m = input.mine.iter().find(|m| m.id == hockey).unwrap();
    assert_eq!((m.group_id, m.terms.clone()), (Some(sport), vec![t]));
    let fill = input.fill.of(Some(sport));
    assert_eq!((fill.count, fill.limit, fill.own_limit), (1, 3, Some(3)));
    assert_eq!(input.detail, Detail::Balanced);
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
    // Back to version 12: later migrations are not repeatable, so take their additions away.
    conn.execute_batch("DROP TABLE category_history; ALTER TABLE category_groups DROP COLUMN category_limit; ALTER TABLE usage_ledger DROP COLUMN server_name; DROP TABLE saved_places; ALTER TABLE article_locations DROP COLUMN lookup_name; ALTER TABLE article_locations DROP COLUMN town; ALTER TABLE article_locations DROP COLUMN language; ALTER TABLE article_locations DROP COLUMN lookup_note; ALTER TABLE article_locations DROP COLUMN found_country;").unwrap();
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

// ---- apply ---------------------------------------------------------------

/// A store with one article carrying `terms`, all unsorted.
fn store_with(terms: &[&str]) -> Store {
    let mut s = Store::open_in_memory().unwrap();
    let f = feed(&mut s, "https://a.example/rss");
    ingest_unsorted(&mut s, f, &[entry("1", "T", terms)]);
    s
}

fn mine_with(s: &Store, name: &str, terms: &[&str]) -> i64 {
    let c = s.create_category(name).unwrap();
    for t in terms {
        s.map_term(term_id(s, t), Some(c)).unwrap();
    }
    c
}

fn filed(s: &Store, term: &str) -> Option<i64> {
    s.conn().query_row("SELECT category_id FROM feed_terms WHERE name = ?1", [term], |r| r.get(0)).unwrap()
}

fn cat_name(s: &Store, id: i64) -> String {
    s.conn().query_row("SELECT name FROM categories WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

fn cat_by_name(s: &Store, name: &str) -> Option<i64> {
    use rusqlite::OptionalExtension;
    s.conn().query_row("SELECT id FROM categories WHERE name = ?1", [name], |r| r.get(0)).optional().unwrap()
}

fn group_of(s: &Store, id: i64) -> Option<i64> {
    s.conn().query_row("SELECT group_id FROM categories WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

fn group_names(s: &Store) -> Vec<String> {
    let mut stmt = s.conn().prepare("SELECT name FROM category_groups ORDER BY id").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}

fn count_categories(s: &Store) -> i64 {
    s.conn().query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0)).unwrap()
}

fn ai_cat(s: &Store, temp: u32, name: &str, group: Option<GroupRef>, terms: &[&str]) -> AiCategory {
    AiCategory { temp, name: name.into(), group, terms: terms.iter().map(|t| term_id(s, t)).collect(), into: None }
}

fn compare(groups: Vec<AiGroup>, categories: Vec<AiCategory>, edits: &[(u32, RowEdit)]) -> CompareDraft {
    CompareDraft {
        proposal: AiProposal { groups, categories, ..Default::default() },
        edits: edits.iter().cloned().collect(),
        ..Default::default()
    }
}

fn pick(choice: Choice) -> RowEdit {
    RowEdit { choice: Some(choice), ..RowEdit::default() }
}

fn save_and_apply(s: &mut Store, d: &CompareDraft) -> Result<CompareReport> {
    let id = s.save_compare_draft(d, Provider::Anthropic, "m").unwrap();
    s.apply_compare_draft(id, d)
}

#[test]
fn yours_fills_gaps_but_keeps_mapped_terms() {
    let mut s = store_with(&["a", "b", "x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    let economy = mine_with(&s, "Economy", &["b"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "Climate", None, &["a", "b", "x", "y"])], &[(1, pick(Choice::Yours))]);
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(filed(&s, "a"), Some(env));
    assert_eq!(filed(&s, "b"), Some(economy));
    assert_eq!(filed(&s, "x"), Some(env));
    assert_eq!(cat_name(&s, env), "Environment");
    assert_eq!((r.renamed, r.added, r.moved, r.skipped), (0, 0, 1, 0));
}

#[test]
fn ai_renames_and_takes_terms_only_from_released_rows() {
    let mut s = store_with(&["b", "c", "x", "y", "z1", "z2"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    let economy = mine_with(&s, "Economy", &["b"]);
    let tech = mine_with(&s, "Tech", &["c", "z1", "z2"]);
    let d = compare(
        vec![],
        vec![
            ai_cat(&s, 1, "Climate & Energy", None, &["x", "y", "b", "c"]),
            ai_cat(&s, 2, "Gadgets", None, &["z1", "z2"]),
        ],
        &[(1, pick(Choice::Ai)), (2, pick(Choice::Ai))],
    );
    let mine = s.compare_mine().unwrap();
    let r = rows(&d, &mine, &Fill::empty(Detail::Detailed), Detail::Detailed);
    assert!(r.rows.contains(&Row::Pair { ai: 1, mine: env, shared: 2, choice: Choice::Ai }));
    assert!(r.rows.contains(&Row::Kept { mine: economy }));
    let (mv, stay) = moves(&d, &mine, &r);
    let (b, c) = (term_id(&s, "b"), term_id(&s, "c"));
    assert_eq!(mv, vec![Move { term: c, from: Some(tech), to: Target::Mine(env) }]);
    assert_eq!(stay, vec![Stay { term: b, ai: 1, kept_in: economy }]);

    let rep = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(cat_name(&s, env), "Climate & Energy");
    assert_eq!(cat_name(&s, tech), "Gadgets");
    assert_eq!(filed(&s, "c"), Some(env));
    assert_eq!(filed(&s, "b"), Some(economy));
    assert_eq!(filed(&s, "z1"), Some(tech));
    assert_eq!((rep.renamed, rep.added, rep.moved, rep.skipped), (2, 0, 1, 0));
}

#[test]
fn ai_keeps_id_so_manual_article_category_survives() {
    let mut s = store_with(&["x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    let art: i64 = s.conn().query_row("SELECT id FROM articles", [], |r| r.get(0)).unwrap();
    s.set_article_category(art, Some(env)).unwrap();
    let d = compare(vec![], vec![ai_cat(&s, 1, "Climate", None, &["x", "y"])], &[(1, pick(Choice::Ai))]);
    save_and_apply(&mut s, &d).unwrap();
    let manual = s.article_category(art).unwrap().manual.unwrap();
    assert_eq!((manual.id, manual.name.as_str()), (env, "Climate"));
}

#[test]
fn both_adds_next_to_his_in_the_same_group() {
    let mut s = store_with(&["w", "x", "y"]);
    let nature = s.create_group("Nature").unwrap();
    let env = mine_with(&s, "Environment", &["w", "x", "y"]);
    s.move_category(env, Some(nature), 0).unwrap();
    // The AI would put it elsewhere; Both follows his category's group.
    let d = compare(
        vec![AiGroup { temp: 1, name: "Planet".into() }],
        vec![ai_cat(&s, 1, "Climate", Some(GroupRef::New(1)), &["x", "y"])],
        &[(1, pick(Choice::Both))],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    let climate = cat_by_name(&s, "Climate").unwrap();
    assert_eq!(group_of(&s, climate), Some(nature));
    assert_eq!(group_of(&s, env), Some(nature));
    assert_eq!(cat_name(&s, env), "Environment");
    assert_eq!(filed(&s, "x"), Some(climate));
    assert_eq!(filed(&s, "y"), Some(climate));
    assert_eq!(filed(&s, "w"), Some(env));
    assert_eq!(group_names(&s), vec!["Nature"]);
    assert_eq!((r.renamed, r.added, r.grouped, r.moved, r.skipped), (0, 1, 0, 2, 0));
}

#[test]
fn both_with_an_ungrouped_category_follows_it_into_the_ai_group() {
    let mut s = store_with(&["x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    let d = compare(
        vec![AiGroup { temp: 1, name: "Planet".into() }],
        vec![ai_cat(&s, 1, "Climate", Some(GroupRef::New(1)), &["x", "y"])],
        &[(1, pick(Choice::Both))],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    let climate = cat_by_name(&s, "Climate").unwrap();
    let planet = group_of(&s, env).expect("placed in the AI group");
    assert_eq!(group_of(&s, climate), Some(planet));
    assert_eq!(group_names(&s), vec!["Planet"]);
    assert_eq!((r.added, r.grouped, r.moved), (1, 1, 2));
}

#[test]
fn add_creates_in_chosen_group_and_skip_does_nothing() {
    let mut s = store_with(&["a", "b", "c"]);
    let science = s.create_group("Science").unwrap();
    let before = count_categories(&s);
    let d = compare(
        vec![AiGroup { temp: 1, name: "Cosmos".into() }, AiGroup { temp: 2, name: "Hobbies".into() }],
        vec![
            ai_cat(&s, 1, "Space", Some(GroupRef::New(1)), &["a", "b"]),
            ai_cat(&s, 2, "Gardening", Some(GroupRef::New(2)), &["c"]),
        ],
        &[
            (1, RowEdit { group: GroupEdit::Set(Some(GroupRef::Existing(science))), ..pick(Choice::Add) }),
            (2, pick(Choice::Skip)),
        ],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    let space = cat_by_name(&s, "Space").unwrap();
    assert_eq!(group_of(&s, space), Some(science));
    assert_eq!(filed(&s, "a"), Some(space));
    assert_eq!(filed(&s, "b"), Some(space));
    assert_eq!(filed(&s, "c"), None);
    assert_eq!(cat_by_name(&s, "Gardening"), None);
    assert_eq!(count_categories(&s), before + 1);
    assert_eq!(group_names(&s), vec!["Science"]);
    assert_eq!((r.added, r.moved, r.skipped), (1, 2, 0));
}

#[test]
fn add_to_ungrouped_and_to_a_new_ai_group() {
    let mut s = store_with(&["a", "b"]);
    let d = compare(
        vec![AiGroup { temp: 1, name: "Cosmos".into() }],
        vec![
            ai_cat(&s, 1, "Space", Some(GroupRef::New(1)), &["a"]),
            ai_cat(&s, 2, "Garden", Some(GroupRef::New(1)), &["b"]),
        ],
        &[(2, RowEdit { group: GroupEdit::Set(None), ..pick(Choice::Add) })],
    );
    save_and_apply(&mut s, &d).unwrap();
    let space = cat_by_name(&s, "Space").unwrap();
    let garden = cat_by_name(&s, "Garden").unwrap();
    assert!(group_of(&s, space).is_some());
    assert_eq!(group_of(&s, garden), None);
    assert_eq!(group_names(&s), vec!["Cosmos"]);
}

#[test]
fn ignored_and_unsent_terms_are_never_touched() {
    let mut s = store_with(&["a", "b", "c", "e", "x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y", "c"]);
    s.set_term_ignored(term_id(&s, "b"), true).unwrap();
    // b is ignored (an AI never gets it, but a draft naming it must not move it);
    // c and e were not sent, so the AI put them nowhere.
    let d = compare(
        vec![],
        vec![ai_cat(&s, 1, "Climate", None, &["x", "y", "a", "b"]), ai_cat(&s, 2, "Other", None, &["b"])],
        &[(1, pick(Choice::Ai))],
    );
    save_and_apply(&mut s, &d).unwrap();
    assert_eq!(filed(&s, "a"), Some(env));
    assert_eq!(filed(&s, "b"), None);
    let ignored: bool =
        s.conn().query_row("SELECT ignored FROM feed_terms WHERE name = ?1", ["b"], |r| r.get(0)).unwrap();
    assert!(ignored);
    assert_eq!(filed(&s, "c"), Some(env));
    assert_eq!(filed(&s, "e"), None);
}

#[test]
fn rename_to_a_taken_name_keeps_his_name_and_reports_it() {
    let mut s = store_with(&["b", "x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    mine_with(&s, "Economy", &["b"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "economy", None, &["x", "y"])], &[(1, pick(Choice::Ai))]);
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(cat_name(&s, env), "Environment");
    assert_eq!(r.renamed, 0);
    assert_eq!(r.names_kept, vec!["Environment".to_string()]);
    assert!(report_text(&r).contains("Kept your name for Environment (name taken)."));
}

#[test]
fn renames_may_go_through_a_name_freed_meanwhile() {
    let mut s = store_with(&["a1", "a2", "b1", "b2"]);
    let first = mine_with(&s, "First", &["a1", "a2"]);
    let second = mine_with(&s, "Second", &["b1", "b2"]);
    // "Second" is free only once Second itself is renamed to "Third".
    let d = compare(
        vec![],
        vec![ai_cat(&s, 1, "Second", None, &["a1", "a2"]), ai_cat(&s, 2, "Third", None, &["b1", "b2"])],
        &[(1, pick(Choice::Ai)), (2, pick(Choice::Ai))],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(cat_name(&s, first), "Second");
    assert_eq!(cat_name(&s, second), "Third");
    assert_eq!(r.renamed, 2);
    assert!(r.names_kept.is_empty());
}

#[test]
fn name_taken_on_add_refuses_apply() {
    let mut s = store_with(&["a", "z"]);
    mine_with(&s, "Tech", &["z"]);
    let before = count_categories(&s);
    let d = compare(
        vec![],
        vec![ai_cat(&s, 1, "tech", None, &["a"])],
        &[(1, RowEdit { pairing: Pairing::None, ..pick(Choice::Add) })],
    );
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    assert!(matches!(s.apply_compare_draft(id, &d), Err(Error::Invalid(m)) if m.contains("name taken")));
    assert_eq!(filed(&s, "a"), None);
    assert_eq!(count_categories(&s), before);
    assert_eq!(s.pending_compare_draft().unwrap().map(|p| p.0), Some(id));
}

#[test]
fn two_new_categories_with_one_name_refuse_apply() {
    let mut s = store_with(&["a", "b"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "Space", None, &["a"]), ai_cat(&s, 2, "space", None, &["b"])], &[]);
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    assert!(matches!(s.apply_compare_draft(id, &d), Err(Error::Invalid(m)) if m.contains("name taken")));
    assert_eq!(count_categories(&s), 0);
    assert_eq!(filed(&s, "a"), None);
}

#[test]
fn ungrouped_paired_category_takes_the_ai_group() {
    let mut s = store_with(&["e", "x", "y"]);
    let football = mine_with(&s, "Football", &["x", "y"]);
    let d = compare(
        vec![AiGroup { temp: 1, name: "Sport".into() }, AiGroup { temp: 2, name: "Politics".into() }],
        vec![
            ai_cat(&s, 1, "Soccer", Some(GroupRef::New(1)), &["x", "y"]),
            ai_cat(&s, 2, "Elections", Some(GroupRef::New(2)), &["e"]),
        ],
        &[(2, pick(Choice::Skip))],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(group_names(&s), vec!["Sport"]);
    let sport: i64 = s.conn().query_row("SELECT id FROM category_groups", [], |r| r.get(0)).unwrap();
    assert_eq!(group_of(&s, football), Some(sport));
    assert_eq!(cat_name(&s, football), "Football");
    assert_eq!(r.grouped, 1);
}

#[test]
fn grouped_paired_category_keeps_its_group() {
    let mut s = store_with(&["x", "y"]);
    let ball = s.create_group("Ball games").unwrap();
    let football = mine_with(&s, "Football", &["x", "y"]);
    s.move_category(football, Some(ball), 0).unwrap();
    let d = compare(
        vec![AiGroup { temp: 1, name: "Sport".into() }],
        vec![ai_cat(&s, 1, "Soccer", Some(GroupRef::New(1)), &["x", "y"])],
        &[(1, pick(Choice::Ai))],
    );
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(group_of(&s, football), Some(ball));
    assert_eq!(group_names(&s), vec!["Ball games"]);
    assert_eq!(r.grouped, 0);
}

#[test]
fn a_group_gone_meanwhile_lands_ungrouped_and_is_counted() {
    let mut s = store_with(&["a"]);
    let g = s.create_group("Science").unwrap();
    let d = compare(vec![], vec![ai_cat(&s, 1, "Space", Some(GroupRef::Existing(g)), &["a"])], &[]);
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    s.delete_group(g).unwrap();
    let r = s.apply_compare_draft(id, &d).unwrap();
    let space = cat_by_name(&s, "Space").unwrap();
    assert_eq!(group_of(&s, space), None);
    assert_eq!(filed(&s, "a"), Some(space));
    assert_eq!((r.added, r.moved, r.skipped), (1, 1, 1));
}

#[test]
fn stale_term_is_skipped_and_counted() {
    let mut s = store_with(&["a", "x", "y"]);
    let env = mine_with(&s, "Environment", &["x", "y"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "Climate", None, &["a", "x", "y"])], &[]);
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    s.set_term_ignored(term_id(&s, "a"), true).unwrap();
    let r = s.apply_compare_draft(id, &d).unwrap();
    assert_eq!(r.skipped, 1);
    assert_eq!(r.moved, 0);
    assert_eq!(filed(&s, "a"), None);
    assert_eq!(filed(&s, "x"), Some(env));
}

#[test]
fn a_term_listed_twice_moves_once() {
    let mut s = store_with(&["a"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "One", None, &["a", "a"]), ai_cat(&s, 2, "Two", None, &["a"])], &[]);
    let mine = s.compare_mine().unwrap();
    let (mv, _) = moves(&d, &mine, &rows(&d, &mine, &Fill::empty(Detail::Detailed), Detail::Detailed));
    assert_eq!(mv.len(), 1);
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(filed(&s, "a"), cat_by_name(&s, "One"));
    assert_eq!((r.added, r.moved, r.skipped), (2, 1, 0));
}

#[test]
fn apply_twice_is_not_found() {
    let mut s = store_with(&["a"]);
    let d = compare(vec![], vec![ai_cat(&s, 1, "Space", None, &["a"])], &[]);
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    s.apply_compare_draft(id, &d).unwrap();
    assert!(matches!(s.apply_compare_draft(id, &d), Err(Error::NotFound)));
    assert_eq!(s.pending_compare_draft().unwrap(), None);
    assert_eq!(count_categories(&s), 1);
}

#[test]
fn report_text_reads_naturally() {
    let r = CompareReport { renamed: 2, added: 5, moved: 41, ..Default::default() };
    assert_eq!(report_text(&r), "Renamed 2, added 5 categories, moved 41 terms.");
    assert_eq!(report_text(&CompareReport::default()), "Nothing changed.");
    let r = CompareReport { added: 1, grouped: 3, moved: 1, skipped: 2, ..Default::default() };
    assert_eq!(
        report_text(&r),
        "Added 1 category, placed 3 in groups, moved 1 term. 2 changes were skipped because things changed meanwhile."
    );
}

#[test]
fn term_rows_names_exactly_the_given_terms() {
    let s = store_with(&["Tekoäly", "Avaruus", "Sää"]);
    let (a, b, c) = (term_id(&s, "Tekoäly"), term_id(&s, "Avaruus"), term_id(&s, "Sää"));
    // An ignored term is still named: the draft may hold it.
    s.set_term_ignored(c, true).unwrap();
    let rows = s.term_rows(&[c, a, 9_999, a]).unwrap();
    let names: Vec<(i64, &str, &str)> = rows.iter().map(|t| (t.id, t.name.as_str(), t.feed_title.as_str())).collect();
    assert_eq!(names.len(), 2, "known ids only, each once");
    let f = "https://a.example/rss";
    assert!(names.contains(&(a, "Tekoäly", f)) && names.contains(&(c, "Sää", f)));
    assert!(!rows.iter().any(|t| t.id == b));
    assert!(s.term_rows(&[]).unwrap().is_empty());
}

#[test]
fn apply_refuses_a_full_group() {
    let mut s = store_with(&["a", "b"]);
    let sport = s.create_group("Sport").unwrap();
    s.set_group_limit(sport, Some(1)).unwrap();
    let held = s.create_category("Tennis").unwrap();
    s.conn().execute("UPDATE categories SET group_id = ?1 WHERE id = ?2", [sport, held]).unwrap();
    let before = count_categories(&s);
    let d = compare(
        vec![],
        vec![
            ai_cat(&s, 1, "Golf", Some(GroupRef::Existing(sport)), &["a"]),
            ai_cat(&s, 2, "Chess", Some(GroupRef::Existing(sport)), &["b"]),
        ],
        &[],
    );
    let id = s.save_compare_draft(&d, Provider::Anthropic, "m").unwrap();
    assert!(matches!(
        s.apply_compare_draft(id, &d),
        Err(Error::GroupFull { name, count: 1, limit: 1, .. }) if name == "Sport"
    ));
    assert_eq!(count_categories(&s), before);
    assert_eq!(filed(&s, "a"), None);
    assert_eq!(s.pending_compare_draft().unwrap().map(|p| p.0), Some(id));
}

// ---- merges that make room -------------------------------------------------

/// Sport (limit 2) holds Hockey [jääkiekko] and Jääkiekko [nhl]; "golf" is unsorted.
fn full_sport() -> (Store, i64, i64, i64) {
    let mut s = store_with(&["jääkiekko", "nhl", "golf"]);
    let sport = s.create_group("Sport").unwrap();
    s.set_group_limit(sport, Some(2)).unwrap();
    let hockey = mine_with(&s, "Hockey", &["jääkiekko"]);
    let jaakiekko = mine_with(&s, "Jääkiekko", &["nhl"]);
    s.move_category(hockey, Some(sport), 0).unwrap();
    s.move_category(jaakiekko, Some(sport), 1).unwrap();
    (s, sport, hockey, jaakiekko)
}

/// Merge Hockey + Jääkiekko (kept: Jääkiekko) and add Golf to Sport.
fn merge_and_golf(s: &Store, sport: i64, hockey: i64, jaakiekko: i64, name: &str) -> CompareDraft {
    let mut d = compare(
        vec![],
        vec![ai_cat(s, 1, "Golf", Some(GroupRef::Existing(sport)), &["golf"])],
        &[(1, pick(Choice::Add))],
    );
    d.proposal.merges = vec![AiMerge { temp: 1, name: name.into(), kept: jaakiekko, members: vec![hockey, jaakiekko] }];
    d
}

#[test]
fn apply_merges_then_adds_into_the_room() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    let d = merge_and_golf(&s, sport, hockey, jaakiekko, "Jääkiekko");
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!((r.merged, r.merged_from, r.added, r.skipped), (1, 2, 1, 0));
    assert_eq!(cat_by_name(&s, "Hockey"), None);
    assert_eq!(filed(&s, "jääkiekko"), Some(jaakiekko));
    let golf = cat_by_name(&s, "Golf").unwrap();
    assert_eq!(group_of(&s, golf), Some(sport));
    assert_eq!(s.fill().unwrap().of(Some(sport)).count, 2);
    assert_eq!(report_text(&r), "Merged 2 categories into 1, added 1 category, moved 1 term.");
}

#[test]
fn undo_brings_the_merged_categories_back() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    let d = merge_and_golf(&s, sport, hockey, jaakiekko, "Jääkiekko");
    save_and_apply(&mut s, &d).unwrap();
    let entry = s.history().unwrap().into_iter().next().unwrap();
    assert_eq!(entry.kind, juttusihti_core::category_history::HistoryKind::Simplify);
    assert!(entry.summary.starts_with("AI suggestions: merged 2 categories into 1"), "{}", entry.summary);
    s.undo(entry.id).unwrap();
    let back = cat_by_name(&s, "Hockey").unwrap();
    assert_eq!(filed(&s, "jääkiekko"), Some(back));
}

#[test]
fn apply_merges_the_members_as_edited() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    s.set_group_limit(sport, Some(3)).unwrap();
    let pesis = mine_with(&s, "Pesäpallo", &[]);
    s.move_category(pesis, Some(sport), 2).unwrap();
    let mut d = merge_and_golf(&s, sport, hockey, jaakiekko, "Lajit");
    // Jääkiekko (the AI's kept) out, Pesäpallo in: Hockey has the most terms, so it is kept.
    d.merges.insert(1, MergeEdit { members: Some(vec![hockey, pesis]), ..MergeEdit::default() });
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!((r.merged, r.merged_from, r.added), (1, 2, 1));
    assert_eq!(cat_by_name(&s, "Pesäpallo"), None);
    assert_eq!(cat_by_name(&s, "Lajit"), Some(hockey));
    assert_eq!(cat_by_name(&s, "Jääkiekko"), Some(jaakiekko), "left out of the merge");
    let entry = s.history().unwrap().into_iter().next().unwrap();
    s.undo(entry.id).unwrap();
    assert!(cat_by_name(&s, "Pesäpallo").is_some());
    assert_eq!(cat_by_name(&s, "Hockey"), Some(hockey));
}

#[test]
fn a_skipped_merge_leaves_the_group_full() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    let mut d = merge_and_golf(&s, sport, hockey, jaakiekko, "Jääkiekko");
    d.merges.insert(1, MergeEdit { skip: true, ..MergeEdit::default() });
    assert!(matches!(save_and_apply(&mut s, &d), Err(Error::GroupFull { .. })));
    assert_eq!(count_categories(&s), 2, "nothing changed");
}

#[test]
fn a_merge_whose_member_is_gone_is_skipped() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    let mut d = merge_and_golf(&s, sport, hockey, jaakiekko, "Jääkiekko");
    d.edits.insert(1, pick(Choice::Skip));
    s.delete_category(hockey).unwrap();
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!((r.merged, r.skipped), (0, 1));
    assert!(s.history().unwrap().is_empty());
}

#[test]
fn apply_refuses_a_taken_merge_name() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    mine_with(&s, "Tennis", &[]);
    let d = merge_and_golf(&s, sport, hockey, jaakiekko, "tennis");
    assert!(matches!(save_and_apply(&mut s, &d), Err(Error::Invalid(m)) if m.contains("name taken")));
    assert_eq!(cat_by_name(&s, "Hockey"), Some(hockey), "nothing changed");
}

#[test]
fn ai_on_the_kept_row_keeps_the_merge_name() {
    let (mut s, sport, hockey, jaakiekko) = full_sport();
    let mut d = merge_and_golf(&s, sport, hockey, jaakiekko, "Pallopelit");
    d.proposal.categories.push(ai_cat(&s, 2, "Ice hockey", Some(GroupRef::Existing(sport)), &["nhl"]));
    d.edits.insert(2, RowEdit { pairing: Pairing::With(jaakiekko), choice: Some(Choice::Ai), ..RowEdit::default() });
    let r = save_and_apply(&mut s, &d).unwrap();
    assert_eq!(cat_name(&s, jaakiekko), "Pallopelit");
    assert_eq!(r.renamed, 0);
    let entry = s.history().unwrap().into_iter().next().unwrap();
    s.undo(entry.id).unwrap();
    assert_eq!(cat_name(&s, jaakiekko), "Jääkiekko", "Undo restores the name");
}
