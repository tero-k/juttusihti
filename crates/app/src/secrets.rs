//! Provider credentials in the operating system's secret store (Windows
//! Credential Manager, Secret Service on GNOME/KDE, macOS Keychain).
//! Credentials are never written to the database or settings.

use std::sync::Mutex;

use juttusihti_ai::chatgpt::Registration;
use juttusihti_core::pricing::Provider;
use juttusihti_core::servers::ServerId;

const SERVICE: &str = "fi.juttusihti.Juttusihti";
/// Rotating refresh token of the ChatGPT sign-in. Access tokens are only
/// kept in memory.
const CHATGPT_TOKEN: &str = "openai-chatgpt-refresh-token";
/// Issued client id, host id and account of the ChatGPT sign-in (not
/// secret, but kept with the token it belongs to).
const CHATGPT_REGISTRATION: &str = "openai-chatgpt-registration";

/// Optional key for the Google Fact Check Tools API.
const GOOGLE_FACTCHECK: &str = "google-factcheck-api-key";

/// The stored account of a provider's key. A self-hosted server has no provider-wide key:
/// each server's key is kept under [`server_account`].
fn account(p: Provider) -> Option<&'static str> {
    match p {
        Provider::Anthropic => Some("anthropic-api-key"),
        Provider::Openai => Some("openai-api-key"),
        Provider::Gemini => Some("gemini-api-key"),
        Provider::Mistral => Some("mistral-api-key"),
        Provider::OpenaiCompatible => None,
    }
}

fn server_account(id: ServerId) -> String {
    format!("openai-compatible-api-key-{id}")
}

fn account_of(p: Provider) -> Result<&'static str, String> {
    account(p).ok_or_else(|| "A self-hosted server's key is stored with the server.".to_string())
}

/// Sets up the platform's secret store on first use, and again on every use after a failure,
/// so a Secret Service that was not running yet is found once it is.
fn ensure_store() -> Result<(), String> {
    static SETUP: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SETUP.lock().unwrap_or_else(|e| e.into_inner());
    if keyring_core::get_default_store().is_some() {
        return Ok(());
    }
    #[cfg(windows)]
    let store = windows_native_keyring_store::Store::new().map_err(|e| e.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    let store = zbus_secret_service_keyring_store::Store::new().map_err(|e| e.to_string())?;
    #[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
    return Err("no secret store on this platform".into());
    #[cfg(any(windows, all(unix, not(target_os = "macos"))))]
    {
        keyring_core::set_default_store(store);
        Ok(())
    }
}

fn entry(account: &str) -> Result<keyring_core::Entry, String> {
    ensure_store()
        .and_then(|()| keyring_core::Entry::new(SERVICE, account).map_err(|e| e.to_string()))
        .map_err(|e| format!("secret store unavailable: {e}"))
}

fn read(account: &str, what: &str) -> Result<Option<String>, String> {
    match entry(account)?.get_password() {
        Ok(k) => Ok(Some(k)),
        Err(keyring_core::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("could not read the {what}: {e}")),
    }
}

fn remove(account: &str, what: &str) -> Result<(), String> {
    match entry(account)?.delete_credential() {
        Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("could not remove the {what}: {e}")),
    }
}

pub fn get(p: Provider) -> Result<Option<String>, String> {
    read(account_of(p)?, "API key")
}

/// The trimmed key, or an error when it cannot be a key.
fn checked(key: &str) -> Result<&str, String> {
    let key = key.trim();
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_whitespace) {
        return Err("That does not look like an API key.".into());
    }
    Ok(key)
}

pub fn set(p: Provider, key: &str) -> Result<(), String> {
    entry(account_of(p)?)?.set_password(checked(key)?).map_err(|e| format!("could not store the API key: {e}"))
}

/// The key of a self-hosted server, if it has one (many need none).
pub fn get_server_key(id: ServerId) -> Result<Option<String>, String> {
    read(&server_account(id), "server key")
}

pub fn set_server_key(id: ServerId, key: &str) -> Result<(), String> {
    entry(&server_account(id))?.set_password(checked(key)?).map_err(|e| format!("could not store the server key: {e}"))
}

pub fn delete_server_key(id: ServerId) -> Result<(), String> {
    remove(&server_account(id), "server key")
}

pub fn google_factcheck_key() -> Result<Option<String>, String> {
    read(GOOGLE_FACTCHECK, "Google Fact Check key")
}

pub fn set_google_factcheck_key(key: &str) -> Result<(), String> {
    entry(GOOGLE_FACTCHECK)?
        .set_password(checked(key)?)
        .map_err(|e| format!("could not store the Google Fact Check key: {e}"))
}

pub fn delete_google_factcheck_key() -> Result<(), String> {
    remove(GOOGLE_FACTCHECK, "Google Fact Check key")
}

pub fn delete(p: Provider) -> Result<(), String> {
    remove(account_of(p)?, "API key")
}

/// The providers whose key is one account in the secret store (servers keep one key each).
fn keyed_providers() -> impl Iterator<Item = Provider> {
    Provider::ALL.iter().copied().filter(|p| account(*p).is_some())
}

/// Which providers have a stored key.
pub fn status() -> Vec<(Provider, Result<bool, String>)> {
    keyed_providers().map(|p| (p, get(p).map(|k| k.is_some()))).collect()
}

pub fn chatgpt_registration() -> Result<Option<Registration>, String> {
    read(CHATGPT_REGISTRATION, "ChatGPT sign-in")?
        .map(|s| serde_json::from_str(&s).map_err(|e| format!("stored ChatGPT sign-in is invalid: {e}")))
        .transpose()
}

pub fn set_chatgpt_registration(r: &Registration) -> Result<(), String> {
    let json = serde_json::to_string(r).map_err(|e| e.to_string())?;
    entry(CHATGPT_REGISTRATION)?.set_password(&json).map_err(|e| format!("could not store the ChatGPT sign-in: {e}"))
}

pub fn chatgpt_refresh_token() -> Result<Option<String>, String> {
    read(CHATGPT_TOKEN, "ChatGPT sign-in")
}

/// Saves (`Some`) or removes (`None`) the ChatGPT refresh token.
pub fn set_chatgpt_refresh_token(token: Option<&str>) -> Result<(), String> {
    match token {
        Some(t) => {
            entry(CHATGPT_TOKEN)?.set_password(t).map_err(|e| format!("could not store the ChatGPT sign-in: {e}"))
        }
        None => remove(CHATGPT_TOKEN, "ChatGPT sign-in"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_accounts_are_per_id() {
        assert_eq!(server_account(3), "openai-compatible-api-key-3");
        assert_ne!(server_account(3), server_account(4));
        assert_eq!(account(Provider::Mistral), Some("mistral-api-key"));
        assert_eq!(account(Provider::OpenaiCompatible), None, "a server's key belongs to the server");
    }

    #[test]
    fn status_leaves_out_servers() {
        // Pure: the account selection only, never the real secret store.
        let keyed: Vec<_> = keyed_providers().collect();
        assert!(!keyed.contains(&Provider::OpenaiCompatible));
        assert!(keyed.contains(&Provider::Mistral));
    }
}
