use juttusihti_core::research::NewSuggestion;
use juttusihti_core::review::{ReviewKind, ReviewTarget};
use juttusihti_core::search::{SearchQuery, matching_ids};
use juttusihti_core::store::Store;
use juttusihti_core::*;

fn seeded() -> (Store, Vec<i64>, i64, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let f =
        s.add_feed(&NewFeed { url: "https://f.example/rss".into(), title: "F".into(), ..Default::default() }).unwrap();
    let entries: Vec<NewArticle> = (0..4)
        .map(|i| NewArticle {
            guid: format!("{i}"),
            url: Some(format!("https://f.example/{i}")),
            title: format!("Artikkeli {i} Helsingistä"),
            summary: None,
            content: None,
            author: None,
            published_at: Some(1_790_812_800 + i),
            terms: vec![],
        })
        .collect();
    s.ingest(f, &entries).unwrap();
    let ids = matching_ids(s.conn(), &SearchQuery::default(), 10).unwrap();
    let s1 = s.create_session(&serde_json::json!({}), &ids).unwrap();
    let s2 = s.create_session(&serde_json::json!({}), &ids).unwrap();
    (s, ids, s1, s2)
}

fn suggestion(s: &Store, session: i64, kind: &str) -> i64 {
    s.record_suggestion(&NewSuggestion {
        session_id: Some(session),
        kind: kind.into(),
        payload: serde_json::json!({"summary": "S", "key_points": [], "open_questions": []}),
        provider: "anthropic".into(),
        model: "m".into(),
        prompt_version: "v".into(),
        confidence: None,
        evidence: None,
    })
    .unwrap()
}

#[test]
fn queues_are_scoped_to_their_session() {
    let (mut s, ids, s1, s2) = seeded();
    let sg1 = suggestion(&s, s1, "extraction");
    let sg2 = suggestion(&s, s2, "extraction");
    let hki = s.resolve_entity(EntityKind::Place, "Helsinki").unwrap();
    s.link_entity(ids[0], hki, "event_location", Some("Helsingistä"), Origin::Ai, Some(sg1)).unwrap();
    s.link_entity(ids[1], hki, "mentioned", None, Origin::Ai, Some(sg2)).unwrap();
    s.relate(ids[0], ids[1], RelationshipKind::SameEvent, Origin::Ai, Some("same"), Some(0.9), Some(sg1)).unwrap();
    s.record_relevance(ids[0], Some(s1), "relevant", Some("on topic"), Origin::Ai, Some(sg1)).unwrap();
    s.record_relevance(ids[1], Some(s1), "clickbait", Some("bait"), Origin::Ai, Some(sg1)).unwrap();

    let c = s.review_counts(s1).unwrap();
    assert_eq!((c.entities, c.relationships, c.flagged, c.on_topic, c.has_summary), (1, 1, 1, 1, false));
    assert_eq!(s.review_counts(s2).unwrap().entities, 1);

    let m = s.session_names(s1, true, 100).unwrap().remove(0).mentions;
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].entity_name, "Helsinki");
    assert_eq!(m[0].evidence.as_deref(), Some("Helsingistä"));
    s.decide_review(ReviewTarget::Mention(m[0].mention_id), Status::Confirmed).unwrap();
    assert!(s.session_names(s1, true, 100).unwrap().is_empty());
    assert_eq!(s.session_names(s1, false, 100).unwrap().len(), 1, "decided items stay visible in the full list");

    let r = s.session_relationships(s1, true, 100).unwrap();
    assert_eq!(r[0].kind, RelationshipKind::SameEvent);
    s.retype_relationship(r[0].id, RelationshipKind::FollowUp).unwrap();
    let all = s.session_relationships(s1, false, 100).unwrap();
    assert_eq!((all[0].kind, all[0].status), (RelationshipKind::FollowUp, Status::Confirmed));

    // Each tab's buttons decide what that tab lists, and nothing on the other.
    let left = |s: &Store| {
        let c = s.review_counts(s1).unwrap();
        (c.flagged, c.on_topic)
    };
    let all = |kind| ReviewTarget::All { session: s1, kind };
    assert_eq!(s.decide_review(all(ReviewKind::Flagged), Status::Confirmed).unwrap().len(), 1);
    assert_eq!(left(&s), (0, 1));
    let undo = s.decide_review(all(ReviewKind::OnTopic), Status::Rejected).unwrap();
    assert_eq!((undo.len(), left(&s)), (1, (0, 0)));
    assert_eq!((s.undo_review(&undo).unwrap(), left(&s)), (1, (0, 1)));
    assert_eq!(
        s.decide_review(ReviewTarget::All { session: s2, kind: ReviewKind::Entities }, Status::Rejected).unwrap().len(),
        1
    );
}

