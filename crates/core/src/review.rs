//! Review queues for AI suggestions produced by an analysis session:
//! entity mentions, relationships, relevance classifications and the
//! research summary. Users confirm or reject; nothing is deleted.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::{ArticleId, EntityKind, Error, Origin, RelationshipKind, Result, Status, now};

/// Relevance classes of articles that fit the topic asked about.
const ON_TOPIC_CLASSES: &str = "('relevant', 'possibly_relevant')";

/// Relevance classes that the user can choose to hide from article lists
/// once confirmed. Hiding is a filter, never a deletion.
pub const DISMISSED_CLASSES: &str = "('unrelated', 'duplicate', 'low_information', 'clickbait')";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRow {
    pub mention_id: i64,
    pub article_id: ArticleId,
    pub article_title: String,
    pub entity_id: i64,
    pub entity_name: String,
    pub kind: EntityKind,
    pub role: String,
    pub evidence: Option<String>,
    pub status: Status,
}

/// A name and its mentions in one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRow {
    pub entity_id: i64,
    pub name: String,
    pub kind: EntityKind,
    /// Different articles among `mentions`.
    pub articles: u64,
    /// Mentions nobody has checked.
    pub unchecked: u64,
    /// Newest article first.
    pub mentions: Vec<MentionRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelationshipRow {
    pub id: i64,
    pub source_id: ArticleId,
    pub source_title: String,
    pub target_id: ArticleId,
    pub target_title: String,
    pub kind: RelationshipKind,
    pub evidence: Option<String>,
    pub confidence: Option<f64>,
    pub status: Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelevanceRow {
    pub id: i64,
    pub article_id: ArticleId,
    pub article_title: String,
    pub class: String,
    pub reason: Option<String>,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReviewCounts {
    /// Different names with an unchecked mention.
    pub entities: u64,
    pub relationships: u64,
    /// Unchecked articles that "Hide dismissed" can hide once confirmed.
    pub flagged: u64,
    /// Unchecked articles that fit the topic asked about, surely or possibly.
    pub on_topic: u64,
    /// Whether the run looked for articles on a topic.
    pub has_topic: bool,
    /// Whether there is one as JSON; only a reader that knows its shape can tell if it can be
    /// shown. So too for the answer.
    pub has_summary: bool,
    pub has_answer: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewKind {
    Entities,
    Relationships,
    /// Clickbait, repeats, and off-topic or thin articles.
    Flagged,
    /// Articles that fit the topic asked about.
    OnTopic,
}

/// What one review decision applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTarget {
    Mention(i64),
    /// Every unchecked mention of a name in a session.
    Name {
        session: i64,
        entity: i64,
    },
    Relationship(i64),
    Relevance(i64),
    /// Every unchecked item of a kind in a session.
    All {
        session: i64,
        kind: ReviewKind,
    },
}

/// What one decision changed, so that it can be taken back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewUndo {
    changes: Vec<Change>,
}

impl ReviewUndo {
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    kind: ReviewKind,
    id: i64,
    before: RowState,
    after: RowState,
}

/// The part of a row that a decision can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowState {
    status: Status,
    /// Type and origin, for relationships only.
    link: Option<(RelationshipKind, Origin)>,
}

impl RowState {
    fn read(c: &Connection, kind: ReviewKind, id: i64) -> Result<Option<Self>> {
        let plain = |r: &rusqlite::Row| Ok(RowState { status: r.get(0)?, link: None });
        let row = match kind {
            ReviewKind::Entities => {
                c.prepare_cached("SELECT status FROM article_entities WHERE id = ?1")?.query_row([id], plain)
            }
            ReviewKind::Flagged | ReviewKind::OnTopic => {
                c.prepare_cached("SELECT status FROM article_relevance WHERE id = ?1")?.query_row([id], plain)
            }
            ReviewKind::Relationships => c
                .prepare_cached("SELECT status, kind, origin FROM article_relationships WHERE id = ?1")?
                .query_row([id], |r| Ok(RowState { status: r.get(0)?, link: Some((r.get(1)?, r.get(2)?)) })),
        };
        Ok(row.optional()?)
    }

