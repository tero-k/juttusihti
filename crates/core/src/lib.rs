//! Juttusihti core: domain model, SQLite storage, feed parsing, OPML,
//! full-text search and the research data model.
//!
//! Nothing in this crate needs network access or an AI provider.

pub mod ai_defaults;
pub mod analysis;
pub mod budget;
pub mod categories;
pub mod category_compare;
pub mod category_compare_merge;
pub mod category_history;
pub mod category_limits;
pub mod category_simplify;
pub mod db;
pub mod discovery;
pub mod estimate;
pub mod factcheck;
pub mod feed;
pub mod fulltext;
pub mod graph;
pub mod headlines;
pub mod map_places;
pub mod model;
pub mod normalize;
pub mod opml_io;
pub mod places;
pub mod pricing;
pub mod research;
pub mod review;
pub mod search;
pub mod servers;
pub mod store;
pub mod stories;
pub mod timeline;
pub mod timeline_period;

pub use model::*;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: u32, supported: u32 },
    /// The copy made before an upgrade failed, so the upgrade did not run.
    #[error("not upgrading the database: {0}")]
    Backup(String),
    #[error("feed parse error: {0}")]
    FeedParse(String),
    #[error("OPML error: {0}")]
    Opml(String),
    #[error("invalid search query: {0}")]
    Query(String),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("{name} is full ({count} of {limit})")]
    GroupFull { group: Option<crate::categories::GroupId>, name: String, count: usize, limit: usize },
    #[error("not found")]
    NotFound,
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Current UTC time as unix seconds.
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
