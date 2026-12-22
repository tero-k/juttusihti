use juttusihti_core::review::ReviewTarget;
use juttusihti_core::store::Store;
use juttusihti_core::stories::{Story, StoryFilter};
use juttusihti_core::*;

const DAY: i64 = 86_400;
/// "Now" in these tests.
const NOW: i64 = 1_797_900_000;

struct Test {
    s: Store,
    feeds: Vec<FeedId>,
}

impl Test {
    fn new() -> Self {
        let s = Store::open_in_memory().unwrap();
        let feed = |title: &str| {
            let url = format!("https://{title}.example/rss");
            s.add_feed(&NewFeed { url, title: title.into(), ..Default::default() }).unwrap()
        };
        let feeds = ["Yle", "Sanomat", "Lehti"].map(feed).to_vec();
        Self { s, feeds }
    }

    fn add_in(&mut self, feed: usize, title: &str, at: i64, terms: &[&str]) -> ArticleId {
        let n: i64 = self.s.conn().query_row("SELECT COUNT(*) FROM articles", [], |r| r.get(0)).unwrap();
        let article = NewArticle {
            guid: format!("g{n}"),
            url: Some(format!("https://news.example/{n}")),
            title: title.into(),
            summary: None,
            content: None,
            author: None,
            published_at: Some(at),
            terms: terms.iter().map(|t| NewTerm { name: t.to_string(), scheme: String::new() }).collect(),
        };
        self.s.ingest(self.feeds[feed], &[article]).unwrap();
        self.s.conn().query_row("SELECT MAX(id) FROM articles", [], |r| r.get(0)).unwrap()
    }

    fn add(&mut self, title: &str, at: i64) -> ArticleId {
        self.add_in(0, title, at, &[])
    }

    fn link(&self, a: ArticleId, b: ArticleId, kind: RelationshipKind, confidence: f64) -> i64 {
        self.s.relate(a, b, kind, Origin::Ai, Some("quote"), Some(confidence), None).unwrap()
    }

    fn same(&self, a: ArticleId, b: ArticleId) -> i64 {
        self.link(a, b, RelationshipKind::SameEvent, 0.9)
    }

    fn stories(&self, f: StoryFilter) -> Vec<Story> {
        self.s.story_map(&f).unwrap().stories
    }

    /// The articles of each story shown.
    fn shown(&self, f: StoryFilter) -> Vec<Vec<ArticleId>> {
        self.stories(f).iter().map(ids).collect()
    }

    fn all(&self) -> Vec<Story> {
        self.stories(StoryFilter::default())
    }
}

fn ids(s: &Story) -> Vec<ArticleId> {
    s.articles.iter().map(|a| a.id).collect()
}

fn month() -> StoryFilter {
    StoryFilter { from: Some(NOW - 30 * DAY), ..Default::default() }
}

fn text(t: &str) -> StoryFilter {
    StoryFilter { text: t.into(), ..Default::default() }
}

#[test]
fn stories_are_newest_first_and_whole() {
    let mut t = Test::new();
    assert!(!t.s.story_map(&month()).unwrap().any_links);
    let (new, old) = (t.add("new", NOW - 2 * DAY), t.add("old", NOW - 40 * DAY));
    let (c, d) = (t.add("c", NOW - 50 * DAY), t.add("d", NOW - 31 * DAY));
    t.add("not linked", NOW);
    t.same(new, old);
    t.same(c, d);
    assert_eq!(t.shown(month()), [[old, new]]);
    assert_eq!(t.shown(StoryFilter::default()), [[old, new], [c, d]]);
    let late = StoryFilter { from: Some(NOW), ..Default::default() };
    let map = t.s.story_map(&late).unwrap();
    assert!(map.stories.is_empty() && map.any_links);
    let story = &t.all()[0];
    assert_eq!((story.name.as_str(), story.updated), ("old", NOW - 2 * DAY));
    assert_eq!((story.articles[0].feed_title.as_str(), story.articles[0].dated), ("Yle", true));
    assert_eq!(story.links[0].evidence.as_deref(), Some("quote"));
}

#[test]
fn every_linked_article_is_on_the_page() {
    let mut t = Test::new();
    let a: Vec<ArticleId> = (0..5).map(|i| t.add(&format!("n{i}"), NOW + i)).collect();
    for (i, confidence) in [0.9, 0.8, 0.7, 0.6].into_iter().enumerate() {
        t.link(a[i], a[i + 1], RelationshipKind::Related, confidence);
    }
    let stories = t.all();
    // The second is newer: the last article, which has no story, counts as its news.
    assert_eq!(stories.iter().map(ids).collect::<Vec<_>>(), [vec![a[2], a[3]], vec![a[0], a[1]]]);
    let lines = |s: &Story| s.related.iter().map(|r| (r.other.id, r.story.clone())).collect::<Vec<_>>();
    assert_eq!(lines(&stories[0]), [(a[1], Some(("n0".into(), 2))), (a[4], None)]);
    assert_eq!(lines(&stories[1]), [(a[2], Some(("n2".into(), 2)))]);
}

