//! Local full-text search over SQLite FTS5.
//!
//! User (or AI-suggested) query text is parsed into a small AST and then
//! rendered into FTS5 syntax with every term quoted, so input can never
//! inject FTS5 operators or SQL. Filters become bound SQL parameters.
//!
//! Supported syntax:
//! - `word`, `word*` (prefix), `"exact phrase"`
//! - `AND` (also implicit between terms), `OR`, `NOT x` / `-x`
//! - `( ... )` grouping
//! - `NEAR(word word ..., 10)` proximity
//! - `title:word`, `author:word`, `summary:word`, `content:word` column filters

use rusqlite::types::Value;
use serde::{Deserialize, Serialize};

use crate::{ArticleSummary, Error, Page, Result, View};

/// Snippet highlight markers. The UI splits on these; they never occur in
/// stored text because `html_to_text` output does not contain control chars
/// that matter here and the markers are stripped on input.
pub const HIGHLIGHT_START: char = '\u{2}';
pub const HIGHLIGHT_END: char = '\u{3}';

const MAX_QUERY_CHARS: usize = 2_000;
const MAX_NODES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Column {
    Title,
    Summary,
    Content,
    Author,
}

impl Column {
    /// The FTS5 column filter. Content covers both the feed's content and
    /// the text fetched from the article's page.
    fn fts_name(&self) -> &'static str {
        match self {
            Column::Title => "title",
            Column::Summary => "summary_text",
            Column::Content => "{content_text fetched_text}",
            Column::Author => "author",
        }
    }
    /// The name shown when describing a query back to the user.
    fn label(&self) -> &'static str {
        match self {
            Column::Content => "content_text",
            other => other.fts_name(),
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "title" | "otsikko" => Some(Column::Title),
            "summary" | "description" => Some(Column::Summary),
            "content" | "text" => Some(Column::Content),
            "author" => Some(Column::Author),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Node {
    Term { text: String, prefix: bool, column: Option<Column> },
    Phrase { words: Vec<String>, column: Option<Column> },
    Near { words: Vec<String>, distance: u32 },
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
}

/// Parses query text. Returns `Ok(None)` for an empty query.
pub fn parse_query(input: &str) -> Result<Option<Node>> {
    if input.chars().count() > MAX_QUERY_CHARS {
        return Err(Error::Query("query is too long".into()));
    }
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Ok(None);
    }
    let mut p = Parser { tokens, pos: 0, nodes: 0 };
    let node = p.or()?;
    if p.pos != p.tokens.len() {
        return Err(Error::Query(format!("unexpected {:?}", p.tokens[p.pos])));
    }
    validate(&node, true)?;
    Ok(Some(node))
}

/// Renders a parsed query as an FTS5 MATCH expression.
pub fn to_fts5(node: &Node) -> String {
    match node {
        Node::Term { text, prefix, column } => {
            let mut s = col_prefix(column);
            s.push_str(&quote(text));
            if *prefix {
                s.push('*');
            }
            s
        }
        Node::Phrase { words, column } => {
            let mut s = col_prefix(column);
            s.push_str(&quote(&words.join(" ")));
            s
        }
        Node::Near { words, distance } => {
            let inner: Vec<String> = words.iter().map(|w| quote(w)).collect();
            format!("NEAR({}, {distance})", inner.join(" "))
        }
        Node::Or(items) => {
            let parts: Vec<String> = items.iter().map(to_fts5).collect();
            format!("({})", parts.join(" OR "))
        }
        Node::And(items) => {
            let (neg, pos): (Vec<&Node>, Vec<&Node>) = items.iter().partition(|n| matches!(n, Node::Not(_)));
            let pos: Vec<String> = pos.into_iter().map(to_fts5).collect();
            let mut s = format!("({})", pos.join(" AND "));
            for n in neg {
                if let Node::Not(inner) = n {
                    s = format!("({s} NOT {})", to_fts5(inner));
                }
            }
            s
        }
        // A standalone NOT is rejected by `validate`; render defensively.
        Node::Not(inner) => to_fts5(inner),
    }
}

