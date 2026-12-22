use jiff::civil::date;
use jiff::tz::TimeZone;
use juttusihti_core::categories::{CategoryId, GroupId};
use juttusihti_core::store::Store;
use juttusihti_core::timeline::{GridRow, SQUARE_LIMIT, TimelineFilter, TimelineGrid, TimelineRow};
use juttusihti_core::timeline_period::{Period, PeriodKind};
use juttusihti_core::*;

const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;

struct Fixture {
    s: Store,
    /// Seven UTC days, 2026-12-15 to 2026-12-21.
    p: Period,
    yle: FeedId,
    /// A feed placed in the Sport group.
    sport_feed: FeedId,
    news: GroupId,
    sport: GroupId,
    politics: CategoryId,
    crime: CategoryId,
    hockey: CategoryId,
    misc: CategoryId,
    /// Politics and Crime (day 0); Politics (day 0); Misc (day 2); Hockey (day 3);
    /// none, from the Sport feed (day 3); none (day 6).
    ids: Vec<ArticleId>,
}

fn week(last: jiff::civil::Date) -> Period {
    Period::ending(PeriodKind::Week, last, &TimeZone::UTC).unwrap()
}

fn feed(s: &Store, title: &str) -> FeedId {
    s.add_feed(&NewFeed { url: format!("https://{title}.example/rss"), title: title.into(), ..Default::default() })
        .unwrap()
}

fn entry(guid: &str, at: Option<i64>, terms: &[&str]) -> NewArticle {
    NewArticle {
        guid: guid.into(),
        url: Some(format!("https://news.example/{guid}")),
        title: format!("Story {guid}"),
        summary: None,
        content: None,
        author: None,
        published_at: at,
        terms: terms.iter().map(|t| NewTerm { name: t.to_string(), scheme: String::new() }).collect(),
    }
}

fn id_of(s: &Store, guid: &str) -> ArticleId {
    s.conn().query_row("SELECT id FROM articles WHERE guid = ?1", [guid], |r| r.get(0)).unwrap()
}

fn fixture() -> Fixture {
    let mut s = Store::open_in_memory().unwrap();
    let p = week(date(2026, 12, 21));
    let (yle, sport_feed) = (feed(&s, "Yle"), feed(&s, "Lehti"));
    let (news, sport) = (s.create_group("News").unwrap(), s.create_group("Sport").unwrap());
    let mut category = |name: &str, group: Option<GroupId>, i: usize| {
        let c = s.create_category(name).unwrap();
        s.move_category(c, group, i).unwrap();
        c
    };
    let politics = category("Politics", Some(news), 0);
    let crime = category("Crime", Some(news), 1);
    category("Weather", Some(news), 2);
    let hockey = category("Hockey", Some(sport), 0);
    let misc = category("Misc", None, 0);
    s.set_feed_group(sport_feed, Some(sport)).unwrap();
    let at = |day: i64| Some(p.edges[0] + day * DAY + 12 * HOUR);
    s.ingest(
        yle,
        &[
            entry("a", at(0), &["Politics", "Crime"]),
            entry("b", at(0), &["Politics"]),
            entry("c", at(2), &["Misc"]),
            entry("f", at(6), &[]),
        ],
    )
    .unwrap();
    s.ingest(sport_feed, &[entry("d", at(3), &["Hockey"]), entry("e", at(3), &[])]).unwrap();
    let ids = ["a", "b", "c", "d", "e", "f"].iter().map(|g| id_of(&s, g)).collect();
    Fixture { s, p, yle, sport_feed, news, sport, politics, crime, hockey, misc, ids }
}

impl Fixture {
    fn grid(&self, f: &TimelineFilter) -> TimelineGrid {
        self.s.timeline_grid(f, &self.p).unwrap()
    }
    fn all(&self) -> TimelineGrid {
        self.grid(&TimelineFilter::default())
    }
    /// Suggests (or with `Origin::User` confirms) a new label on the articles at `at`.
    fn label(&self, name: &str, at: &[usize], origin: Origin) -> LabelId {
        let label = self.s.create_label(name).unwrap();
        for i in at {
            self.s.tag_article(self.ids[*i], label, origin, None).unwrap();
        }
        label
    }
}

/// Every row, children included.
fn flat(rows: &[GridRow]) -> Vec<&GridRow> {
    rows.iter().flat_map(|r| std::iter::once(r).chain(&r.children)).collect()
}

fn row(g: &TimelineGrid, row: TimelineRow) -> Option<&GridRow> {
    flat(&g.rows).into_iter().find(|r| r.row == row)
}

