//! Model pick lists: fetched from the provider or server, cached for a day,
//! and ordered with the recommended and priced models first.

use std::fmt;

use jiff::Timestamp;
use jiff::civil::Date;
use juttusihti_core::ai_defaults::{Tier, recommended};
use juttusihti_core::pricing::{Billing, Catalog, Provider};
use juttusihti_core::servers::{ModelList, ServerId};

use crate::db::Db;

/// What the app knows about a model's cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTag {
    RecommendedFast,
    RecommendedQuality,
    Priced,
    /// On a server at a home address.
    Free,
    CostUnknown,
}

/// A model in a pick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub tag: ModelTag,
}

impl fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let suffix = match self.tag {
            ModelTag::RecommendedFast => " — recommended (fast)",
            ModelTag::RecommendedQuality => " — recommended (quality)",
            ModelTag::Priced => "",
            ModelTag::Free => " — free (your server)",
            ModelTag::CostUnknown => " — cost unknown",
        };
        write!(f, "{}{suffix}", self.id)
    }
}

/// A pick list and, when it could not be fetched, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub choices: Vec<ModelChoice>,
    pub note: Option<String>,
}

/// The cache key: `models:<provider>`, or `models:openai_compatible:<id>` per server.
pub fn cache_key(provider: Provider, server: Option<ServerId>) -> String {
    let name = serde_json::to_value(provider).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    match (provider, server) {
        (Provider::OpenaiCompatible, Some(id)) => format!("models:{name}:{id}"),
        _ => format!("models:{name}"),
    }
}

/// Recommended first (fast, then quality), then priced or free models, then the rest,
/// each group alphabetically. Catalog and recommended models are included even if the
/// provider did not list them.
pub fn order(
    provider: Provider,
    billing: Billing,
    fetched: Vec<String>,
    catalog: &Catalog,
    day: Date,
) -> Vec<ModelChoice> {
    let fast = recommended(provider, Tier::Fast).map(|r| r.model);
    let quality = recommended(provider, Tier::Quality).map(|r| r.model);
    let mut ids = fetched;
    ids.extend(catalog.models(provider));
    ids.extend(fast.into_iter().chain(quality).map(str::to_string));
    ids.retain(|m| !m.trim().is_empty());
    ids.sort();
    ids.dedup();
    let tag = |id: &str| {
        if Some(id) == fast {
            ModelTag::RecommendedFast
        } else if Some(id) == quality {
            ModelTag::RecommendedQuality
        } else if billing == Billing::OwnServer {
            ModelTag::Free
        } else if catalog.price_for(provider, id, billing, day).is_some() {
            ModelTag::Priced
        } else {
            ModelTag::CostUnknown
        }
    };
    let mut out: Vec<ModelChoice> = ids.into_iter().map(|id| ModelChoice { tag: tag(&id), id }).collect();
    // Stable: alphabetical within each group.
    out.sort_by_key(|c| match c.tag {
        ModelTag::RecommendedFast => 0,
        ModelTag::RecommendedQuality => 1,
        ModelTag::Priced | ModelTag::Free => 2,
        ModelTag::CostUnknown => 3,
    });
    out
}

/// The models to show after a fetch: the fetched ones, else the saved list, else none
/// (`order` adds the catalog's), with the reason the fetch failed.
pub fn settle(fetched: Result<Vec<String>, String>, cached: Option<ModelList>) -> (Vec<String>, Option<String>) {
    match fetched {
        Ok(models) => (models, None),
        Err(reason) => {
            let reason = reason.trim().trim_end_matches('.');
            let (models, which) = match cached {
                Some(c) => (c.models, "saved"),
                None => (Vec::new(), "known"),
            };
            (models, Some(format!("Couldn't fetch the model list: {reason}. Showing {which} models.")))
        }
    }
}

/// The pick list for `provider` (for a self-hosted server, `server`'s list). A saved list
/// under a day old is used unless `force`; a fetched list is saved. Only a missing server
/// or a database failure is an error: a failed fetch falls back with a note.
pub async fn models_for(db: &Db, provider: Provider, server: Option<ServerId>, force: bool) -> Result<Listed, String> {
    let key = cache_key(provider, server);
    let k = key.clone();
    let (cached, servers) =
        db.call(move |s| -> juttusihti_core::Result<_> { Ok((s.model_list(&k)?, s.servers()?)) }).await?;
    let billing = match provider {
        Provider::OpenaiCompatible => match servers.iter().find(|s| Some(s.id) == server) {
            Some(s) if s.home => Billing::OwnServer,
            Some(_) => Billing::ApiKey,
            None => return Err("That server no longer exists.".into()),
        },
        _ => Billing::ApiKey,
    };
    let now = Timestamp::now();
    let fetched = match &cached {
        Some(c) if !force && !c.is_stale(now) => Ok(c.models.clone()),
        _ => {
            let fetched = fetch(db, provider, billing, server).await;
            if let Ok(models) = &fetched {
                let list = ModelList { fetched_at: now, models: models.clone() };
                db.call(move |s| s.set_model_list(&key, &list)).await?;
            }
            fetched
        }
    };
    let (models, note) = settle(fetched, cached);
    let today = jiff::ZonedDateTime::now().date();
    Ok(Listed { choices: order(provider, billing, models, &Catalog::builtin(), today), note })
}