    fn write(self, c: &Connection, kind: ReviewKind, id: i64) -> Result<()> {
        let done = match (kind, self.link) {
            (ReviewKind::Relationships, Some((link, origin))) => c
                .prepare_cached("UPDATE article_relationships SET status = ?2, kind = ?3, origin = ?4 WHERE id = ?1")?
                .execute(params![id, self.status, link, origin]),
            (ReviewKind::Relationships, None) => c
                .prepare_cached("UPDATE article_relationships SET status = ?2 WHERE id = ?1")?
                .execute(params![id, self.status]),
            (ReviewKind::Entities, _) => c
                .prepare_cached("UPDATE article_entities SET status = ?2 WHERE id = ?1")?
                .execute(params![id, self.status]),
            (ReviewKind::Flagged | ReviewKind::OnTopic, _) => c
                .prepare_cached("UPDATE article_relevance SET status = ?2 WHERE id = ?1")?
                .execute(params![id, self.status]),
        };
        match done {
            Ok(_) => Ok(()),
            // The same pair may already carry this type.
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => {
                Err(Error::Invalid("these articles already have a link of that type".into()))
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Ids of a session's items that nobody has checked, of one name if given.
fn unchecked(c: &Connection, kind: ReviewKind, session: i64, entity: Option<i64>) -> Result<Vec<i64>> {
    let sql = match kind {
        ReviewKind::Entities => {
            "SELECT id FROM article_entities WHERE status = 'suggested' AND (?2 IS NULL OR entity_id = ?2)
               AND suggestion_id IN (SELECT id FROM ai_suggestions WHERE session_id = ?1)"
        }
        ReviewKind::Relationships => {
            "SELECT id FROM article_relationships WHERE status = 'suggested' AND ?2 IS NULL
               AND suggestion_id IN (SELECT id FROM ai_suggestions WHERE session_id = ?1)"
        }
        ReviewKind::Flagged => &format!(
            "SELECT id FROM article_relevance WHERE status = 'suggested' AND ?2 IS NULL AND session_id = ?1
               AND class IN {DISMISSED_CLASSES}"
        ),
        ReviewKind::OnTopic => &format!(
            "SELECT id FROM article_relevance WHERE status = 'suggested' AND ?2 IS NULL AND session_id = ?1
               AND class IN {ON_TOPIC_CLASSES}"
        ),
    };
    let mut stmt = c.prepare(sql)?;
    let ids = stmt.query_map(params![session, entity], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

const RELEVANCE_CLASSES: [&str; 6] =
    ["relevant", "possibly_relevant", "unrelated", "duplicate", "low_information", "clickbait"];

/// Unchecked items only, or all of them with the ones marked wrong.
fn status_filter(only_pending: bool) -> &'static str {
    if only_pending { "= 'suggested'" } else { "IS NOT NULL" }
}

impl Store {
    /// Pending (suggested) counts for a session's review queues.
    pub fn review_counts(&self, session: i64) -> Result<ReviewCounts> {
        let c = self.conn();
        let count = |sql: &str| -> Result<u64> { Ok(c.query_row(sql, [session], |r| r.get::<_, i64>(0))? as u64) };
        Ok(ReviewCounts {
            entities: count(
                "SELECT count(DISTINCT ae.entity_id) FROM article_entities ae JOIN ai_suggestions s ON s.id = ae.suggestion_id
                 WHERE s.session_id = ?1 AND ae.status = 'suggested'",
            )?,
            relationships: count(
                "SELECT count(*) FROM article_relationships r JOIN ai_suggestions s ON s.id = r.suggestion_id
                 WHERE s.session_id = ?1 AND r.status = 'suggested'",
            )?,
            flagged: count(&format!(
                "SELECT count(*) FROM article_relevance
                 WHERE session_id = ?1 AND status = 'suggested' AND class IN {DISMISSED_CLASSES}"
            ))?,
            on_topic: count(&format!(
                "SELECT count(*) FROM article_relevance
                 WHERE session_id = ?1 AND status = 'suggested' AND class IN {ON_TOPIC_CLASSES}"
            ))?,
            // Rows count too: a run of a later version may ask in another way.
            has_topic: count(&format!(
                "SELECT EXISTS(SELECT 1 FROM article_relevance WHERE session_id = ?1 AND class IN {ON_TOPIC_CLASSES})
                     OR EXISTS(SELECT 1 FROM analysis_sessions s, json_each(s.config_json, '$.tasks') t
                               WHERE s.id = ?1 AND t.value = 'relevance')"
            ))? > 0,
            has_summary: self.session_summary(session)?.is_some(),
            has_answer: self.session_answer(session)?.is_some(),
        })
    }

    /// A session's names with their mentions, most articles first. `limit`
    /// counts names; a listed name always has all its mentions.
    pub fn session_names(&self, session: i64, only_pending: bool, limit: u32) -> Result<Vec<NameRow>> {
        let filter = status_filter(only_pending);
        let mut names = self.conn().prepare(&format!(
            "SELECT e.id, e.name, e.kind, count(DISTINCT ae.article_id) AS articles,
                    count(*) FILTER (WHERE ae.status = 'suggested')
             FROM article_entities ae
             JOIN ai_suggestions s ON s.id = ae.suggestion_id
             JOIN entities e ON e.id = ae.entity_id
             WHERE s.session_id = ?1 AND ae.status {filter}
             GROUP BY e.id ORDER BY articles DESC, e.name COLLATE NOCASE, e.id LIMIT ?2"
        ))?;
        let mut mentions = self.conn().prepare(&format!(
            "SELECT ae.id, a.id, a.title, e.id, e.name, e.kind, ae.role, ae.evidence, ae.status
             FROM article_entities ae
             JOIN ai_suggestions s ON s.id = ae.suggestion_id
             JOIN articles a ON a.id = ae.article_id
             JOIN entities e ON e.id = ae.entity_id
             WHERE s.session_id = ?1 AND ae.entity_id = ?2 AND ae.status {filter}
             ORDER BY a.effective_at DESC, ae.id"
        ))?;
        let rows = names.query_map(params![session, limit], |r| {
            Ok(NameRow {
                entity_id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                articles: r.get::<_, i64>(3)? as u64,
                unchecked: r.get::<_, i64>(4)? as u64,
                mentions: Vec::new(),
            })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for name in &mut out {
            let rows = mentions.query_map([session, name.entity_id], |r| {
                Ok(MentionRow {
                    mention_id: r.get(0)?,
                    article_id: r.get(1)?,
                    article_title: r.get(2)?,
                    entity_id: r.get(3)?,
                    entity_name: r.get(4)?,
                    kind: r.get(5)?,
                    role: r.get(6)?,
                    evidence: r.get(7)?,
                    status: r.get(8)?,
                })
            })?;
            name.mentions = rows.collect::<rusqlite::Result<_>>()?;
        }
        Ok(out)
    }

    pub fn session_relationships(&self, session: i64, only_pending: bool, limit: u32) -> Result<Vec<RelationshipRow>> {
        let sql = format!(
            "SELECT r.id, a.id, a.title, b.id, b.title, r.kind, r.evidence, r.confidence, r.status
             FROM article_relationships r
             JOIN ai_suggestions s ON s.id = r.suggestion_id
             JOIN articles a ON a.id = r.source_id
             JOIN articles b ON b.id = r.target_id
             WHERE s.session_id = ?1 AND r.status {}
             ORDER BY r.confidence DESC, r.id LIMIT ?2",
            status_filter(only_pending)
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params![session, limit], |r| {
            Ok(RelationshipRow {
                id: r.get(0)?,
                source_id: r.get(1)?,
                source_title: r.get(2)?,
                target_id: r.get(3)?,
                target_title: r.get(4)?,
                kind: r.get(5)?,
                evidence: r.get(6)?,
                confidence: r.get(7)?,
                status: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Applies one decision and reports what it changed, for [`Store::undo_review`].
    pub fn decide_review(&mut self, target: ReviewTarget, status: Status) -> Result<ReviewUndo> {
        let tx = self.conn_mut().transaction()?;
        let (kind, ids, single) = match target {
            ReviewTarget::Mention(id) => (ReviewKind::Entities, vec![id], true),
            ReviewTarget::Relationship(id) => (ReviewKind::Relationships, vec![id], true),
            ReviewTarget::Relevance(id) => (ReviewKind::Flagged, vec![id], true),
            ReviewTarget::Name { session, entity } => {
                (ReviewKind::Entities, unchecked(&tx, ReviewKind::Entities, session, Some(entity))?, false)
            }
            ReviewTarget::All { session, kind } => (kind, unchecked(&tx, kind, session, None)?, false),
        };
        let mut undo = ReviewUndo::default();
        for id in ids {
            let Some(before) = RowState::read(&tx, kind, id)? else {
                if single {
                    return Err(Error::NotFound);
                }
                continue;
            };
            let after = RowState { status, ..before };
            if after == before {
                continue;
            }
            after.write(&tx, kind, id)?;
            undo.changes.push(Change { kind, id, before, after });
        }
        tx.commit()?;
        Ok(undo)
    }

    /// Changes a relationship's type; the user's choice makes it confirmed.
    pub fn retype_relationship(&mut self, id: i64, link: RelationshipKind) -> Result<ReviewUndo> {
        let tx = self.conn_mut().transaction()?;
        let kind = ReviewKind::Relationships;
        let before = RowState::read(&tx, kind, id)?.ok_or(Error::NotFound)?;
        let after = RowState { status: Status::Confirmed, link: Some((link, Origin::User)) };
        after.write(&tx, kind, id)?;
        tx.commit()?;
        Ok(ReviewUndo { changes: vec![Change { kind, id, before, after }] })
    }

    /// Takes a decision back. Rows changed again since then, or gone, are left
    /// alone; returns how many were restored.
    pub fn undo_review(&mut self, undo: &ReviewUndo) -> Result<usize> {
        let tx = self.conn_mut().transaction()?;
        let mut restored = 0;
        for c in &undo.changes {
            if RowState::read(&tx, c.kind, c.id)? == Some(c.after) {
                c.before.write(&tx, c.kind, c.id)?;
                restored += 1;
            }
        }
        tx.commit()?;
        Ok(restored)
    }

    /// Records a relevance classification. A user decision on the same
    /// article and session is never overwritten by AI output.
    pub fn record_relevance(
        &self,
        article: ArticleId,
        session: Option<i64>,
        class: &str,
        reason: Option<&str>,
        origin: Origin,
        suggestion: Option<i64>,
    ) -> Result<()> {
        if !RELEVANCE_CLASSES.contains(&class) {
            return Err(Error::Invalid(format!("unknown relevance class {class}")));
        }
        let status = if origin == Origin::User { Status::Confirmed } else { Status::Suggested };
        self.conn().execute(
            "INSERT INTO article_relevance(article_id, session_id, class, reason, origin, status, suggestion_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(article_id, session_id) DO UPDATE SET
               class = CASE WHEN article_relevance.origin = 'user' AND excluded.origin = 'ai' THEN article_relevance.class ELSE excluded.class END,
               reason = CASE WHEN article_relevance.origin = 'user' AND excluded.origin = 'ai' THEN article_relevance.reason ELSE excluded.reason END,
               status = CASE WHEN article_relevance.origin = 'user' AND excluded.origin = 'ai' THEN article_relevance.status ELSE excluded.status END,
               origin = CASE WHEN article_relevance.origin = 'user' THEN 'user' ELSE excluded.origin END",
            params![article, session, class, reason, origin, status, suggestion, now()],
        )?;
        Ok(())
    }

    /// A session's clickbait, repeats, and off-topic or thin articles, in that order.
    pub fn session_flagged(&self, session: i64, only_pending: bool, limit: u32) -> Result<Vec<RelevanceRow>> {
        self.relevance_rows(DISMISSED_CLASSES, session, only_pending, limit)
    }

    /// A session's articles on the topic asked about, the surest first.
    pub fn session_on_topic(&self, session: i64, only_pending: bool, limit: u32) -> Result<Vec<RelevanceRow>> {
        self.relevance_rows(ON_TOPIC_CLASSES, session, only_pending, limit)
    }

    fn relevance_rows(&self, classes: &str, session: i64, only_pending: bool, limit: u32) -> Result<Vec<RelevanceRow>> {
        let sql = format!(
            "SELECT r.id, a.id, a.title, r.class, r.reason, r.status
             FROM article_relevance r JOIN articles a ON a.id = r.article_id
             WHERE r.session_id = ?1 AND r.class IN {classes} AND r.status {}
             ORDER BY CASE r.class WHEN 'clickbait' THEN 0 WHEN 'duplicate' THEN 1 WHEN 'unrelated' THEN 2
                      WHEN 'low_information' THEN 3 WHEN 'relevant' THEN 4 ELSE 5 END,
                      a.effective_at DESC LIMIT ?2",
            status_filter(only_pending)
        );
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params![session, limit], |r| {
            Ok(RelevanceRow {
                id: r.get(0)?,
                article_id: r.get(1)?,
                article_title: r.get(2)?,
                class: r.get(3)?,
                reason: r.get(4)?,
                status: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The stored research summary of a session, if any (latest wins).
    pub fn session_summary(&self, session: i64) -> Result<Option<serde_json::Value>> {
        self.latest_suggestion(session, "summary")
    }

    /// The stored answer to a session's question, if any (latest wins).
    pub fn session_answer(&self, session: i64) -> Result<Option<serde_json::Value>> {
        self.latest_suggestion(session, "answer")
    }

    /// A lookup that fails is an error: the result may be there, and it was paid for. One that
    /// is found but damaged counts as none, since no later try could read it either.
    fn latest_suggestion(&self, session: i64, kind: &str) -> Result<Option<serde_json::Value>> {
        let found = self
            .conn()
            .query_row(
                "SELECT payload_json FROM ai_suggestions WHERE session_id = ?1 AND kind = ?2 ORDER BY id DESC LIMIT 1",
                params![session, kind],
                |r| Ok(r.get_ref(0)?.as_str().ok().and_then(|j| serde_json::from_str(j).ok())),
            )
            .optional()?;
        Ok(found.flatten())
    }

    /// Titles for article ids (missing ids are skipped).
    pub fn article_titles(&self, ids: &[ArticleId]) -> Result<Vec<(ArticleId, String)>> {
        let mut stmt = self.conn().prepare_cached("SELECT title FROM articles WHERE id = ?1")?;
        let mut out = Vec::new();
        for id in ids {
            if let Some(t) = stmt.query_row([id], |r| r.get::<_, String>(0)).optional()? {
                out.push((*id, t));
            }
        }
        Ok(out)
    }
}

/// A stored location with its provenance, for the map and places list.
#[derive(Debug, Clone, PartialEq)]
pub struct LocationRow {
    pub id: i64,
    pub article_id: ArticleId,
    pub article_title: String,
    pub feed_name: String,
    /// Publication time of the article (or fetch time), UTC unix seconds.
    pub effective_at: i64,
    pub place_name: String,
    pub country: Option<String>,
    /// `(latitude, longitude)` when known.
    pub coordinates: Option<(f64, f64)>,
    pub role: crate::LocationRole,
    pub evidence: Option<String>,
    pub coordinate_source: Option<String>,
    pub ambiguous: bool,
    pub origin: Origin,
    pub status: Status,
    pub lookup_note: Option<String>,
    /// ISO code of the country a lookup placed it in; `country` is what the AI said.
    pub found_country: Option<String>,
}

impl Store {
    /// Locations, optionally limited to one session's articles. Rejected
    /// locations are left out.
    pub fn locations(&self, session: Option<i64>, limit: u32) -> Result<Vec<LocationRow>> {
        let mut stmt = self.conn().prepare(
            "SELECT l.id, a.id, a.title, l.place_name, l.country, l.latitude, l.longitude, l.role, l.evidence,
                    l.coordinate_source, l.ambiguous, l.origin, l.status, l.lookup_note, f.title, a.effective_at,
                    l.found_country
             FROM article_locations l JOIN articles a ON a.id = l.article_id JOIN feeds f ON f.id = a.feed_id
             WHERE l.status <> 'rejected'
               AND (?1 IS NULL OR l.article_id IN (SELECT article_id FROM analysis_session_articles WHERE session_id = ?1))
             ORDER BY l.latitude IS NULL, l.place_name COLLATE NOCASE, a.effective_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![session, limit], |r| {
            let (lat, lon): (Option<f64>, Option<f64>) = (r.get(5)?, r.get(6)?);
            Ok(LocationRow {
                id: r.get(0)?,
                article_id: r.get(1)?,
                article_title: r.get(2)?,
                place_name: r.get(3)?,
                country: r.get(4)?,
                coordinates: lat.zip(lon),
                role: r.get(7)?,
                evidence: r.get(8)?,
                coordinate_source: r.get(9)?,
                ambiguous: r.get(10)?,
                origin: r.get(11)?,
                status: r.get(12)?,
                lookup_note: r.get(13)?,
                feed_name: r.get(14)?,
                effective_at: r.get(15)?,
                found_country: r.get(16)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Sets (or clears) coordinates placed by the user. Placing a location
    /// is a user verification, so it also confirms it and clears the
    /// ambiguity flag; clearing coordinates leaves the status unchanged and marks the
    /// location `cleared`, so place lookups leave it alone.
    pub fn set_location_coordinates(&self, id: i64, coordinates: Option<(f64, f64)>) -> Result<()> {
        let n = match coordinates {
            Some((lat, lon)) => {
                check_coordinates(lat, lon)?;
                self.conn().execute(
                    "UPDATE article_locations SET latitude = ?2, longitude = ?3, coordinate_source = 'user',
                            status = 'confirmed', ambiguous = 0, lookup_note = NULL, found_country = NULL WHERE id = ?1",
                    params![id, lat, lon],
                )?
            }
            None => self.conn().execute(
                "UPDATE article_locations SET latitude = NULL, longitude = NULL, coordinate_source = 'cleared',
                        ambiguous = 0, lookup_note = NULL, found_country = NULL WHERE id = ?1",
                [id],
            )?,
        };
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Confirms the suggested ones among `ids`; returns how many changed.
    pub fn confirm_locations(&mut self, ids: &[i64]) -> Result<usize> {
        self.each_location(ids, |tx, id| {
            Ok(tx
                .prepare_cached(
                    "UPDATE article_locations SET status = 'confirmed' WHERE id = ?1 AND status = 'suggested'",
                )?
                .execute([id])?)
        })
    }

    /// Rejects `ids`; returns how many changed.
    pub fn reject_locations(&mut self, ids: &[i64]) -> Result<usize> {
        self.each_location(ids, |tx, id| {
            Ok(tx
                .prepare_cached(
                    "UPDATE article_locations SET status = 'rejected' WHERE id = ?1 AND status <> 'rejected'",
                )?
                .execute([id])?)
        })
    }

    /// Places (or clears) all of `ids` like [`Self::set_location_coordinates`],
    /// leaving rejected ones alone; returns how many changed.
    pub fn set_locations_coordinates(&mut self, ids: &[i64], coordinates: Option<(f64, f64)>) -> Result<usize> {
        if let Some((lat, lon)) = coordinates {
            check_coordinates(lat, lon)?;
        }
        self.each_location(ids, |tx, id| {
            Ok(match coordinates {
                Some((lat, lon)) => tx
                    .prepare_cached(
                        "UPDATE article_locations SET latitude = ?2, longitude = ?3, coordinate_source = 'user',
                                status = 'confirmed', ambiguous = 0, lookup_note = NULL, found_country = NULL
                         WHERE id = ?1 AND status <> 'rejected'",
                    )?
                    .execute(params![id, lat, lon])?,
                None => tx
                    .prepare_cached(
                        "UPDATE article_locations SET latitude = NULL, longitude = NULL, coordinate_source = 'cleared',
                                ambiguous = 0, lookup_note = NULL, found_country = NULL
                         WHERE id = ?1 AND status <> 'rejected'",
                    )?
                    .execute([id])?,
            })
        })
    }

    /// Runs `f` for every id in one transaction and adds up the changed rows.
    fn each_location(
        &mut self,
        ids: &[i64],
        f: impl Fn(&rusqlite::Transaction<'_>, i64) -> Result<usize>,
    ) -> Result<usize> {
        let tx = self.conn_mut().transaction()?;
        let mut changed = 0;
        for id in ids {
            changed += f(&tx, *id)?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn decide_location(&self, id: i64, status: Status) -> Result<()> {
        let n = self.conn().execute("UPDATE article_locations SET status = ?2 WHERE id = ?1", params![id, status])?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }
}

fn check_coordinates(lat: f64, lon: f64) -> Result<()> {
    // The ranges also turn away NaN and infinities.
    if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Ok(())
    } else {
        Err(Error::Invalid("coordinates out of range".into()))
    }
}