/// Human-readable form of the interpreted query, shown to the user.
pub fn describe(node: &Node) -> String {
    match node {
        Node::Term { text, prefix, column } => {
            format!(
                "{}{}{}",
                column.as_ref().map(|c| format!("{}:", c.label())).unwrap_or_default(),
                text,
                if *prefix { "*" } else { "" }
            )
        }
        Node::Phrase { words, column } => {
            format!("{}\"{}\"", column.as_ref().map(|c| format!("{}:", c.label())).unwrap_or_default(), words.join(" "))
        }
        Node::Near { words, distance } => format!("NEAR({}, {distance})", words.join(" ")),
        Node::And(items) => format!("({})", items.iter().map(describe).collect::<Vec<_>>().join(" AND ")),
        Node::Or(items) => format!("({})", items.iter().map(describe).collect::<Vec<_>>().join(" OR ")),
        Node::Not(inner) => format!("NOT {}", describe(inner)),
    }
}

fn col_prefix(column: &Option<Column>) -> String {
    column.as_ref().map(|c| format!("{} : ", c.fts_name())).unwrap_or_default()
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn validate(node: &Node, top: bool) -> Result<()> {
    match node {
        Node::Not(_) if top => Err(Error::Query("a query cannot consist only of excluded terms".into())),
        Node::Not(inner) => validate(inner, false),
        Node::And(items) => {
            if items.iter().all(|n| matches!(n, Node::Not(_))) {
                return Err(Error::Query("a query needs at least one term that is not excluded".into()));
            }
            items.iter().try_for_each(|n| validate(n, false))
        }
        Node::Or(items) => items.iter().try_for_each(|n| match n {
            Node::Not(_) => Err(Error::Query("NOT cannot be used directly inside OR".into())),
            n => validate(n, false),
        }),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Word(String),
    Phrase(String),
    Column(Column),
    LParen,
    RParen,
    Comma,
    And,
    Or,
    Not,
    Near,
    Star,
}

fn tokenize(input: &str) -> Result<Vec<Tok>> {
    let mut out = Vec::new();
    let mut chars = input.chars().filter(|c| *c != HIGHLIGHT_START && *c != HIGHLIGHT_END).peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut phrase = String::new();
            let mut closed = false;
            for ch in chars.by_ref() {
                if ch == '"' {
                    closed = true;
                    break;
                }
                phrase.push(ch);
            }
            if !closed {
                return Err(Error::Query("unterminated quote".into()));
            }
            out.push(Tok::Phrase(phrase));
        } else if c == '(' {
            chars.next();
            out.push(Tok::LParen);
        } else if c == ')' {
            chars.next();
            out.push(Tok::RParen);
        } else if c == ',' {
            chars.next();
            out.push(Tok::Comma);
        } else if c == '*' {
            chars.next();
            out.push(Tok::Star);
        } else if c == '-' {
            // A leading '-' negates the following term; stray dashes are ignored.
            chars.next();
            if chars.peek().is_some_and(|n| n.is_alphanumeric() || *n == '"' || *n == '(') {
                out.push(Tok::Not);
            }
        } else {
            let mut word = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() || matches!(ch, '"' | '(' | ')' | ',' | '*') {
                    break;
                }
                if ch == ':' {
                    break;
                }
                word.push(ch);
                chars.next();
            }
            if chars.peek() == Some(&':') {
                chars.next();
                match Column::parse(&word) {
                    Some(col) => {
                        out.push(Tok::Column(col));
                        continue;
                    }
                    None => word.push(':'),
                }
            }
            match word.as_str() {
                "AND" => out.push(Tok::And),
                "OR" => out.push(Tok::Or),
                "NOT" => out.push(Tok::Not),
                "NEAR" if chars.peek() == Some(&'(') => out.push(Tok::Near),
                _ => {
                    // Keep only characters the unicode61 tokenizer treats as
                    // token characters; split the rest into separate words.
                    let parts: Vec<String> = split_token_chars(&word);
                    match parts.len() {
                        0 => {}
                        1 => out.push(Tok::Word(parts.into_iter().next().unwrap())),
                        // "Pohjois-Suomi" style words become an exact phrase.
                        _ => out.push(Tok::Phrase(parts.join(" "))),
                    }
                }
            }
        }
    }
    Ok(out)
}

