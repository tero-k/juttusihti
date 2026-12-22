//! Stories: articles joined by links, for the relationship map and the timeline.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use crate::normalize::normalize_text;
use crate::store::Store;
use crate::{ArticleId, RelationshipKind, Result, Status};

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
