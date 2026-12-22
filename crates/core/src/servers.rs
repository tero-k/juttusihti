//! Self-hosted OpenAI-compatible servers and the cached lists of models
//! that providers and servers offer.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::store::Store;

pub type ServerId = u32;

const SERVERS_SETTING: &str = "ai_servers";
const MODEL_LIST_PREFIX: &str = "model_list:";
const STALE_AFTER_SECS: i64 = 24 * 60 * 60;

/// A server the user hosts, reachable over an OpenAI-compatible API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// 0 when not yet saved.
    pub id: ServerId,
    pub name: String,
    pub base_url: String,
    /// Whether the address was a home address when last checked.
    pub home: bool,
}

/// Which server a run used; the name is kept so reports survive removal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRef {
    pub id: ServerId,
    pub name: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ServerBook {
    #[serde(default)]
    next_id: ServerId,
    #[serde(default)]
    servers: Vec<Server>,
}

/// Models a provider or server listed, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelList {
    pub fetched_at: Timestamp,
    pub models: Vec<String>,
}

impl ModelList {
    /// Older than 24 hours.
    pub fn is_stale(&self, now: Timestamp) -> bool {
        now.as_second() - self.fetched_at.as_second() > STALE_AFTER_SECS
    }
}

impl Store {
    fn server_book(&self) -> Result<ServerBook> {
        Ok(self.setting(SERVERS_SETTING)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
    }

    pub fn servers(&self) -> Result<Vec<Server>> {
        Ok(self.server_book()?.servers)
    }

    /// Saves a server. Id 0 adds a new one with the next unused id (ids of
    /// removed servers are never reused); any other id replaces that server.
    pub fn save_server(&self, mut s: Server) -> Result<Server> {
        let mut book = self.server_book()?;
        let highest = book.servers.iter().map(|x| x.id).max().unwrap_or(0);
        if s.id == 0 {
            s.id = book.next_id.max(highest) + 1;
            book.next_id = s.id;
            book.servers.push(s.clone());
        } else if let Some(existing) = book.servers.iter_mut().find(|x| x.id == s.id) {
            *existing = s.clone();
        } else {
            book.next_id = book.next_id.max(s.id);
            book.servers.push(s.clone());
        }
        self.set_setting(SERVERS_SETTING, &serde_json::to_string(&book)?)?;
        Ok(s)
    }

    pub fn remove_server(&self, id: ServerId) -> Result<()> {
        let mut book = self.server_book()?;
        // Keep the counter past the removed id even if it was the highest.
        let highest = book.servers.iter().map(|x| x.id).max().unwrap_or(0);
        book.next_id = book.next_id.max(highest);
        book.servers.retain(|x| x.id != id);
        self.set_setting(SERVERS_SETTING, &serde_json::to_string(&book)?)
    }

    /// The cached model list under `key` (`models:<provider>` or
    /// `models:openai_compatible:<id>`).
    pub fn model_list(&self, key: &str) -> Result<Option<ModelList>> {
        Ok(self.setting(&format!("{MODEL_LIST_PREFIX}{key}"))?.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn set_model_list(&self, key: &str, l: &ModelList) -> Result<()> {
        self.set_setting(&format!("{MODEL_LIST_PREFIX}{key}"), &serde_json::to_string(l)?)
    }

    /// Forgets the cached list under `key` (e.g. of a removed server).
    pub fn remove_model_list(&self, key: &str) -> Result<()> {
        self.remove_setting(&format!("{MODEL_LIST_PREFIX}{key}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> Server {
        Server { id: 0, name: name.into(), base_url: "http://192.168.1.5:8080".into(), home: true }
    }

    #[test]
    fn servers_add_rename_remove_never_reuse_ids() {
        let store = Store::open_in_memory().unwrap();
        let a = store.save_server(server("A")).unwrap();
        let b = store.save_server(server("B")).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        store.remove_server(2).unwrap();
        let c = store.save_server(server("C")).unwrap();
        assert_eq!(c.id, 3, "a removed id is never reused");
        let renamed = store.save_server(Server { name: "Spark".into(), ..a }).unwrap();
        assert_eq!(renamed.id, 1);
        let all = store.servers().unwrap();
        assert_eq!(all.iter().map(|s| (s.id, s.name.as_str())).collect::<Vec<_>>(), vec![(1, "Spark"), (3, "C")]);
    }

    #[test]
    fn model_list_is_stale_after_a_day() {
        let fetched_at = Timestamp::from_second(1_000_000).unwrap();
        let l = ModelList { fetched_at, models: vec!["m".into()] };
        assert!(!l.is_stale(Timestamp::from_second(1_000_000 + 24 * 3600).unwrap()));
        assert!(l.is_stale(Timestamp::from_second(1_000_000 + 24 * 3600 + 1).unwrap()));
    }

    #[test]
    fn model_lists_round_trip_per_key() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.model_list("models:mistral").unwrap(), None);
        let l = ModelList { fetched_at: Timestamp::from_second(5).unwrap(), models: vec!["a".into(), "b".into()] };
        store.set_model_list("models:openai_compatible:1", &l).unwrap();
        assert_eq!(store.model_list("models:openai_compatible:1").unwrap(), Some(l));
        assert_eq!(store.model_list("models:openai_compatible:2").unwrap(), None);
        store.remove_model_list("models:openai_compatible:1").unwrap();
        assert_eq!(store.model_list("models:openai_compatible:1").unwrap(), None);
    }
}