fn split_token_chars(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).map(str::to_string).collect()
}

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
    nodes: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }
    fn bump(&mut self) -> Option<Tok> {
        let t = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn count(&mut self) -> Result<()> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(Error::Query("query has too many terms".into()));
        }
        Ok(())
    }

    fn or(&mut self) -> Result<Node> {
        let mut items = vec![self.and()?];
        while self.peek() == Some(&Tok::Or) {
            self.bump();
            items.push(self.and()?);
        }
        Ok(if items.len() == 1 { items.pop().unwrap() } else { Node::Or(items) })
    }

    fn and(&mut self) -> Result<Node> {
        let mut items = vec![self.unary()?];
        loop {
            match self.peek() {
                Some(Tok::And) => {
                    self.bump();
                    items.push(self.unary()?);
                }
                Some(Tok::Or | Tok::RParen | Tok::Comma) | None => break,
                Some(_) => items.push(self.unary()?),
            }
        }
        Ok(if items.len() == 1 { items.pop().unwrap() } else { Node::And(items) })
    }

    fn unary(&mut self) -> Result<Node> {
        if self.peek() == Some(&Tok::Not) {
            self.bump();
            return Ok(Node::Not(Box::new(self.primary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Node> {
        self.count()?;
        let column = if let Some(Tok::Column(c)) = self.peek() {
            let c = c.clone();
            self.bump();
            Some(c)
        } else {
            None
        };
        match self.bump() {
            Some(Tok::Word(w)) => {
                let prefix = self.peek() == Some(&Tok::Star);
                if prefix {
                    self.bump();
                }
                Ok(Node::Term { text: w, prefix, column })
            }
            Some(Tok::Phrase(p)) => {
                let words = split_token_chars(&p);
                if words.is_empty() {
                    return Err(Error::Query("empty phrase".into()));
                }
                Ok(Node::Phrase { words, column })
            }
            Some(Tok::LParen) if column.is_none() => {
                let inner = self.or()?;
                if self.bump() != Some(Tok::RParen) {
                    return Err(Error::Query("missing closing parenthesis".into()));
                }
                Ok(inner)
            }
            Some(Tok::Near) if column.is_none() => self.near(),
            Some(t) => Err(Error::Query(format!("unexpected {t:?}"))),
            None => Err(Error::Query("query ends unexpectedly".into())),
        }
    }

    fn near(&mut self) -> Result<Node> {
        if self.bump() != Some(Tok::LParen) {
            return Err(Error::Query("NEAR must be followed by '('".into()));
        }
        let mut words = Vec::new();
        let mut distance = 10;
        loop {
            match self.bump() {
                Some(Tok::Word(w)) => words.push(w),
                Some(Tok::Phrase(p)) => words.extend(split_token_chars(&p)),
                Some(Tok::Comma) => {
                    match self.bump() {
                        Some(Tok::Word(n)) => {
                            distance = n.parse().map_err(|_| Error::Query("NEAR distance must be a number".into()))?;
                        }
                        _ => return Err(Error::Query("NEAR distance must be a number".into())),
                    }
                    if self.bump() != Some(Tok::RParen) {
                        return Err(Error::Query("missing ')' after NEAR distance".into()));
                    }
                    break;
                }
                Some(Tok::RParen) => break,
                _ => return Err(Error::Query("NEAR accepts only words".into())),
            }
        }
        if words.len() < 2 {
            return Err(Error::Query("NEAR needs at least two words".into()));
        }
        Ok(Node::Near { words, distance: distance.min(1000) })
    }
}

/// Splits submitted search text into separately removable terms.
///
/// Words outside quotes and parentheses become one term each, so `Macron
/// Ranska` gives two. When a piece cannot stand beside a plain word (an
/// `OR`, a bare `NOT`, a `title:` with nothing after it), the whole input
/// stays one term so its meaning does not change. Errors when the input
/// itself does not parse.
pub fn split_terms(input: &str) -> Result<Vec<String>> {
    if parse_query(input)?.is_none() {
        return Ok(Vec::new());
    }
    let pieces = top_level_pieces(input);
    // A piece is its own term only if it is valid next to a plain word.
    let stands_alone = |p: &str| parse_query(&format!("x {p}")).is_ok_and(|n| n.is_some());
    if pieces.iter().all(|p| stands_alone(p)) { Ok(pieces) } else { Ok(vec![input.trim().to_string()]) }
}

/// Joins terms from [`split_terms`] into one query in which every term must match.
/// A term of several pieces, such as `a OR b`, is put in parentheses.
pub fn join_terms(terms: &[String]) -> String {
    terms
        .iter()
        .map(|t| if top_level_pieces(t).len() > 1 { format!("({t})") } else { t.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits on whitespace outside quotes and parentheses.
fn top_level_pieces(input: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut depth) = (false, 0usize);
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && !quoted && depth == 0 => {
                if !current.is_empty() {
                    pieces.push(std::mem::take(&mut current));
                }
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// A complete, serializable search: text plus structured filters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: String,
    pub view: View,
    pub feed_ids: Vec<i64>,
    /// Only articles of this feed; intersects with `feed_ids`.
    #[serde(default)]
    pub category_feed_id: Option<i64>,
    pub folder_ids: Vec<i64>,
    /// Inclusive lower bound, UTC unix seconds.
    pub from: Option<i64>,
    /// Exclusive upper bound, UTC unix seconds.
    pub to: Option<i64>,
    /// Articles must carry all of these labels.
    pub label_ids: Vec<i64>,
    /// Articles must be in all of these categories.
    #[serde(default)]
    pub category_ids: Vec<i64>,
    /// Articles must be in at least one category of each of these groups.
    #[serde(default)]
    pub group_ids: Vec<i64>,
    /// Only articles in no category.
    #[serde(default)]
    pub uncategorized: bool,
    /// Only articles with no mapped or unsorted publisher terms (none, or only ignored ones).
    #[serde(default)]
    pub without_terms: bool,
    /// Only these articles, when not empty. A passing filter: saved searches leave it out.
    #[serde(skip)]
    pub article_ids: Vec<i64>,
    pub entity_ids: Vec<i64>,
    pub event_ids: Vec<i64>,
    /// Also match AI suggestions that the user has not yet confirmed.
    pub include_suggested: bool,
    /// Only articles whose feed supplied a publication date. When false,
    /// undated articles fall back to their fetch time for date ranges.
    #[serde(default)]
    pub require_published_date: bool,
    /// Hide articles the user confirmed as unrelated, duplicate, low
    /// information or clickbait. Turning this off reveals them again.
    #[serde(default)]
    pub hide_dismissed: bool,
    /// Leave out articles whose category is hidden.
    #[serde(default)]
    pub hide_hidden_categories: bool,
}

/// Counts stop at this many matches; beyond it the UI shows "10,000+".
pub const COUNT_CAP: u64 = 10_000;

/// Search results plus the interpreted query for display.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResults {
    pub items: Vec<ArticleSummary>,
    /// Number of matches, exact unless `total_is_exact` is false (then at least this many).
    pub total: u64,
    pub total_is_exact: bool,
    /// True when more than [`COUNT_CAP`] text matches exist: results are then
    /// ranked among the [`COUNT_CAP`] most recently stored matches.
    pub ranked_window: bool,
    pub interpreted: Option<String>,
}

/// Whether article `a` (joined with its feed `f`) is in the category (or
/// categories) `target` picks: its manual category; otherwise its mapped
/// publisher terms; with none mapped, its feed's default category; with
/// neither, its AI category. `target` is a condition on a category id (`= ?`,
/// `IN (...)`, `IS NOT NULL`); it appears [`MEMBERSHIP_TARGETS`] times, so a
/// parameter is bound that many times. It is true or false, never NULL, so `NOT` works on it.
pub(crate) fn category_membership(target: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM article_categories ac WHERE ac.article_id = a.id AND ac.user_category_id {target})
         OR (NOT EXISTS (SELECT 1 FROM article_categories m WHERE m.article_id = a.id AND m.user_category_id IS NOT NULL)
             AND (EXISTS (SELECT 1 FROM article_terms t JOIN feed_terms ft ON ft.id = t.term_id
                          WHERE t.article_id = a.id AND ft.category_id {target})
                  OR (NOT EXISTS (SELECT 1 FROM article_terms t JOIN feed_terms ft ON ft.id = t.term_id
                                  WHERE t.article_id = a.id AND ft.category_id IS NOT NULL)
                      AND ((f.default_category_id IS NOT NULL AND f.default_category_id {target})
                           OR (f.default_category_id IS NULL
                               AND EXISTS (SELECT 1 FROM article_categories ac
                                           WHERE ac.article_id = a.id AND ac.ai_category_id {target}))))))"
    )
}

/// How many times [`category_membership`] uses its `target`.
pub(crate) const MEMBERSHIP_TARGETS: usize = 4;

/// Builds the WHERE clause shared by search, counting and analysis scoping.
/// Returns (`FROM ... WHERE ...` SQL, parameters, has_fts).
pub(crate) fn build_where(q: &SearchQuery) -> Result<(String, Vec<Value>, Option<Node>)> {
    let node = parse_query(&q.text)?;
    let mut sql = String::from(" FROM articles a JOIN feeds f ON f.id = a.feed_id");
    let mut params: Vec<Value> = Vec::new();
    if node.is_some() {
        sql.push_str(" JOIN articles_fts ON articles_fts.rowid = a.id");
    }
    sql.push_str(" WHERE 1=1");
    if let Some(n) = &node {
        sql.push_str(" AND articles_fts MATCH ?");
        params.push(Value::Text(to_fts5(n)));
    }
    match q.view {
        View::All => {}
        View::Unread => sql.push_str(" AND a.is_read = 0"),
        View::Saved => sql.push_str(" AND a.is_saved = 1"),
    }
    if q.require_published_date {
        sql.push_str(" AND a.published_at IS NOT NULL");
    }
    if q.hide_dismissed {
        sql.push_str(&format!(
            " AND NOT EXISTS (SELECT 1 FROM article_relevance rv WHERE rv.article_id = a.id
               AND rv.status = 'confirmed' AND rv.class IN {})",
            crate::review::DISMISSED_CLASSES
        ));
    }
    let in_list = |sql: &mut String, params: &mut Vec<Value>, col: &str, ids: &[i64]| {
        if !ids.is_empty() {
            sql.push_str(&format!(" AND {col} IN ({})", vec!["?"; ids.len()].join(",")));
            params.extend(ids.iter().map(|i| Value::Integer(*i)));
        }
    };
    in_list(&mut sql, &mut params, "a.feed_id", &q.feed_ids);
    in_list(&mut sql, &mut params, "f.folder_id", &q.folder_ids);
    if !q.article_ids.is_empty() {
        // Written into the SQL, not bound: a long list would pass SQLite's parameter limit.
        let ids: Vec<String> = q.article_ids.iter().map(i64::to_string).collect();
        sql.push_str(&format!(" AND a.id IN ({})", ids.join(",")));
    }
    if let Some(feed) = q.category_feed_id {
        sql.push_str(" AND a.feed_id = ?");
        params.push(Value::Integer(feed));
    }
    if let Some(from) = q.from {
        sql.push_str(" AND a.effective_at >= ?");
        params.push(Value::Integer(from));
    }
    if let Some(to) = q.to {
        sql.push_str(" AND a.effective_at < ?");
        params.push(Value::Integer(to));
    }
    let statuses = if q.include_suggested { "('confirmed','suggested')" } else { "('confirmed')" };
    for id in &q.label_ids {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM article_labels x WHERE x.article_id = a.id AND x.label_id = ? AND x.status IN {statuses})"
        ));
        params.push(Value::Integer(*id));
    }
    for id in &q.category_ids {
        sql.push_str(&format!(" AND ({})", category_membership("= ?")));
        params.extend(std::iter::repeat_n(Value::Integer(*id), MEMBERSHIP_TARGETS));
    }
    for id in &q.group_ids {
        sql.push_str(&format!(
            " AND ({} OR f.category_group_id = ?)",
            category_membership("IN (SELECT id FROM categories WHERE group_id = ?)")
        ));
        params.extend(std::iter::repeat_n(Value::Integer(*id), MEMBERSHIP_TARGETS + 1));
    }
    if q.uncategorized {
        sql.push_str(&format!(" AND NOT ({})", category_membership("IS NOT NULL")));
    }
    if q.hide_hidden_categories {
        sql.push_str(&format!(" AND NOT ({})", category_membership("IN (SELECT id FROM categories WHERE hidden = 1)")));
    }
    if q.without_terms {
        sql.push_str(
            " AND NOT EXISTS (SELECT 1 FROM article_terms t JOIN feed_terms ft ON ft.id = t.term_id
                              WHERE t.article_id = a.id AND ft.ignored = 0)",
        );
    }
    for id in &q.entity_ids {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM article_entities x WHERE x.article_id = a.id AND x.entity_id = ? AND x.status IN {statuses})"
        ));
        params.push(Value::Integer(*id));
    }
    for id in &q.event_ids {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM article_events x WHERE x.article_id = a.id AND x.event_id = ? AND x.status IN {statuses})"
        ));
        params.push(Value::Integer(*id));
    }
    Ok((sql, params, node))
}