#[test]
fn links_to_the_same_story_share_a_line() {
    let mut t = Test::new();
    let a: Vec<ArticleId> = (0..4).map(|i| t.add(&format!("n{i}"), NOW + i)).collect();
    t.same(a[0], a[1]);
    t.same(a[2], a[3]);
    let weak = t.link(a[0], a[2], RelationshipKind::Related, 0.5);
    let sure = t.link(a[1], a[3], RelationshipKind::Citation, 0.8);
    let stories = t.all();
    assert_eq!(stories[1].related.len(), 1);
    let line = &stories[1].related[0];
    assert_eq!(line.links.iter().map(|l| l.id).collect::<Vec<_>>(), [sure, weak], "the most trusted first");
    assert_eq!(line.other.id, a[3]);
}

#[test]
fn a_related_article_counts_as_news() {
    let mut t = Test::new();
    let (a, b, c) = (t.add("a", NOW - 41 * DAY), t.add("b", NOW - 40 * DAY), t.add("c", NOW - DAY));
    t.same(a, b);
    t.link(b, c, RelationshipKind::Related, 0.9);
    let stories = t.stories(month());
    assert_eq!((ids(&stories[0]), stories[0].updated), (vec![a, b], NOW - DAY));
    assert_eq!(t.shown(text("c")), [[a, b]]);
}

#[test]
fn a_follow_up_is_in_time_order() {
    let mut t = Test::new();
    let (new, old) = (t.add("new", NOW), t.add("old", NOW - DAY));
    t.link(new, old, RelationshipKind::FollowUp, 0.9);
    assert_eq!(t.shown(StoryFilter::default()), [[old, new]]);
}

#[test]
fn rejecting_a_link_splits_the_story() {
    let mut t = Test::new();
    let (a, b, c) = (t.add("a", NOW), t.add("b", NOW + 1), t.add("c", NOW + 2));
    t.same(a, b);
    let wrong = t.same(b, c);
    assert_eq!(t.shown(StoryFilter::default()), [[a, b, c]]);
    t.s.decide_review(ReviewTarget::Relationship(wrong), Status::Rejected).unwrap();
    assert_eq!(t.shown(StoryFilter::default()), [[a, b]]);
}

#[test]
fn search_finds_headlines_sources_and_names() {
    let mut t = Test::new();
    let a = t.add_in(1, "Lapin keskus\u{ad}sairaalan ovista", NOW, &[]);
    let b = t.add("Mies ajoi", NOW + 1);
    let (c, d) = (t.add("Jotain muuta", NOW + 2), t.add("Viela muuta", NOW + 3));
    t.same(a, b);
    t.same(c, d);
    let ford = t.s.resolve_entity(EntityKind::Organization, "Ford").unwrap();
    t.s.link_entity(b, ford, "mentioned", None, Origin::Ai, None).unwrap();
    for found in ["keskussairaalan", "KESKUS\u{ad}SAIRAALAN ovista", "mies", "sanomat", "ford"] {
        assert_eq!(t.shown(text(found)), [[a, b]], "{found}");
    }
    for none in ["%", "  ", ""] {
        assert_eq!(t.shown(text(none)).len(), 2, "{none:?} is no text");
    }
    assert!(t.shown(text("bmw")).is_empty());
    let mention = t.s.conn().query_row("SELECT id FROM article_entities", [], |r| r.get(0)).unwrap();
    t.s.decide_review(ReviewTarget::Mention(mention), Status::Rejected).unwrap();
    assert!(t.shown(text("ford")).is_empty(), "the name was marked wrong");
}

#[test]
fn filters_match_any_article_or_link() {
    let mut t = Test::new();
    let politics = t.s.create_category("Politics").unwrap();
    let crime = t.s.create_category("Crime").unwrap();
    let a = t.add_in(0, "a", NOW, &["Politics"]);
    let (b, c) = (t.add("b", NOW + 1), t.add_in(0, "c", NOW + 2, &["Crime"]));
    t.same(a, b);
    t.link(b, c, RelationshipKind::Citation, 0.9);
    let category = |c| StoryFilter { category: Some(c), ..Default::default() };
    let kind = |k| StoryFilter { kind: Some(k), ..Default::default() };
    assert_eq!(t.shown(category(politics)), [[a, b]]);
    assert_eq!(t.shown(category(crime)), [[a, b]], "the related article is in it");
    assert_eq!(t.shown(kind(RelationshipKind::SameEvent)), [[a, b]]);
    assert_eq!(t.shown(kind(RelationshipKind::Citation)), [[a, b]]);
    assert!(t.shown(kind(RelationshipKind::Duplicate)).is_empty());
    let empty = t.s.create_category("Empty").unwrap();
    assert!(t.shown(category(empty)).is_empty());
}