async fn fetch(db: &Db, provider: Provider, billing: Billing, server: Option<ServerId>) -> Result<Vec<String>, String> {
    let client = crate::research::client(provider, billing, server, &db.shared()).await?;
    let models = client.list_models().await.map_err(|e| e.to_string())?;
    Ok(models.into_iter().map(|m| m.id).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> Date {
        "2026-12-19".parse().unwrap()
    }

    fn ids(c: &[ModelChoice]) -> Vec<&str> {
        c.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn order_puts_recommended_then_priced_then_unknown() {
        let catalog = Catalog::builtin();
        let fetched = vec!["zeta-unlisted".into(), "claude-sonnet-5-5".into(), "alpha-unlisted".into()];
        let c = order(Provider::Anthropic, Billing::ApiKey, fetched, &catalog, day());
        assert_eq!(c[0], ModelChoice { id: "claude-haiku-5-5".into(), tag: ModelTag::RecommendedFast });
        assert_eq!(c[1], ModelChoice { id: "claude-sonnet-5-5".into(), tag: ModelTag::RecommendedQuality });
        let priced: Vec<&ModelChoice> = c.iter().filter(|m| m.tag == ModelTag::Priced).collect();
        assert!(!priced.is_empty(), "catalog models are included even if not fetched");
        let first_unknown = c.iter().position(|m| m.tag == ModelTag::CostUnknown).unwrap();
        assert!(c[2..first_unknown].iter().all(|m| m.tag == ModelTag::Priced));
        assert_eq!(ids(&c[first_unknown..]), vec!["alpha-unlisted", "zeta-unlisted"]);
        let mut sorted = ids(&c[2..first_unknown]);
        sorted.sort();
        assert_eq!(ids(&c[2..first_unknown]), sorted, "priced models alphabetically");
        assert_eq!(c[0].to_string(), "claude-haiku-5-5 — recommended (fast)");
        assert_eq!(c[1].to_string(), "claude-sonnet-5-5 — recommended (quality)");
        assert_eq!(c[2].to_string(), c[2].id);
        assert_eq!(c[first_unknown].to_string(), "alpha-unlisted — cost unknown");
    }

    #[test]
    fn server_models_are_free_on_home_and_unknown_on_public() {
        let catalog = Catalog::builtin();
        let fetched = || vec!["qwen3:14b".to_string(), "llama4:8b".to_string()];
        let home = order(Provider::OpenaiCompatible, Billing::OwnServer, fetched(), &catalog, day());
        assert_eq!(ids(&home), vec!["llama4:8b", "qwen3:14b"]);
        assert!(home.iter().all(|m| m.tag == ModelTag::Free));
        assert_eq!(home[0].to_string(), "llama4:8b — free (your server)");
        let public = order(Provider::OpenaiCompatible, Billing::ApiKey, fetched(), &catalog, day());
        assert!(public.iter().all(|m| m.tag == ModelTag::CostUnknown));
        assert_eq!(public[1].to_string(), "qwen3:14b — cost unknown");
    }

    #[test]
    fn fetch_failure_falls_back_to_cache_then_catalog() {
        let saved = ModelList { fetched_at: Timestamp::from_second(5).unwrap(), models: vec!["saved-1".into()] };
        assert_eq!(settle(Ok(vec!["new".into()]), Some(saved.clone())), (vec!["new".to_string()], None));
        let (models, note) = settle(Err("connection refused".into()), Some(saved));
        assert_eq!(models, vec!["saved-1".to_string()]);
        assert_eq!(note.unwrap(), "Couldn't fetch the model list: connection refused. Showing saved models.");
        let (models, note) = settle(Err("No API key for Mistral AI. Add one under AI setup.".into()), None);
        assert!(models.is_empty());
        assert_eq!(
            note.unwrap(),
            "Couldn't fetch the model list: No API key for Mistral AI. Add one under AI setup. Showing known models."
        );
        // With nothing fetched or saved, the catalog's models are shown.
        let c = order(Provider::Mistral, Billing::ApiKey, models, &Catalog::builtin(), day());
        assert_eq!(c[0].tag, ModelTag::RecommendedFast);
        assert!(c.len() >= 2);
    }

    #[test]
    fn cache_keys_follow_the_store_convention() {
        assert_eq!(cache_key(Provider::Mistral, None), "models:mistral");
        assert_eq!(cache_key(Provider::OpenaiCompatible, Some(3)), "models:openai_compatible:3");
    }
}
