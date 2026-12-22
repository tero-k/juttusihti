//! The AI defaults in effect: saved ones, or detected from what is set up
//! (a ChatGPT sign-in first, then any stored API key).

use juttusihti_core::ai_defaults::AiDefaults;
use juttusihti_core::pricing::{Billing, Provider};
use juttusihti_core::servers::{Server, ServerId, ServerRef};

use crate::db::Db;
use crate::{plan, secrets};

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("secret store task panicked")
}

/// Saved defaults; until the user saves any, the provider follows what is
/// connected.
pub async fn defaults(db: &Db) -> Result<AiDefaults, String> {
    let (saved, explicit) = db
        .call(|s| -> juttusihti_core::Result<_> { Ok((s.ai_defaults()?, s.setting("ai_defaults")?.is_some())) })
        .await?;
    if explicit {
        return Ok(saved);
    }
    Ok(detect(saved).await)
}

/// `d` with the provider that is connected: a ChatGPT sign-in first, then any stored API
/// key; unchanged when nothing is.
pub async fn detect(d: AiDefaults) -> AiDefaults {
    if matches!(plan::status().await, Ok(Some(_))) {
        return AiDefaults { provider: Provider::Openai, billing: Billing::ChatGptPlan, ..d };
    }
    let keys = blocking(secrets::status).await;
    let with_key = [Provider::Openai, Provider::Anthropic, Provider::Gemini, Provider::Mistral]
        .into_iter()
        .find(|p| keys.iter().any(|(k, s)| k == p && matches!(s, Ok(true))));
    match with_key {
        Some(provider) => AiDefaults { provider, billing: Billing::ApiKey, ..d },
        None => d,
    }
}

pub async fn save(db: &Db, d: AiDefaults) -> Result<(), String> {
    db.call(move |s| s.set_ai_defaults(&d)).await
}

/// The chosen server with its current name, for a run's record; `None` when `id` is
/// unset or the server has been removed.
pub fn server_ref(id: Option<ServerId>, servers: &[Server]) -> Option<ServerRef> {
    let server = servers.iter().find(|s| Some(s.id) == id)?;
    Some(ServerRef { id: server.id, name: server.name.clone() })
}

/// What a self-hosted server run still needs: a server that exists and a model from it.
pub fn server_readiness(d: &AiDefaults, servers: &[Server]) -> Result<(), String> {
    let Some(server) = servers.iter().find(|s| Some(s.id) == d.server) else {
        return Err("Add a server under AI setup first.".into());
    };
    match d.model() {
        Some(_) => Ok(()),
        None => Err(format!("Pick a model for {} under AI setup.", server.name)),
    }
}

/// Whether the credentials for `d` are in place; the error says what to do.
pub async fn readiness(db: &Db, d: &AiDefaults) -> Result<(), String> {
    let provider = d.provider;
    if provider == Provider::OpenaiCompatible {
        // A server needs no key here: many have none, and the run reads it when it starts.
        let servers = db.call(|s| s.servers()).await?;
        return server_readiness(d, &servers);
    }
    if d.model().is_none() {
        return Err(juttusihti_core::ai_defaults::NO_MODEL.into());
    }
    match d.billing() {
        Billing::ChatGptPlan => match plan::status().await? {
            Some(_) if d.check_on_api_credit() => match blocking(move || secrets::get(provider)).await? {
                Some(_) => Ok(()),
                None => Err("Add an OpenAI API key under AI setup for the clickbait check first.".into()),
            },
            Some(_) => Ok(()),
            None => Err("Sign in with ChatGPT under AI setup first.".into()),
        },
        Billing::ApiKey => match blocking(move || secrets::get(provider)).await? {
            Some(_) => Ok(()),
            None => Err(format!("Add a {provider} API key under AI setup first.")),
        },
        Billing::OwnServer => Err("Add a server under AI setup first.".into()),
    }
}

