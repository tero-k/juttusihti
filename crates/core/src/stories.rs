//! Stories: articles joined by links, for the relationship map and the timeline.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::categories::CategoryId;
use crate::normalize::normalize_text;
use crate::search::category_membership;
use crate::store::Store;
use crate::{ArticleId, FeedId, RelationshipKind, Result, Status};

/// A link between two articles that nobody has marked wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryLink {
    pub id: i64,
    pub a: ArticleId,
    pub b: ArticleId,
    pub kind: RelationshipKind,
    pub status: Status,
    /// Why the AI linked them, quoted from the articles.
    pub evidence: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoryFilter {
    /// Part of a headline, a source or a name the AI found.
    pub text: String,
    /// The story's newest article is at or after this time.
    pub from: Option<i64>,
    pub category: Option<CategoryId>,
    pub kind: Option<RelationshipKind>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryArticle {
    pub id: ArticleId,
    pub feed: FeedId,
    pub feed_title: String,
    pub title: String,
    pub at: i64,
    /// False when the feed gave no date and `at` is the fetch time.
    pub dated: bool,
}

/// Where the loose links of a story lead: another story, or an article without one.
#[derive(Debug, Clone, PartialEq)]
pub struct RelatedLine {
    /// By trust; never empty.
    pub links: Vec<StoryLink>,
    /// The article at the other end of the first link.
    pub other: StoryArticle,
    /// The other article's story, by name and number of articles.
    pub story: Option<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    pub name: String,
    /// Two or more, oldest first.
    pub articles: Vec<StoryArticle>,
    /// Links between these articles, by trust.
    pub links: Vec<StoryLink>,
    pub related: Vec<RelatedLine>,
    /// Newest time of its articles and of the related articles that have no story.
    pub updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoryMap {
    /// The last updated first.
    pub stories: Vec<Story>,
    /// Some link exists, whatever the filter.
    pub any_links: bool,
}

/// One card: indexes into [`Story::articles`], more than one when several sources share it.
pub type Card = Vec<usize>;

/// This many sources with the same news share a card.
pub const SOURCES_MIN: usize = 3;
/// How long after the first one the others may come, in seconds.
pub const SOURCES_WINDOW: i64 = 86_400;

/// Whether links of this kind build a story. The others only point from one to another.
pub fn is_strong(kind: RelationshipKind) -> bool {
    matches!(kind, RelationshipKind::Duplicate | RelationshipKind::SameEvent | RelationshipKind::FollowUp)
}

/// Order of trust: strong, then confirmed, then higher confidence (none is last), then lower id.
pub fn by_trust(x: &StoryLink, y: &StoryLink) -> Ordering {
    let rank = |l: &StoryLink| (!is_strong(l.kind), l.status != Status::Confirmed);
    let confidence = |l: &StoryLink| l.confidence.unwrap_or(-1.0);
    rank(x).cmp(&rank(y)).then(confidence(y).total_cmp(&confidence(x))).then(x.id.cmp(&y.id))
}

/// The article that stands for the group `id` is in.
fn root(parent: &mut HashMap<ArticleId, ArticleId>, mut id: ArticleId) -> ArticleId {
    loop {
        let up = *parent.entry(id).or_insert(id);
        if up == id {
            return id;
        }
        // Halve the path, so that long chains stay quick.
        let next = parent[&up];
        parent.insert(id, next);
        id = next;
    }
}

/// Stories of two or more articles. Strong links join articles directly or through others. A loose
/// link pairs two articles that would otherwise have no story, the most trusted first, so that a
/// chain of loose links cannot grow. Ids inside a story ascend; stories are ordered by first id.
pub fn group(links: &[StoryLink]) -> Vec<Vec<ArticleId>> {
    let mut parent: HashMap<ArticleId, ArticleId> = HashMap::new();
    let (strong, mut loose): (Vec<&StoryLink>, Vec<&StoryLink>) = links.iter().partition(|l| is_strong(l.kind));
    for l in strong {
        let (a, b) = (root(&mut parent, l.a), root(&mut parent, l.b));
        parent.insert(a.max(b), a.min(b));
    }
    loose.sort_by(|x, y| by_trust(x, y));
    for l in loose {
        if !parent.contains_key(&l.a) && !parent.contains_key(&l.b) {
            parent.insert(l.a, l.a.min(l.b));
            parent.insert(l.b, l.a.min(l.b));
        }
    }
    let mut stories: BTreeMap<ArticleId, Vec<ArticleId>> = BTreeMap::new();
    for id in parent.keys().copied().collect::<Vec<_>>() {
        stories.entry(root(&mut parent, id)).or_default().push(id);
    }
    let mut stories: Vec<Vec<ArticleId>> = stories.into_values().collect();
    stories.iter_mut().for_each(|s| s.sort_unstable());
    stories
}

/// Text without the invisible hyphens some sites put in long words.
fn without_soft_hyphens(s: &str) -> String {
    s.replace('\u{ad}', "")
}

/// A story's name: the text before " | " that most of its articles share, otherwise the first
/// headline. `titles` come oldest first.
pub fn story_name(titles: &[&str]) -> String {
    // Each prefix as first written, its comparable form and how many have it.
    let mut prefixes: Vec<(String, String, usize)> = Vec::new();
    for title in titles {
        let title = without_soft_hyphens(title);
        let Some((prefix, _)) = title.split_once(" | ") else { continue };
        let key = normalize_text(prefix);
        match prefixes.iter_mut().find(|p| p.1 == key) {
            Some(p) => p.2 += 1,
            None if key.is_empty() => {}
            None => prefixes.push((prefix.trim().to_string(), key, 1)),
        }
    }
    let most = prefixes.iter().map(|p| p.2).max().unwrap_or(0);
    match prefixes.into_iter().find(|p| most > 1 && p.2 == most) {
        Some(p) => p.0,
        None => without_soft_hyphens(titles.first().unwrap_or(&"")).trim().to_string(),
    }
}

impl Store {
    /// Every link that is not marked wrong, by id.
    pub(crate) fn story_links(&self) -> Result<Vec<StoryLink>> {
        let mut stmt = self.conn().prepare_cached(
            "SELECT id, source_id, target_id, kind, status, evidence, confidence FROM article_relationships
             WHERE status <> 'rejected' ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoryLink {
                id: r.get(0)?,
                a: r.get(1)?,
                b: r.get(2)?,
                kind: r.get(3)?,
                status: r.get(4)?,
                evidence: r.get(5)?,
                confidence: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The stories that match, each of them whole. Articles in a hidden category are left out, but
    /// still hold their story together.
    pub fn story_map(&self, f: &StoryFilter) -> Result<StoryMap> {
        let links = self.story_links()?;
        let any_links = !links.is_empty();
        let (articles, in_category) = self.linked_articles(f.category)?;
        let mut groups = group(&links);
        groups.iter_mut().for_each(|g| g.retain(|id| articles.contains_key(id)));
        groups.retain(|g| g.len() > 1);
        // An article whose story is hidden may still have a loose link to show.
        let shown: HashSet<ArticleId> = groups.iter().flatten().copied().collect();
        let free = |id: &ArticleId| articles.contains_key(id) && !shown.contains(id);
        let loose: Vec<StoryLink> =
            links.iter().filter(|l| !is_strong(l.kind) && free(&l.a) && free(&l.b)).cloned().collect();
        groups.extend(group(&loose));

        let mut story_of: HashMap<ArticleId, usize> = HashMap::new();
        let mut stories: Vec<Story> = Vec::with_capacity(groups.len());
        for (i, ids) in groups.iter().enumerate() {
            story_of.extend(ids.iter().map(|id| (*id, i)));
            let mut own: Vec<StoryArticle> = ids.iter().map(|id| articles[id].clone()).collect();
            own.sort_by_key(|a| (a.at, a.id));
            let titles: Vec<&str> = own.iter().map(|a| a.title.as_str()).collect();
            let updated = own.last().map_or(0, |a| a.at);
            stories.push(Story { name: story_name(&titles), articles: own, links: vec![], related: vec![], updated });
        }

        let mut by_trust_links: Vec<&StoryLink> = links.iter().collect();
        by_trust_links.sort_by(|x, y| by_trust(x, y));
        // The line of each story that leads to another story (by its index) or a lone article.
        let mut lines: HashMap<(usize, std::result::Result<usize, ArticleId>), usize> = HashMap::new();
        for l in by_trust_links {
            if !articles.contains_key(&l.a) || !articles.contains_key(&l.b) {
                continue;
            }
            let ends = (story_of.get(&l.a).copied(), story_of.get(&l.b).copied());
            if let (Some(a), Some(b)) = ends
                && a == b
            {
                stories[a].links.push(l.clone());
                continue;
            }
            for (own, other, target) in [(ends.0, l.b, ends.1), (ends.1, l.a, ends.0)] {
                let Some(own) = own else { continue };
                let key = (own, target.ok_or(other));
                if let Some(line) = lines.get(&key) {
                    stories[own].related[*line].links.push(l.clone());
                    continue;
                }
                lines.insert(key, stories[own].related.len());
                let other = articles[&other].clone();
                let story = target.map(|t| (stories[t].name.clone(), stories[t].articles.len()));
                if story.is_none() {
                    stories[own].updated = stories[own].updated.max(other.at);
                }
                stories[own].related.push(RelatedLine { links: vec![l.clone()], other, story });
            }
        }

        let needle = normalize_text(&without_soft_hyphens(&f.text));
        let named = if needle.is_empty() { HashSet::new() } else { self.articles_naming(&needle)? };
        let has_text = |a: &StoryArticle| {
            let holds = |t: &str| normalize_text(&without_soft_hyphens(t)).contains(&needle);
            named.contains(&a.id) || holds(&a.title) || holds(&a.feed_title)
        };
        stories.retain(|s| {
            let lone = || s.related.iter().filter(|r| r.story.is_none()).map(|r| &r.other);
            let any = |test: &dyn Fn(&StoryArticle) -> bool| s.articles.iter().chain(lone()).any(test);
            let mut links = s.links.iter().chain(s.related.iter().flat_map(|r| &r.links));
            f.from.is_none_or(|from| s.updated >= from)
                && f.kind.is_none_or(|k| links.any(|l| l.kind == k))
                && (f.category.is_none() || any(&|a| in_category.contains(&a.id)))
                && (needle.is_empty() || any(&has_text))
        });
        stories.sort_by_key(|s| std::cmp::Reverse((s.updated, s.articles[0].id)));
        Ok(StoryMap { stories, any_links })
    }

    /// The linked articles outside hidden categories, and those of them in `category`.
    fn linked_articles(
        &self,
        category: Option<CategoryId>,
    ) -> Result<(HashMap<ArticleId, StoryArticle>, HashSet<ArticleId>)> {
        let hidden = category_membership("IN (SELECT id FROM categories WHERE hidden = 1)");
        let picked = category.map_or("0".into(), |c| category_membership(&format!("= {c}")));
        let mut stmt = self.conn().prepare(&format!(
            "SELECT a.id, a.feed_id, f.title, a.title, a.effective_at, a.published_at IS NOT NULL, ({picked})
             FROM articles a JOIN feeds f ON f.id = a.feed_id
             WHERE a.id IN (SELECT source_id FROM article_relationships WHERE status <> 'rejected'
                            UNION SELECT target_id FROM article_relationships WHERE status <> 'rejected')
               AND NOT ({hidden})"
        ))?;
        let mut rows = stmt.query([])?;
        let (mut articles, mut in_category) = (HashMap::new(), HashSet::new());
        while let Some(r) = rows.next()? {
            let a = StoryArticle {
                id: r.get(0)?,
                feed: r.get(1)?,
                feed_title: r.get(2)?,
                title: r.get(3)?,
                at: r.get(4)?,
                dated: r.get(5)?,
            };
            if r.get(6)? {
                in_category.insert(a.id);
            }
            articles.insert(a.id, a);
        }
        Ok((articles, in_category))
    }

    /// Articles with a name that contains `needle`, unless the name was marked wrong there.
    fn articles_naming(&self, needle: &str) -> Result<HashSet<ArticleId>> {
        // The names are few; the text goes in as a value, so "%" has no special meaning.
        let mut stmt = self.conn().prepare(
            "SELECT DISTINCT ae.article_id FROM entities e JOIN article_entities ae ON ae.entity_id = e.id
             WHERE instr(e.normalized, ?1) > 0 AND ae.status <> 'rejected'",
        )?;
        Ok(stmt.query_map([needle], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }
}

impl Story {
    /// The story as cards, by the time of their first article. Articles from at least
    /// [`SOURCES_MIN`] sources that the same event or duplicate links join, within
    /// [`SOURCES_WINDOW`] of the first, share one.
    pub fn cards(&self) -> Vec<Card> {
        let index: HashMap<ArticleId, usize> = self.articles.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
        let mut same: Vec<Vec<usize>> = vec![Vec::new(); self.articles.len()];
        for l in &self.links {
            if matches!(l.kind, RelationshipKind::Duplicate | RelationshipKind::SameEvent) {
                let (a, b) = (index[&l.a], index[&l.b]);
                same[a].push(b);
                same[b].push(a);
            }
        }
        let mut used = vec![false; self.articles.len()];
        let mut cards = Vec::new();
        for first in 0..self.articles.len() {
            if used[first] {
                continue;
            }
            let end = self.articles[first].at + SOURCES_WINDOW;
            let mut card = vec![first];
            let mut next = 0;
            while let Some(i) = card.get(next).copied() {
                next += 1;
                for &j in &same[i] {
                    if j > first && !used[j] && self.articles[j].at <= end && !card.contains(&j) {
                        card.push(j);
                    }
                }
            }
            let sources: HashSet<FeedId> = card.iter().map(|i| self.articles[*i].feed).collect();
            if sources.len() < SOURCES_MIN {
                card.truncate(1);
            }
            card.sort_unstable();
            card.iter().for_each(|i| used[*i] = true);
            cards.push(card);
        }
        cards
    }

    /// Links between any article of one card and any of the other, by trust.
    pub fn links_between(&self, left: &Card, right: &Card) -> Vec<&StoryLink> {
        let on = |card: &Card, id: ArticleId| card.iter().any(|i| self.articles[*i].id == id);
        let joins = |l: &&StoryLink| (on(left, l.a) && on(right, l.b)) || (on(left, l.b) && on(right, l.a));
        self.links.iter().filter(joins).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RelationshipKind::*;

    fn link(id: i64, a: ArticleId, b: ArticleId, kind: RelationshipKind, confidence: Option<f64>) -> StoryLink {
        StoryLink { id, a, b, kind, status: Status::Suggested, evidence: None, confidence }
    }

    /// Groups the links, and checks that their order does not matter.
    fn grouped(mut links: Vec<StoryLink>) -> Vec<Vec<ArticleId>> {
        let stories = group(&links);
        links.reverse();
        assert_eq!(group(&links), stories, "the order of the links does not matter");
        stories
    }

    #[test]
    fn strong_links_chain_into_one_story() {
        let links = vec![link(1, 1, 2, SameEvent, None), link(2, 3, 2, FollowUp, None), link(3, 3, 4, Duplicate, None)];
        assert_eq!(grouped(links), [[1, 2, 3, 4]]);
    }

    #[test]
    fn loose_links_do_not_grow_a_story() {
        let links = vec![
            link(1, 1, 2, Related, Some(0.9)),
            link(2, 2, 3, Related, Some(0.8)),
            link(3, 3, 4, Related, Some(0.7)),
        ];
        assert_eq!(grouped(links), [[1, 2], [3, 4]]);
    }

    #[test]
    fn a_loose_link_never_joins_a_strong_story() {
        for kind in [Related, Citation, ConflictingClaim] {
            assert_eq!(grouped(vec![link(1, 1, 2, SameEvent, None), link(2, 2, 3, kind, Some(1.0))]), [[1, 2]]);
        }
    }

    #[test]
    fn trusted_loose_links_pair_first() {
        let confirmed = StoryLink { status: Status::Confirmed, ..link(2, 2, 3, Related, None) };
        assert_eq!(grouped(vec![link(1, 1, 2, Related, Some(0.9)), confirmed]), [[2, 3]]);
        assert_eq!(grouped(vec![link(1, 1, 2, Related, None), link(2, 2, 3, Related, Some(0.1))]), [[2, 3]]);
        assert_eq!(grouped(vec![link(1, 1, 2, Related, None), link(2, 2, 3, Related, None)]), [[1, 2]]);
    }

    #[test]
    fn a_shared_prefix_names_the_story() {
        assert_eq!(story_name(&["Karfien pakomatka | Isän", "Karfien pako\u{ad}matka | Poliisi"]), "Karfien pakomatka");
        assert_eq!(story_name(&["Karfien pako\u{ad}matka | Isän", "KARFIEN pakomatka | B"]), "Karfien pakomatka");
        assert_eq!(story_name(&["Lahti | A", "Homodisco | B"]), "Lahti | A");
        assert_eq!(story_name(&["Bussi o\u{ad}jassa", "Rovaniemi | Bussi"]), "Bussi ojassa");
        assert_eq!(story_name(&["A | 1", "B | 2", "A | 3", "B | 4"]), "A", "the earlier of two as common");
        assert_eq!(story_name(&["A | 1", "B | 2", "A | 3", "B | 4", "B | 5"]), "B", "the more common");
        assert_eq!(story_name(&[" | 1", " | 2"]), "| 1", "an empty prefix is no name");
    }
}