fn counts(g: &TimelineGrid, r: TimelineRow) -> Vec<u64> {
    row(g, r).map(|r| r.counts.clone()).unwrap_or_default()
}

#[test]
fn an_article_counts_once_per_row() {
    let f = fixture();
    let g = f.all();
    assert_eq!(counts(&g, TimelineRow::Category(f.politics)), [2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(counts(&g, TimelineRow::Category(f.crime)), [1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(counts(&g, TimelineRow::Group(f.news)), [2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(counts(&g, TimelineRow::All), [2, 0, 1, 2, 0, 0, 1]);
    assert_eq!(row(&g, TimelineRow::All).unwrap().total, 6);
}

#[test]
fn rows_follow_the_sidebar() {
    let f = fixture();
    let g = f.all();
    let names: Vec<&str> = g.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["All news", "News", "Sport", "Ungrouped", "Uncategorized"]);
    let children: Vec<&str> = g.rows[1].children.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(children, ["Politics", "Crime"], "Weather has no news");
    assert_eq!(g.rows[3].children[0].row, TimelineRow::Category(f.misc));
}

#[test]
fn a_feed_in_a_group_counts_in_it() {
    let f = fixture();
    let g = f.all();
    assert_eq!(counts(&g, TimelineRow::Group(f.sport)), [0, 0, 0, 2, 0, 0, 0]);
    assert_eq!(counts(&g, TimelineRow::Category(f.hockey)), [0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(counts(&g, TimelineRow::Uncategorized), [0, 0, 0, 1, 0, 0, 1]);
    f.s.conn().execute("DELETE FROM articles WHERE id = ?1", [f.ids[3]]).unwrap();
    let g = f.all();
    let sport = row(&g, TimelineRow::Group(f.sport)).unwrap();
    assert_eq!((sport.total, sport.children.len()), (1, 0));
}

#[test]
fn hidden_categories_are_left_out() {
    let f = fixture();
    f.s.set_category_hidden(f.crime, true).unwrap();
    let g = f.all();
    assert_eq!(counts(&g, TimelineRow::Category(f.politics)), [1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(row(&g, TimelineRow::Category(f.crime)), None);
    assert_eq!(counts(&g, TimelineRow::Group(f.news))[0], 1);
    assert_eq!(counts(&g, TimelineRow::All)[0], 1);
}

#[test]
fn undated_articles_use_fetch_time() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("undated", None, &[])]).unwrap();
    let today = jiff::Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    let q = TimelineFilter { text: "undated".into(), ..Default::default() };
    let g = f.s.timeline_grid(&q, &week(today)).unwrap();
    assert_eq!(counts(&g, TimelineRow::All), [0, 0, 0, 0, 0, 0, 1]);
}

#[test]
fn future_articles_wait_for_their_period() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("tomorrow", Some(f.p.edges[7] + HOUR), &[])]).unwrap();
    assert_eq!(row(&f.all(), TimelineRow::All).unwrap().total, 6);
    let next = f.s.timeline_grid(&TimelineFilter::default(), &week(date(2026, 12, 28))).unwrap();
    assert_eq!(counts(&next, TimelineRow::All), [1, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn nothing_is_capped() {
    let mut f = fixture();
    let many: Vec<NewArticle> =
        (0..2_500).map(|i| entry(&format!("m{i}"), Some(f.p.edges[1] + i), &["Politics"])).collect();
    f.s.ingest(f.yle, &many).unwrap();
    let g = f.all();
    assert_eq!(counts(&g, TimelineRow::All)[1], 2_500);
    assert_eq!(counts(&g, TimelineRow::Category(f.politics))[1], 2_500);
}

#[test]
fn only_labels_with_news_are_listed() {
    let mut f = fixture();
    let ai = f.label("Suggested", &[0, 1], Origin::Ai);
    let own = f.label("Confirmed", &[2], Origin::User);
    let wrong = f.label("Wrong", &[3], Origin::Ai);
    f.s.decide_label(f.ids[3], wrong, Status::Rejected).unwrap();
    f.label("Unused", &[], Origin::User);
    f.s.ingest(f.yle, &[entry("old", Some(f.p.edges[0] - DAY), &[])]).unwrap();
    let old = f.s.create_label("Old").unwrap();
    f.s.tag_article(id_of(&f.s, "old"), old, Origin::User, None).unwrap();
    let g = f.all();
    assert_eq!(g.labels, [(own, "Confirmed".to_string(), 1), (ai, "Suggested".to_string(), 2)]);
    for (id, name, n) in &g.labels {
        let filtered = f.grid(&TimelineFilter { label: Some(*id), ..Default::default() });
        assert_eq!(row(&filtered, TimelineRow::All).unwrap().total, *n, "{name}");
    }
}

#[test]
fn choices_ignore_their_own_filter() {
    let f = fixture();
    let x = f.label("X", &[0, 3], Origin::Ai);
    let y = f.label("Y", &[1], Origin::Ai);
    let g = f.grid(&TimelineFilter { label: Some(x), ..Default::default() });
    assert_eq!(g.labels, [(x, "X".to_string(), 2), (y, "Y".to_string(), 1)]);
    assert_eq!(g.feeds, [(f.sport_feed, "Lehti".to_string(), 1), (f.yle, "Yle".to_string(), 1)]);
    let g = f.grid(&TimelineFilter { feed: Some(f.sport_feed), ..Default::default() });
    assert_eq!(g.labels, [(x, "X".to_string(), 1)]);
    assert_eq!(g.feeds, [(f.sport_feed, "Lehti".to_string(), 2), (f.yle, "Yle".to_string(), 4)]);
}

#[test]
fn a_picked_choice_stays_at_zero() {
    let f = fixture();
    let empty = f.label("Empty", &[], Origin::User);
    let quiet = feed(&f.s, "Quiet");
    let q = TimelineFilter { label: Some(empty), feed: Some(quiet), ..Default::default() };
    let g = f.grid(&q);
    assert!(g.rows.is_empty());
    assert_eq!(g.labels, [(empty, "Empty".to_string(), 0)]);
    assert_eq!(g.feeds, [(quiet, "Quiet".to_string(), 0)]);
    f.s.delete_label(empty).unwrap();
    assert!(f.grid(&q).labels.is_empty());
}

#[test]
fn linked_filter_follows_links_out_of_the_period() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("old", Some(f.p.edges[0] - 30 * DAY), &[])]).unwrap();
    let old = id_of(&f.s, "old");
    let relate = |a, b| f.s.relate(a, b, RelationshipKind::Related, Origin::Ai, None, None, None).unwrap();
    relate(old, f.ids[2]);
    let rejected = relate(f.ids[0], f.ids[1]);
    f.s.decide_review(juttusihti_core::review::ReviewTarget::Relationship(rejected), Status::Rejected).unwrap();
    let g = f.grid(&TimelineFilter { linked: true, ..Default::default() });
    assert_eq!(counts(&g, TimelineRow::All), [0, 0, 1, 0, 0, 0, 0]);
}

#[test]
fn text_and_filters_combine() {
    let f = fixture();
    f.s.relate(f.ids[0], f.ids[1], RelationshipKind::Related, Origin::Ai, None, None, None).unwrap();
    let label = f.label("X", &[0, 1, 2], Origin::Ai);
    let q = TimelineFilter { text: "title:b".into(), label: Some(label), feed: Some(f.yle), linked: true };
    let g = f.grid(&q);
    assert_eq!(counts(&g, TimelineRow::All), [1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(row(&g, TimelineRow::Category(f.crime)), None, "only b matches");
}

#[test]
fn a_bad_query_is_an_error() {
    let f = fixture();
    let q = TimelineFilter { text: "\"abc".into(), ..Default::default() };
    assert!(matches!(f.s.timeline_grid(&q, &f.p), Err(Error::Query(_))));
}

#[test]
fn events_fill_the_squares_they_cover() {
    let f = fixture();
    let (start, article) = (f.p.edges[0], f.ids[0]);
    let event = |title: &str, from: Option<i64>, to: Option<i64>| {
        let e = f.s.create_event(title, None, from, to, Origin::User).unwrap();
        f.s.link_event(article, e, Origin::User, None).unwrap();
        e
    };
    event("One day", Some(start + 3 * DAY + HOUR), None);
    event("Spans", Some(start - 5 * DAY), Some(start + DAY + HOUR));
    // Refused when created, but nothing stops an older or edited row.
    let backwards = event("Backwards", Some(start + 2 * DAY), None);
    f.s.conn().execute("UPDATE events SET ends_at = ?1 WHERE id = ?2", [start, backwards]).unwrap();
    event("Undated", None, None);
    event("Outside", Some(start - 90 * DAY), None);
    let gone = event("Rejected event", Some(start), None);
    f.s.conn().execute("UPDATE events SET status = 'rejected' WHERE id = ?1", [gone]).unwrap();
    let unlinked = event("Rejected link", Some(start), None);
    f.s.conn().execute("UPDATE article_events SET status = 'rejected' WHERE event_id = ?1", [unlinked]).unwrap();
    let g = f.all();
    let mut slots: Vec<(&str, &[usize])> = g.events.iter().map(|e| (e.title.as_str(), e.slots.as_slice())).collect();
    slots.sort();
    let none: &[usize] = &[];
    assert_eq!(
        slots,
        [("Backwards", &[2][..]), ("One day", &[3]), ("Outside", none), ("Spans", &[0, 1]), ("Undated", none)]
    );
    assert!(g.events.iter().all(|e| e.articles == [(article, "Story a".to_string())]));
    assert!(f.grid(&TimelineFilter { feed: Some(f.sport_feed), ..Default::default() }).events.is_empty());
}

#[test]
fn lists_match_the_grid() {
    let f = fixture();
    f.s.relate(f.ids[0], f.ids[4], RelationshipKind::Related, Origin::Ai, None, None, None).unwrap();
    let label = f.label("X", &[0, 3, 4], Origin::Ai);
    let filters = [
        TimelineFilter::default(),
        TimelineFilter { label: Some(label), ..Default::default() },
        TimelineFilter { feed: Some(f.sport_feed), ..Default::default() },
        TimelineFilter { linked: true, ..Default::default() },
        TimelineFilter { text: "title:a OR title:e".into(), label: Some(label), ..Default::default() },
    ];
    for q in &filters {
        let g = f.grid(q);
        assert!(!g.rows.is_empty(), "{q:?}");
        for r in flat(&g.rows) {
            for (slot, n) in r.counts.iter().enumerate() {
                let list = f.s.timeline_square(q, &f.p, r.row, slot).unwrap();
                assert_eq!((list.total, list.items.len() as u64), (*n, *n), "{} {slot} {q:?}", r.name);
                let ids = f.s.timeline_square_ids(q, &f.p, r.row, slot).unwrap();
                assert_eq!(ids, list.items.iter().map(|a| a.id).collect::<Vec<_>>());
            }
        }
    }
}

/// The grid works out categories its own way, for speed; it must agree with the reading list's rule.
#[test]
fn every_way_into_a_category_counts_as_it_lists() {
    let mut f = fixture();
    let quiet = feed(&f.s, "Quiet");
    f.s.set_feed_default_category(quiet, Some(f.misc)).unwrap();
    let at = Some(f.p.edges[5] + HOUR);
    f.s.ingest(quiet, &[entry("default", at, &[])]).unwrap();
    f.s.ingest(f.yle, &[entry("term", at, &["Hockey"])]).unwrap();
    f.s.ingest(f.yle, &[entry("manual", at, &["Politics"]), entry("ai", at, &[]), entry("manual-and-ai", at, &[])])
        .unwrap();
    let id = |g: &str| id_of(&f.s, g);
    f.s.set_article_category(id("manual"), Some(f.crime)).unwrap();
    for g in ["term", "default", "ai", "manual-and-ai"] {
        // An AI category that counts only where nothing else decides.
        f.s.conn()
            .execute(
                "INSERT INTO article_categories(article_id, ai_category_id, updated_at) VALUES (?1, ?2, 0)",
                [id(g), f.politics],
            )
            .unwrap();
    }
    f.s.set_article_category(id("manual-and-ai"), Some(f.hockey)).unwrap();
    let expected = |g: &TimelineGrid| {
        [f.crime, f.hockey, f.misc, f.politics].map(|c| counts(g, TimelineRow::Category(c)).get(5).copied())
    };
    let q = TimelineFilter::default();
    assert_eq!(expected(&f.all()), [Some(1), Some(2), Some(1), Some(1)]);
    for hidden in [None, Some(f.misc), Some(f.politics)] {
        if let Some(c) = hidden {
            f.s.set_category_hidden(c, true).unwrap();
        }
        let g = f.all();
        for r in flat(&g.rows) {
            for (slot, n) in r.counts.iter().enumerate() {
                assert_eq!(f.s.timeline_square(&q, &f.p, r.row, slot).unwrap().total, *n, "{} {slot}", r.name);
            }
        }
        let feeds: u64 = g.feeds.iter().map(|f| f.2).sum();
        assert_eq!(feeds, g.rows[0].total, "hidden news is not in the choices either");
    }
}

#[test]
fn a_hidden_categorys_articles_are_not_listed() {
    let f = fixture();
    f.s.set_category_hidden(f.crime, true).unwrap();
    let ids = f.s.timeline_square_ids(&TimelineFilter::default(), &f.p, TimelineRow::Category(f.politics), 0).unwrap();
    assert_eq!(ids, [f.ids[1]]);
}

#[test]
fn a_square_lists_its_newest_articles() {
    let mut f = fixture();
    let many: Vec<NewArticle> =
        (0..250).map(|i| entry(&format!("m{i}"), Some(f.p.edges[1] + i), &["Politics"])).collect();
    f.s.ingest(f.yle, &many).unwrap();
    let (q, politics) = (TimelineFilter::default(), TimelineRow::Category(f.politics));
    let list = f.s.timeline_square(&q, &f.p, politics, 1).unwrap();
    assert_eq!((list.items.len(), list.total), (SQUARE_LIMIT as usize, 250));
    assert_eq!(list.items[0].at, f.p.edges[1] + 249);
    assert!(list.items.windows(2).all(|w| w[0].at > w[1].at), "newest first");
    assert_eq!(f.s.timeline_square_ids(&q, &f.p, politics, 1).unwrap().len(), 250);
}

#[test]
fn a_story_reaches_outside_the_period() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("old", Some(f.p.edges[0] - 30 * DAY), &[])]).unwrap();
    let old = id_of(&f.s, "old");
    let (a, b, d) = (f.ids[0], f.ids[2], f.ids[3]);
    let relate = |x, y| f.s.relate(x, y, RelationshipKind::SameEvent, Origin::Ai, None, None, None).unwrap();
    relate(a, b);
    relate(b, old);
    let rejected = relate(b, d);
    f.s.decide_review(juttusihti_core::review::ReviewTarget::Relationship(rejected), Status::Rejected).unwrap();
    let list = f.s.timeline_square(&TimelineFilter::default(), &f.p, TimelineRow::All, 0).unwrap();
    let story = |id| list.items.iter().find(|x| x.id == id).unwrap().story;
    assert_eq!((story(a), story(f.ids[1])), (Some(3), None));
    let ids: Vec<ArticleId> = f.s.timeline_story(a).unwrap().iter().map(|x| x.id).collect();
    assert_eq!(ids, [old, a, b], "oldest first");
    assert!(f.s.timeline_story(a).unwrap().iter().all(|x| x.story == Some(3)));
}

#[test]
fn undated_articles_are_flagged() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("undated", None, &[])]).unwrap();
    let today = jiff::Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
    let q = TimelineFilter { text: "undated".into(), ..Default::default() };
    let list = f.s.timeline_square(&q, &week(today), TimelineRow::All, 6).unwrap();
    assert_eq!(list.items.iter().map(|a| a.dated).collect::<Vec<_>>(), [false]);
    let dated = f.s.timeline_square(&TimelineFilter::default(), &f.p, TimelineRow::All, 0).unwrap();
    assert!(dated.items.iter().all(|a| a.dated && a.feed_title == "Yle"));
}