#[test]
fn hiding_dismissed_articles_is_reversible_and_needs_confirmation() {
    let (mut s, ids, s1, _) = seeded();
    s.record_relevance(ids[0], Some(s1), "clickbait", None, Origin::Ai, None).unwrap();
    let hide = SearchQuery { hide_dismissed: true, ..Default::default() };
    assert_eq!(matching_ids(s.conn(), &hide, 10).unwrap().len(), 4, "AI suggestion alone hides nothing");
    let row = s.session_flagged(s1, true, 10).unwrap().remove(0);
    s.decide_review(ReviewTarget::Relevance(row.id), Status::Confirmed).unwrap();
    assert_eq!(matching_ids(s.conn(), &hide, 10).unwrap().len(), 3);
    assert_eq!(matching_ids(s.conn(), &SearchQuery::default(), 10).unwrap().len(), 4, "nothing is deleted");
}

#[test]
fn user_relevance_is_not_overwritten_by_ai() {
    let (s, ids, s1, _) = seeded();
    s.record_relevance(ids[0], Some(s1), "relevant", Some("mine"), Origin::User, None).unwrap();
    s.record_relevance(ids[0], Some(s1), "clickbait", Some("ai"), Origin::Ai, None).unwrap();
    let row = &s.session_on_topic(s1, false, 10).unwrap()[0];
    assert_eq!((row.class.as_str(), row.status), ("relevant", Status::Confirmed));
    assert!(s.record_relevance(ids[0], Some(s1), "spam", None, Origin::Ai, None).is_err());
}

#[test]
fn summary_and_titles() {
    let (s, ids, s1, s2) = seeded();
    assert!(s.session_summary(s1).unwrap().is_none());
    suggestion(&s, s1, "summary");
    assert!(s.review_counts(s1).unwrap().has_summary);
    assert_eq!(s.session_summary(s1).unwrap().unwrap()["summary"], "S");
    assert!(s.session_summary(s2).unwrap().is_none());
    let titles = s.article_titles(&[ids[0], 999]).unwrap();
    assert_eq!(titles.len(), 1);
}

#[test]
fn locations_carry_provenance_and_user_placement() {
    let (s, ids, s1, s2) = seeded();
    let loc = |name: &str, role| juttusihti_core::research::NewLocation {
        place_name: name.into(),
        country: None,
        coordinates: None,
        role,
        evidence: Some(name.into()),
        confidence: None,
        coordinate_source: None,
        ambiguous: name == "Springfield",
        lookup_name: None,
        town: None,
        language: None,
    };
    let hki = s.add_location(ids[0], &loc("Helsinki", LocationRole::Event), Origin::Ai).unwrap();
    let spr = s.add_location(ids[1], &loc("Springfield", LocationRole::Mentioned), Origin::Ai).unwrap();
    let rows = s.locations(Some(s1), 100).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|r| r.coordinates.is_none() && r.status == Status::Suggested),
        "AI places have no coordinates"
    );
    assert!(rows.iter().find(|r| r.id == spr).unwrap().ambiguous);

    s.set_location_coordinates(hki, Some((60.17, 24.94))).unwrap();
    let h = s.locations(None, 100).unwrap().into_iter().find(|r| r.id == hki).unwrap();
    assert_eq!(h.coordinates, Some((60.17, 24.94)));
    assert_eq!((h.coordinate_source.as_deref(), h.status), (Some("user"), Status::Confirmed));
    assert!(s.set_location_coordinates(hki, Some((91.0, 0.0))).is_err());
    assert!(s.set_location_coordinates(hki, Some((f64::NAN, 0.0))).is_err());

    s.decide_location(spr, Status::Rejected).unwrap();
    assert_eq!(s.locations(None, 100).unwrap().len(), 1, "rejected locations are hidden");
    s.set_location_coordinates(hki, None).unwrap();
    assert_eq!(s.locations(None, 100).unwrap()[0].coordinates, None);
    let _ = s2;
}

