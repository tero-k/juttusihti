//! How many categories a group may hold: the detail level, a group's own limit, and the check
//! every limited path makes before it adds a category to a group.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use rusqlite::{Connection, OptionalExtension, params};

use crate::categories::GroupId;
use crate::store::Store;
use crate::{Error, Result};

/// The settings key that holds the detail level.
pub const DETAIL_KEY: &str = "category_detail";

/// The numbers a group limit or a custom detail level may take: any whole number from 1.
pub const LIMIT_RANGE: RangeInclusive<u32> = 1..=u32::MAX;

/// How many categories a group holds unless it has a limit of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Detail {
    Simple,
    #[default]
    Balanced,
    Detailed,
    /// A number of the user's own, in [`LIMIT_RANGE`].
    Custom(u32),
}

impl Detail {
    pub fn limit(self) -> usize {
        match self {
            Detail::Simple => 4,
            Detail::Balanced => 8,
            Detail::Detailed => 12,
            Detail::Custom(n) => n as usize,
        }
    }

    /// The settings value: `simple`, `balanced`, `detailed`, or the custom number.
    pub fn to_setting(self) -> String {
        match self {
            Detail::Simple => "simple".into(),
            Detail::Balanced => "balanced".into(),
            Detail::Detailed => "detailed".into(),
            Detail::Custom(n) => n.to_string(),
        }
    }

    /// Reads a settings value; `None` for anything unknown or out of range.
    pub fn from_setting(value: &str) -> Option<Detail> {
        match value {
            "simple" => Some(Detail::Simple),
            "balanced" => Some(Detail::Balanced),
            "detailed" => Some(Detail::Detailed),
            n => n.parse().ok().filter(|n| LIMIT_RANGE.contains(n)).map(Detail::Custom),
        }
    }
}

/// How full one group is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupFill {
    pub count: usize,
    pub limit: usize,
    pub own_limit: Option<u32>,
}

impl GroupFill {
    pub fn over(&self) -> bool {
        self.count > self.limit
    }

    pub fn full(&self) -> bool {
        self.count >= self.limit
    }
}

/// How full every group and Ungrouped are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    pub groups: HashMap<GroupId, GroupFill>,
    pub ungrouped: GroupFill,
    /// The groups in tree order, for [`Fill::over_groups`].
    order: Vec<GroupId>,
    names: HashMap<GroupId, String>,
}

impl Default for Fill {
    fn default() -> Self {
        Fill::empty(Detail::default())
    }
}

impl Fill {
    /// No groups and nothing in Ungrouped, at this detail level.
    pub fn empty(detail: Detail) -> Fill {
        Fill {
            groups: HashMap::new(),
            ungrouped: GroupFill { count: 0, limit: detail.limit(), own_limit: None },
            order: Vec::new(),
            names: HashMap::new(),
        }
    }

    /// The name of a group, or "Ungrouped".
    pub fn name_of(&self, group: Option<GroupId>) -> &str {
        group.and_then(|g| self.names.get(&g)).map_or("Ungrouped", String::as_str)
    }

    pub fn of(&self, group: Option<GroupId>) -> GroupFill {
        match group {
            Some(g) => self.groups.get(&g).copied().unwrap_or(self.ungrouped),
            None => self.ungrouped,
        }
    }

    /// The groups holding more than their limit, in tree order, Ungrouped last.
    pub fn over_groups(&self) -> Vec<Option<GroupId>> {
        let mut over: Vec<Option<GroupId>> =
            self.order.iter().filter(|g| self.groups[g].over()).map(|g| Some(*g)).collect();
        if self.ungrouped.over() {
            over.push(None);
        }
        over
    }
}

pub(crate) fn detail_of(conn: &Connection) -> Result<Detail> {
    let value: Option<String> =
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [DETAIL_KEY], |r| r.get(0)).optional()?;
    Ok(value.and_then(|v| Detail::from_setting(&v)).unwrap_or_default())
}

pub(crate) fn fill_of(conn: &Connection) -> Result<Fill> {
    let level = detail_of(conn)?.limit();
    let mut stmt = conn.prepare(
        "SELECT g.id, g.category_limit, COUNT(c.id), g.name
         FROM category_groups g LEFT JOIN categories c ON c.group_id = g.id
         GROUP BY g.id ORDER BY g.position, g.name COLLATE NOCASE, g.id",
    )?;
    let mut groups = HashMap::new();
    let mut order = Vec::new();
    let mut names = HashMap::new();
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, GroupId>(0)?, r.get::<_, Option<u32>>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?))
    })?;
    for row in rows {
        let (id, own_limit, count, name) = row?;
        names.insert(id, name);
        let limit = own_limit.map_or(level, |l| l as usize);
        groups.insert(id, GroupFill { count: count as usize, limit, own_limit });
        order.push(id);
    }
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM categories WHERE group_id IS NULL", [], |r| r.get(0))?;
    Ok(Fill { groups, ungrouped: GroupFill { count: count as usize, limit: level, own_limit: None }, order, names })
}

/// Refuses with [`Error::GroupFull`] when the group has no room for one more category.
pub(crate) fn ensure_room(conn: &Connection, group: Option<GroupId>) -> Result<()> {
    let fill = fill_of(conn)?;
    if let Some(g) = group
        && !fill.groups.contains_key(&g)
    {
        return Err(Error::NotFound);
    }
    let now = fill.of(group);
    if !now.full() {
        return Ok(());
    }
    let name = match group {
        Some(g) => conn.query_row("SELECT name FROM category_groups WHERE id = ?1", [g], |r| r.get(0))?,
        None => "Ungrouped".to_string(),
    };
    Err(Error::GroupFull { group, name, count: now.count, limit: now.limit })
}

impl Store {
    pub fn category_detail(&self) -> Result<Detail> {
        detail_of(self.conn())
    }

    /// Sets the detail level; a custom number below 1 is refused.
    pub fn set_category_detail(&self, detail: Detail) -> Result<()> {
        if let Detail::Custom(n) = detail
            && !LIMIT_RANGE.contains(&n)
        {
            return Err(Error::Invalid(format!("a detail level is at least 1, not {n}")));
        }
        self.set_setting(DETAIL_KEY, &detail.to_setting())
    }

    /// Sets a group's own limit (at least 1), or `None` to follow the detail level.
    pub fn set_group_limit(&self, group: GroupId, limit: Option<u32>) -> Result<()> {
        if let Some(l) = limit
            && !LIMIT_RANGE.contains(&l)
        {
            return Err(Error::Invalid(format!("a group limit is at least 1, not {l}")));
        }
        let n = self
            .conn()
            .execute("UPDATE category_groups SET category_limit = ?1 WHERE id = ?2", params![limit, group])?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub fn fill(&self) -> Result<Fill> {
        fill_of(self.conn())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_in_a_group_that_does_not_exist_is_not_found() {
        let s = Store::open_in_memory().unwrap();
        assert!(matches!(ensure_room(s.conn(), Some(999)), Err(Error::NotFound)));
        assert!(ensure_room(s.conn(), None).is_ok());
    }
}