/// A loose link does not grow a story, here as on the relationship map.
#[test]
fn the_timeline_follows_the_story_rules() {
    let mut f = fixture();
    f.s.ingest(f.yle, &[entry("old", Some(f.p.edges[0] - 30 * DAY), &[])]).unwrap();
    let old = id_of(&f.s, "old");
    let (a, b) = (f.ids[0], f.ids[2]);
    f.s.relate(a, b, RelationshipKind::SameEvent, Origin::Ai, None, None, None).unwrap();
    f.s.relate(b, old, RelationshipKind::Related, Origin::Ai, None, None, None).unwrap();
    let ids = |id| f.s.timeline_story(id).unwrap().iter().map(|x| x.id).collect::<Vec<ArticleId>>();
    assert_eq!((ids(a), ids(old)), (vec![a, b], vec![old]));
    let list = f.s.timeline_square(&TimelineFilter::default(), &f.p, TimelineRow::All, 0).unwrap();
    assert_eq!(list.items.iter().find(|x| x.id == a).unwrap().story, Some(2));
    // Every linked article counts as linked, also one that only a loose link joins.
    let linked = TimelineFilter { linked: true, ..Default::default() };
    let wide = Period { edges: vec![f.p.edges[0] - 60 * DAY, *f.p.edges.last().unwrap()], ..f.p.clone() };
    assert_eq!(f.s.timeline_square(&linked, &wide, TimelineRow::All, 0).unwrap().total, 3);
}