/// Counts matches up to `cap` (+1 to know whether there are more).
fn count_capped(conn: &rusqlite::Connection, from_where: &str, params: &[Value], cap: u64) -> Result<(u64, bool)> {
    let mut p = params.to_vec();
    p.push(Value::Integer(cap as i64 + 1));
    let n: i64 = conn.query_row(
        &format!("SELECT count(*) FROM (SELECT 1{from_where} LIMIT ?)"),
        rusqlite::params_from_iter(p.iter()),
        |r| r.get(0),
    )?;
    let n = n as u64;
    Ok(if n > cap { (cap, false) } else { (n, true) })
}

const BM25: &str = "bm25(articles_fts, 10.0, 3.0, 1.0, 2.0, 1.0)";

/// Runs a search with pagination. Text queries are ranked by bm25 with
/// title matches weighted highest; filter-only queries are newest first.
///
/// Text search runs in two steps: the page is chosen from (id, rank) pairs
/// only, then snippets and details are computed for that page alone. When
/// more than [`COUNT_CAP`] articles match, ranking covers the most recently
/// stored [`COUNT_CAP`] matches, which keeps very common words fast.
pub fn search(conn: &rusqlite::Connection, q: &SearchQuery, page: Page) -> Result<SearchResults> {
    search_capped(conn, q, page, COUNT_CAP)
}