/// "gpt-6-luna on your ChatGPT plan" / "claude-haiku-5-5 (API key)" /
/// "qwen3:14b on Spark" (`server_name` is the chosen server's name, if it still exists).
pub fn describe(d: &AiDefaults, server_name: Option<&str>) -> String {
    let model = model_text(d);
    match (d.billing(), server_name) {
        (_, Some(name)) if d.provider == Provider::OpenaiCompatible => format!("{model} on {name}"),
        (Billing::ChatGptPlan, _) if d.check_on_api_credit() => {
            format!("{model} on your ChatGPT plan, clickbait check on API credit")
        }
        (Billing::ChatGptPlan, _) => format!("{model} on your ChatGPT plan"),
        (Billing::ApiKey, _) => format!("{} · {model}", d.provider),
        (Billing::OwnServer, _) => format!("{model} on your own server"),
    }
}

/// The model for display: "—" when none is chosen yet.
pub fn model_text(d: &AiDefaults) -> String {
    d.model().unwrap_or_else(|| "—".into())
}

#[cfg(test)]
mod tests {
    use juttusihti_core::ai_defaults::PayWith;
    use juttusihti_core::servers::{Server, ServerRef};

    use super::*;

    #[test]
    fn describe_names_every_way_of_paying() {
        let with = |choice: PayWith| {
            let mut d = AiDefaults::default();
            choice.apply(&mut d.billing, &mut d.clickbait);
            describe(&d, None)
        };
        assert_eq!(with(PayWith::ChatGptPlan), "gpt-6-luna on your ChatGPT plan");
        assert_eq!(with(PayWith::Split), "gpt-6-luna on your ChatGPT plan, clickbait check on API credit");
        assert_eq!(with(PayWith::ApiKey), "OpenAI · gpt-6-luna");
    }

    fn server(id: u32, name: &str) -> Server {
        Server { id, name: name.into(), base_url: "http://192.168.1.50:11434".into(), home: true }
    }

    fn on_server(id: Option<u32>, model: Option<&str>, billing: Billing) -> AiDefaults {
        AiDefaults {
            provider: Provider::OpenaiCompatible,
            server: id,
            model: model.map(str::to_string),
            billing,
            ..Default::default()
        }
    }

    #[test]
    fn describe_names_server() {
        let d = on_server(Some(1), Some("qwen3:14b"), Billing::OwnServer);
        assert_eq!(describe(&d, Some("Spark")), "qwen3:14b on Spark");
        let d = on_server(Some(1), Some("qwen3:14b"), Billing::ApiKey);
        assert_eq!(describe(&d, Some("Rented GPU")), "qwen3:14b on Rented GPU");
        // The server was removed after being chosen.
        assert_eq!(describe(&on_server(Some(1), Some("m"), Billing::OwnServer), None), "m on your own server");
    }

    #[test]
    fn readiness_names_missing_server_and_model() {
        let servers = [server(1, "Spark")];
        let no_server = on_server(None, Some("m"), Billing::OwnServer);
        assert_eq!(server_readiness(&no_server, &servers), Err("Add a server under AI setup first.".into()));
        let removed = on_server(Some(9), Some("m"), Billing::OwnServer);
        assert_eq!(server_readiness(&removed, &servers), Err("Add a server under AI setup first.".into()));
        let no_model = on_server(Some(1), None, Billing::OwnServer);
        assert_eq!(server_readiness(&no_model, &servers), Err("Pick a model for Spark under AI setup.".into()));
        let ready = on_server(Some(1), Some("m"), Billing::OwnServer);
        assert_eq!(server_readiness(&ready, &servers), Ok(()));
    }

    #[test]
    fn server_ref_carries_the_current_name() {
        let servers = [server(1, "Spark"), server(2, "Strix")];
        assert_eq!(server_ref(Some(2), &servers), Some(ServerRef { id: 2, name: "Strix".into() }));
        assert_eq!(server_ref(Some(7), &servers), None);
        assert_eq!(server_ref(None, &servers), None);
    }
}