#[test]
fn hidden_categories_hold_the_story_together() {
    let mut t = Test::new();
    let secret = t.s.create_category("Secret").unwrap();
    let (a, b) = (t.add("a", NOW), t.add_in(0, "b", NOW + 1, &["Secret"]));
    let c = t.add("c", NOW + 2);
    let other = t.add_in(0, "other", NOW + 3, &["Secret"]);
    t.same(a, b);
    t.same(b, c);
    t.link(a, other, RelationshipKind::Related, 0.9);
    t.s.set_category_hidden(secret, true).unwrap();
    let story = &t.all()[0];
    assert_eq!(ids(story), [a, c]);
    assert!(story.links.is_empty() && story.related.is_empty());
    assert!(story.links_between(&vec![0], &vec![1]).is_empty());
    t.s.conn().execute("DELETE FROM article_relationships WHERE source_id = ?1 AND target_id = ?2", [b, c]).unwrap();
    assert!(t.all().is_empty(), "one article is no story");
}

/// The strong link leads to a hidden article, so the loose one is what is left to show.
#[test]
fn a_loose_link_shows_when_the_strong_one_is_hidden() {
    let mut t = Test::new();
    let secret = t.s.create_category("Secret").unwrap();
    let (a, b) = (t.add("a", NOW), t.add_in(0, "b", NOW + 1, &["Secret"]));
    let c = t.add("c", NOW + 2);
    t.same(a, b);
    let loose = t.link(a, c, RelationshipKind::Related, 0.9);
    t.s.set_category_hidden(secret, true).unwrap();
    let stories = t.all();
    assert_eq!(stories.iter().map(ids).collect::<Vec<_>>(), [[a, c]]);
    assert_eq!(stories[0].links.iter().map(|l| l.id).collect::<Vec<_>>(), [loose]);
}

#[test]
fn three_sources_become_one_card() {
    let cards = |at: [i64; 3], feeds: [usize; 3], kind: RelationshipKind| {
        let mut t = Test::new();
        let a: Vec<ArticleId> = (0..3).map(|i| t.add_in(feeds[i], &format!("n{i}"), NOW + at[i], &[])).collect();
        t.link(a[0], a[1], kind, 0.9);
        t.link(a[1], a[2], kind, 0.9);
        t.all()[0].cards()
    };
    use RelationshipKind::{Duplicate, FollowUp, SameEvent};
    let apart = vec![vec![0], vec![1], vec![2]];
    assert_eq!(cards([0, 60, DAY], [0, 1, 2], SameEvent), [vec![0, 1, 2]]);
    assert_eq!(cards([0, 60, DAY], [0, 1, 2], Duplicate), [vec![0, 1, 2]]);
    assert_eq!(cards([0, 60, DAY + 1], [0, 1, 2], SameEvent), apart, "too late");
    assert_eq!(cards([0, 60, 120], [0, 1, 1], SameEvent), apart, "two sources");
    assert_eq!(cards([0, 60, 120], [0, 1, 2], FollowUp), apart, "not the same news");
}

#[test]
fn an_article_between_the_sources_keeps_its_own_card() {
    let mut t = Test::new();
    let a: Vec<ArticleId> = (0..4).map(|i| t.add_in(i % 3, &format!("n{i}"), NOW + i as i64, &[])).collect();
    // The second one follows up on the first; the others report the same event.
    let follow = t.link(a[0], a[1], RelationshipKind::FollowUp, 0.9);
    t.s.conn().execute("UPDATE articles SET feed_id = ?1 WHERE id = ?2", [t.feeds[1], a[3]]).unwrap();
    t.same(a[0], a[2]);
    t.same(a[2], a[3]);
    let extra = t.link(a[1], a[3], RelationshipKind::Related, 0.4);
    let story = &t.all()[0];
    assert_eq!(story.cards(), [vec![0, 2, 3], vec![1]]);
    let between: Vec<i64> = story.links_between(&vec![0, 2, 3], &vec![1]).iter().map(|l| l.id).collect();
    assert_eq!(between, [follow, extra]);
}