#[doc(hidden)]
pub fn search_capped(conn: &rusqlite::Connection, q: &SearchQuery, page: Page, cap: u64) -> Result<SearchResults> {
    let (from_where, params, node) = build_where(q)?;
    let (total, total_is_exact) = count_capped(conn, &from_where, &params, cap)?;
    let interpreted = node.as_ref().map(describe);

    let Some(node) = node else {
        let mut p = params.clone();
        p.push(Value::Integer(page.limit as i64));
        p.push(Value::Integer(page.offset as i64));
        let sql = format!(
            "SELECT a.id, a.feed_id, f.title, a.title, a.url, a.effective_at, a.is_read, a.is_saved, NULL, NULL{from_where}
             ORDER BY a.effective_at DESC, a.id DESC LIMIT ? OFFSET ?"
        );
        let mut stmt = conn.prepare(&sql)?;
        let items =
            stmt.query_map(rusqlite::params_from_iter(p.iter()), summary_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        return Ok(SearchResults { items, total, total_is_exact, ranked_window: false, interpreted });
    };

    // Step 1: choose the page from ids and ranks only.
    let ranked_window = !total_is_exact;
    let mut p = params.clone();
    let inner = if ranked_window {
        p.push(Value::Integer(cap as i64));
        format!(
            "SELECT a.id AS id, {BM25} AS rank, a.effective_at AS at{from_where} ORDER BY articles_fts.rowid DESC LIMIT ?"
        )
    } else {
        format!("SELECT a.id AS id, {BM25} AS rank, a.effective_at AS at{from_where}")
    };
    p.push(Value::Integer(page.limit as i64));
    p.push(Value::Integer(page.offset as i64));
    let mut stmt =
        conn.prepare(&format!("SELECT id, rank FROM ({inner}) ORDER BY rank, at DESC, id DESC LIMIT ? OFFSET ?"))?;
    let ranked: Vec<(i64, f64)> = stmt
        .query_map(rusqlite::params_from_iter(p.iter()), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if ranked.is_empty() {
        return Ok(SearchResults { items: Vec::new(), total, total_is_exact, ranked_window, interpreted });
    }

    // Step 2: details and highlighted snippets for this page only.
    let placeholders = vec!["?"; ranked.len()].join(",");
    let sql = format!(
        "SELECT a.id, a.feed_id, f.title, a.title, a.url, a.effective_at, a.is_read, a.is_saved,
                snippet(articles_fts, -1, '{HIGHLIGHT_START}', '{HIGHLIGHT_END}', '…', 16), NULL
         FROM articles_fts JOIN articles a ON a.id = articles_fts.rowid JOIN feeds f ON f.id = a.feed_id
         WHERE articles_fts MATCH ? AND articles_fts.rowid IN ({placeholders})"
    );
    let mut p: Vec<Value> = vec![Value::Text(to_fts5(&node))];
    p.extend(ranked.iter().map(|(id, _)| Value::Integer(*id)));
    let mut stmt = conn.prepare(&sql)?;
    let mut by_id: std::collections::HashMap<i64, ArticleSummary> = stmt
        .query_map(rusqlite::params_from_iter(p.iter()), summary_row)?
        .map(|r| r.map(|a| (a.id, a)))
        .collect::<rusqlite::Result<_>>()?;
    let items = ranked
        .into_iter()
        .filter_map(|(id, rank)| by_id.remove(&id).map(|a| ArticleSummary { rank: Some(rank), ..a }))
        .collect();
    Ok(SearchResults { items, total, total_is_exact, ranked_window, interpreted })
}

fn summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArticleSummary> {
    Ok(ArticleSummary {
        id: r.get(0)?,
        feed_id: r.get(1)?,
        feed_title: r.get(2)?,
        title: r.get(3)?,
        url: r.get(4)?,
        effective_at: r.get(5)?,
        is_read: r.get(6)?,
        is_saved: r.get(7)?,
        snippet: r.get(8)?,
        rank: r.get(9)?,
    })
}

/// Article ids matching a query, newest first, up to `limit`. Used to
/// scope analysis sessions.
pub fn matching_ids(conn: &rusqlite::Connection, q: &SearchQuery, limit: u32) -> Result<Vec<i64>> {
    let (from_where, mut params, _) = build_where(q)?;
    params.push(Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&format!("SELECT a.id{from_where} ORDER BY a.effective_at DESC, a.id DESC LIMIT ?"))?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fts(q: &str) -> String {
        to_fts5(&parse_query(q).unwrap().unwrap())
    }

    #[test]
    fn renders_basic_syntax() {
        assert_eq!(fts("sää"), "\"sää\"");
        assert_eq!(fts("työttömyys*"), "\"työttömyys\"*");
        assert_eq!(fts("a b"), "(\"a\" AND \"b\")");
        assert_eq!(fts("a OR b c"), "(\"a\" OR (\"b\" AND \"c\"))");
        assert_eq!(fts("\"city council\""), "\"city council\"");
        assert_eq!(fts("title:tram"), "title : \"tram\"");
        assert_eq!(fts("NEAR(council tram, 5)"), "NEAR(\"council\" \"tram\", 5)");
        assert_eq!(fts("(a OR b) NOT c"), "(((\"a\" OR \"b\")) NOT \"c\")");
        assert_eq!(fts("a -b"), "((\"a\") NOT \"b\")");
        assert_eq!(fts("Pohjois-Suomi"), "\"Pohjois Suomi\"");
    }

    #[test]
    fn neutralizes_operator_injection() {
        // FTS5 special characters inside words never reach the MATCH string unquoted.
        assert_eq!(fts("a^b"), "\"a b\"");
        assert_eq!(fts("x:y"), "(\"x\" AND \"y\")");
        assert_eq!(fts("near"), "\"near\"");
        assert_eq!(fts("'; DROP TABLE articles; --"), "(\"DROP\" AND \"TABLE\" AND \"articles\")");
    }

    #[test]
    fn rejects_bad_queries() {
        for q in ["NOT a", "-a", "\"open", "(a", "a OR NOT b", "NEAR(a)", "NEAR(a b, x)"] {
            assert!(parse_query(q).is_err(), "{q} should be rejected");
        }
        assert!(parse_query("   ").unwrap().is_none());
        assert!(parse_query(&"a ".repeat(100)).is_err());
    }

    fn split(q: &str) -> Vec<String> {
        split_terms(q).unwrap()
    }

    #[test]
    fn splits_terms_for_chips() {
        assert_eq!(split("Macron  Ranska"), ["Macron", "Ranska"]);
        assert_eq!(split("\"city council\" tram"), ["\"city council\"", "tram"]);
        assert_eq!(split("a -b lumi* title:sää"), ["a", "-b", "lumi*", "title:sää"]);
        assert_eq!(split("NEAR(council tram, 5) x"), ["NEAR(council tram, 5)", "x"]);
        // Operators keep the input whole so its meaning does not change.
        assert_eq!(split("a OR b"), ["a OR b"]);
        assert_eq!(split("a NOT b"), ["a NOT b"]);
        assert_eq!(split("title: sää"), ["title: sää"]);
        assert!(split("   ").is_empty());
        assert!(split_terms("\"open").is_err());
    }

    #[test]
    fn joins_terms_so_each_must_match() {
        let terms = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join_terms(&terms(&["Macron", "Ranska"])), "Macron Ranska");
        assert_eq!(join_terms(&terms(&["a OR b", "c"])), "(a OR b) c");
        assert_eq!(fts(&join_terms(&terms(&["a OR b", "c"]))), "((\"a\" OR \"b\") AND \"c\")");
        assert_eq!(join_terms(&[]), "");
    }

    #[test]
    fn describes_interpretation() {
        let n = parse_query("title:sää OR lumi*").unwrap().unwrap();
        assert_eq!(describe(&n), "(title:sää OR lumi*)");
    }
}