/// The status of every mention of `entity`, by article.
fn mention_statuses(s: &Store, entity: i64) -> Vec<(i64, Status)> {
    let mut q = s
        .conn()
        .prepare("SELECT article_id, status FROM article_entities WHERE entity_id = ?1 ORDER BY article_id, role")
        .unwrap();
    q.query_map([entity], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn a_name_decision_skips_decided_mentions_and_other_runs() {
    let (mut s, mut ids, s1, s2) = seeded();
    ids.sort_unstable();
    let (sg1, sg2) = (suggestion(&s, s1, "extraction"), suggestion(&s, s2, "extraction"));
    let hki = s.resolve_entity(EntityKind::Place, "Helsinki").unwrap();
    for (article, sg) in [(ids[0], sg1), (ids[1], sg1), (ids[2], sg1), (ids[3], sg2)] {
        s.link_entity(article, hki, "mentioned", None, Origin::Ai, Some(sg)).unwrap();
    }
    let first: i64 =
        s.conn().query_row("SELECT id FROM article_entities WHERE article_id = ?1", [ids[0]], |r| r.get(0)).unwrap();
    assert_eq!(s.decide_review(ReviewTarget::Mention(first), Status::Confirmed).unwrap().len(), 1);

    let undo = s.decide_review(ReviewTarget::Name { session: s1, entity: hki }, Status::Rejected).unwrap();
    assert_eq!(undo.len(), 2);
    let after = |a, b| vec![(ids[0], Status::Confirmed), (ids[1], a), (ids[2], b), (ids[3], Status::Suggested)];
    assert_eq!(mention_statuses(&s, hki), after(Status::Rejected, Status::Rejected));
    assert_eq!(s.undo_review(&undo).unwrap(), 2);
    assert_eq!(mention_statuses(&s, hki), after(Status::Suggested, Status::Suggested));
}

#[test]
fn bulk_decisions_cover_more_than_a_page_and_undo() {
    let (mut s, ids, s1, _) = seeded();
    let sg = suggestion(&s, s1, "extraction");
    for i in 0..301 {
        let e = s.resolve_entity(EntityKind::Person, &format!("Nimi {i}")).unwrap();
        s.link_entity(ids[0], e, "mentioned", None, Origin::Ai, Some(sg)).unwrap();
    }
    let count = |s: &Store, st: Status| -> i64 {
        s.conn().query_row("SELECT count(*) FROM article_entities WHERE status = ?1", [st], |r| r.get(0)).unwrap()
    };
    let all = ReviewTarget::All { session: s1, kind: ReviewKind::Entities };
    let undo = s.decide_review(all, Status::Rejected).unwrap();
    assert_eq!((undo.len(), count(&s, Status::Rejected)), (301, 301));
    assert!(s.decide_review(all, Status::Confirmed).unwrap().is_empty(), "nothing is left to decide");
    assert_eq!(s.undo_review(&undo).unwrap(), 301);
    assert_eq!(count(&s, Status::Suggested), 301);
}

#[test]
fn undo_brings_back_a_links_type() {
    let (mut s, ids, s1, _) = seeded();
    let sg = suggestion(&s, s1, "relationship");
    let id = s.relate(ids[0], ids[1], RelationshipKind::SameEvent, Origin::Ai, None, Some(0.9), Some(sg)).unwrap();
    let undo = s.retype_relationship(id, RelationshipKind::FollowUp).unwrap();
    assert_eq!(s.undo_review(&undo).unwrap(), 1);
    let link: (RelationshipKind, Status, String) = s
        .conn()
        .query_row("SELECT kind, status, origin FROM article_relationships WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(link, (RelationshipKind::SameEvent, Status::Suggested, "ai".into()));
}

#[test]
fn undo_leaves_a_newer_decision_alone() {
    let (mut s, ids, s1, _) = seeded();
    let sg = suggestion(&s, s1, "extraction");
    let hki = s.resolve_entity(EntityKind::Place, "Helsinki").unwrap();
    s.link_entity(ids[0], hki, "mentioned", None, Origin::Ai, Some(sg)).unwrap();
    let id: i64 = s.conn().query_row("SELECT id FROM article_entities", [], |r| r.get(0)).unwrap();
    let older = s.decide_review(ReviewTarget::Mention(id), Status::Rejected).unwrap();
    s.decide_review(ReviewTarget::Mention(id), Status::Confirmed).unwrap();
    assert_eq!(s.undo_review(&older).unwrap(), 0);
    assert_eq!(mention_statuses(&s, hki), vec![(ids[0], Status::Confirmed)]);
}

#[test]
fn deciding_a_missing_row_is_not_found() {
    let (mut s, ..) = seeded();
    for t in [ReviewTarget::Mention(999), ReviewTarget::Relationship(999), ReviewTarget::Relevance(999)] {
        assert!(matches!(s.decide_review(t, Status::Confirmed), Err(Error::NotFound)), "{t:?}");
    }
    assert!(matches!(s.retype_relationship(999, RelationshipKind::Related), Err(Error::NotFound)));
}

#[test]
fn names_are_grouped_with_the_most_mentioned_first() {
    let (mut s, ids, s1, _) = seeded();
    let sg = suggestion(&s, s1, "extraction");
    let oulu = s.resolve_entity(EntityKind::Place, "Oulu").unwrap();
    let hki = s.resolve_entity(EntityKind::Place, "Helsinki").unwrap();
    let akaa = s.resolve_entity(EntityKind::Place, "akaa").unwrap();
    for (article, entity, role) in [
        (ids[0], oulu, "mentioned"),
        (ids[0], hki, "event_location"),
        (ids[0], hki, "mentioned"),
        (ids[1], hki, "mentioned"),
        (ids[2], akaa, "mentioned"),
    ] {
        s.link_entity(article, entity, role, None, Origin::Ai, Some(sg)).unwrap();
    }
    let names = s.session_names(s1, true, 100).unwrap();
    assert_eq!(names.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Helsinki", "akaa", "Oulu"]);
    assert_eq!((names[0].articles, names[0].unchecked, names[0].mentions.len()), (2, 3, 3));
    assert_eq!(s.review_counts(s1).unwrap().entities, 3, "names, not mentions");

    let first = s.session_names(s1, true, 1).unwrap();
    assert_eq!((first.len(), first[0].mentions.len()), (1, 3), "the limit never cuts a name in half");
    let undo = s.decide_review(ReviewTarget::Name { session: s1, entity: hki }, Status::Confirmed).unwrap();
    assert_eq!(undo.len(), 3, "both roles in one article are decided");
    let all = s.session_names(s1, false, 100).unwrap();
    assert_eq!((all[0].name.as_str(), all[0].unchecked), ("Helsinki", 0));
}

#[test]
fn checked_items_include_the_wrong_ones() {
    let (mut s, ids, s1, _) = seeded();
    let sg = suggestion(&s, s1, "extraction");
    let hki = s.resolve_entity(EntityKind::Place, "Helsinki").unwrap();
    s.link_entity(ids[0], hki, "mentioned", None, Origin::Ai, Some(sg)).unwrap();
    s.relate(ids[0], ids[1], RelationshipKind::Related, Origin::Ai, None, None, Some(sg)).unwrap();
    s.record_relevance(ids[0], Some(s1), "clickbait", None, Origin::Ai, Some(sg)).unwrap();
    for kind in [ReviewKind::Entities, ReviewKind::Relationships, ReviewKind::Flagged] {
        assert_eq!(s.decide_review(ReviewTarget::All { session: s1, kind }, Status::Rejected).unwrap().len(), 1);
    }
    assert!(s.session_names(s1, true, 10).unwrap().is_empty());
    assert!(s.session_relationships(s1, true, 10).unwrap().is_empty());
    assert!(s.session_flagged(s1, true, 10).unwrap().is_empty());
    assert_eq!(s.session_names(s1, false, 10).unwrap()[0].mentions[0].status, Status::Rejected);
    assert_eq!(s.session_relationships(s1, false, 10).unwrap()[0].status, Status::Rejected);
    assert_eq!(s.session_flagged(s1, false, 10).unwrap()[0].status, Status::Rejected);
}

#[test]
fn clickbait_and_repeats_come_first() {
    let (s, ids, s1, _) = seeded();
    for (id, class) in ids.iter().zip(["relevant", "low_information", "clickbait", "duplicate"]) {
        s.record_relevance(*id, Some(s1), class, None, Origin::Ai, None).unwrap();
    }
    let rows = s.session_flagged(s1, true, 10).unwrap();
    let classes: Vec<_> = rows.iter().map(|r| r.class.as_str()).collect();
    assert_eq!(classes, ["clickbait", "duplicate", "low_information"]);
}

#[test]
fn articles_on_the_topic_are_listed_the_surest_first() {
    let (mut s, ids, s1, s2) = seeded();
    for (id, class) in ids.iter().zip(["possibly_relevant", "unrelated", "relevant", "clickbait"]) {
        s.record_relevance(*id, Some(s1), class, None, Origin::Ai, None).unwrap();
    }
    let rows = s.session_on_topic(s1, true, 10).unwrap();
    let classes: Vec<_> = rows.iter().map(|r| r.class.as_str()).collect();
    assert_eq!(classes, ["relevant", "possibly_relevant"]);
    assert!(s.review_counts(s1).unwrap().has_topic && !s.review_counts(s2).unwrap().has_topic);
    // A run that asked for a topic and found nothing still has the list.
    let none = s.create_session(&serde_json::json!({"tasks": ["labels", "relevance"]}), &ids).unwrap();
    let c = s.review_counts(none).unwrap();
    assert_eq!((c.has_topic, c.on_topic), (true, 0));
}

#[test]
fn repeating_a_decision_changes_nothing() {
    let (mut s, ids, s1, _) = seeded();
    s.record_relevance(ids[0], Some(s1), "clickbait", None, Origin::Ai, None).unwrap();
    let id = s.session_flagged(s1, true, 1).unwrap()[0].id;
    assert_eq!(s.decide_review(ReviewTarget::Relevance(id), Status::Rejected).unwrap().len(), 1);
    assert!(s.decide_review(ReviewTarget::Relevance(id), Status::Rejected).unwrap().is_empty());
}

#[test]
fn only_what_can_be_hidden_counts_as_flagged() {
    let (s, ids, s1, _) = seeded();
    for (id, class) in ids.iter().zip(["relevant", "possibly_relevant", "clickbait", "unrelated"]) {
        s.record_relevance(*id, Some(s1), class, None, Origin::Ai, None).unwrap();
    }
    let c = s.review_counts(s1).unwrap();
    assert_eq!((c.flagged, c.on_topic), (2, 2));
}

#[test]
fn a_damaged_result_counts_as_none() {
    let (s, _, s1, _) = seeded();
    for damaged in ["'not json'", "x'00'"] {
        suggestion(&s, s1, "summary");
        suggestion(&s, s1, "answer");
        s.conn().execute(&format!("UPDATE ai_suggestions SET payload_json = {damaged}"), []).unwrap();
        assert_eq!((s.session_summary(s1).unwrap(), s.session_answer(s1).unwrap()), (None, None), "{damaged}");
        let c = s.review_counts(s1).unwrap();
        assert!(!c.has_summary && !c.has_answer, "{damaged}");
    }
    // One made again is the one that counts.
    suggestion(&s, s1, "answer");
    assert!(s.review_counts(s1).unwrap().has_answer);
    // A lookup that fails is still an error.
    s.conn().execute_batch("ALTER TABLE ai_suggestions RENAME COLUMN payload_json TO unreadable").unwrap();
    assert!(s.session_answer(s1).is_err() && s.review_counts(s1).is_err());
}

#[test]
fn review_counts_see_an_answer() {
    let (s, _, s1, s2) = seeded();
    assert!(!s.review_counts(s1).unwrap().has_answer);
    assert_eq!(s.session_answer(s1).unwrap(), None);
    suggestion(&s, s1, "summary");
    assert!(!s.review_counts(s1).unwrap().has_answer);
    suggestion(&s, s1, "answer");
    assert!(s.review_counts(s1).unwrap().has_answer);
    assert!(s.session_answer(s1).unwrap().is_some());
    assert!(!s.review_counts(s2).unwrap().has_answer);
}
