use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use keyring::{Entry, Error as KeyringError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const SERVICE: &str = "ai.lanting.client";
const ACCOUNT: &str = "access-token";
const DEFAULT_SERVER_URL: &str = "https://api.lanting.example";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClientConfig {
    #[serde(rename = "serverUrl", skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    #[serde(rename = "serverName", skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(rename = "pluginMarketUrl", skip_serializing_if = "Option::is_none")]
    pub plugin_market_url: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CliState {
    #[serde(default)]
    pub active_space: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LANTING_CONFIG_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    if cfg!(target_os = "macos") {
        return home.join("Library/Application Support/lanting");
    }
    if cfg!(target_os = "windows") {
        return std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("lanting");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("lanting")
}

pub fn client_config_path() -> PathBuf {
    config_dir().join("client.json")
}

pub fn cli_state_path() -> PathBuf {
    config_dir().join("cli.json")
}

pub fn token_fallback_path() -> PathBuf {
    config_dir().join("cli-token")
}

fn write_private(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("write {}", path.display()))?;
        file.write_all(contents.as_bytes())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, contents).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }
}

pub fn load_client_config() -> ClientConfig {
    let path = client_config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return ClientConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_client_config(config: &ClientConfig) -> Result<()> {
    let raw = serde_json::to_string_pretty(config)?;
    write_private(&client_config_path(), &raw)
}

pub fn load_cli_state() -> CliState {
    let path = cli_state_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return CliState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_cli_state(state: &CliState) -> Result<()> {
    let raw = serde_json::to_string_pretty(state)?;
    write_private(&cli_state_path(), &raw)
}

pub fn normalize_server_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = url::Url::parse(trimmed).map_err(|error| anyhow!("invalid server URL: {error}"))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(anyhow!("server URL must start with http:// or https://"));
    }
    Ok(trimmed.to_owned())
}

pub fn set_server(url: &str, name: Option<&str>) -> Result<ClientConfig> {
    let normalized = normalize_server_url(url)?;
    let mut config = load_client_config();
    config.server_url = Some(normalized.clone());
    config.server_name = Some(
        name.map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                url::Url::parse(&normalized)
                    .ok()
                    .and_then(|parsed| parsed.host_str().map(str::to_owned))
                    .unwrap_or_else(|| normalized.clone())
            }),
    );
    save_client_config(&config)?;
    Ok(config)
}

pub fn resolve_server_url(override_url: Option<&str>) -> String {
    if let Some(value) = override_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return value.trim_end_matches('/').to_owned();
    }
    if let Some(value) = std::env::var("LANTING_SERVER_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        return value.trim_end_matches('/').to_owned();
    }
    if let Some(value) = load_client_config()
        .server_url
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        return value.trim_end_matches('/').to_owned();
    }
    if let Some(value) = std::env::var("LANTING_API_BASE_URL")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        return value.trim_end_matches('/').to_owned();
    }
    DEFAULT_SERVER_URL.to_owned()
}

pub fn resolve_active_space(override_space: Option<&str>) -> Option<String> {
    override_space
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("LANTING_SPACE")
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .or_else(|| load_cli_state().active_space)
}

pub fn set_active_space(space_id: &str) -> Result<CliState> {
    let mut state = load_cli_state();
    state.active_space = Some(space_id.trim().to_owned());
    save_cli_state(&state)?;
    Ok(state)
}

pub fn load_token() -> Option<String> {
    if let Ok(value) = std::env::var("LANTING_TOKEN") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    if let Ok(entry) = Entry::new(SERVICE, ACCOUNT)
        && let Ok(secret) = entry.get_password()
        && !secret.trim().is_empty()
    {
        return Some(secret);
    }
    fs::read_to_string(token_fallback_path())
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn store_token(token: &str) -> Result<()> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("token must not be empty"));
    }
    if let Ok(entry) = Entry::new(SERVICE, ACCOUNT)
        && entry.set_password(trimmed).is_ok()
    {
        let _ = fs::remove_file(token_fallback_path());
        return Ok(());
    }
    write_private(&token_fallback_path(), trimmed)
}

pub fn remove_token() -> Result<()> {
    if let Ok(entry) = Entry::new(SERVICE, ACCOUNT) {
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => {}
            Err(_) => {}
        }
    }
    let path = token_fallback_path();
    if path.exists() {
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    }
    Ok(())
}

pub fn parse_json_arg(raw: &str) -> Result<Value> {
    let trimmed = raw.trim();
    if trimmed == "-" {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input)?;
        return serde_json::from_str(&input).context("stdin is not valid JSON");
    }
    if let Some(path) = trimmed.strip_prefix('@') {
        let contents =
            fs::read_to_string(path).with_context(|| format!("read JSON file {path}"))?;
        return serde_json::from_str(&contents)
            .with_context(|| format!("{path} is not valid JSON"));
    }
    serde_json::from_str(trimmed).context("--data is not valid JSON")
}

pub fn merge_data(base: Value, data: Option<&str>) -> Result<Value> {
    if base.is_null() {
        return match data {
            Some(raw) => parse_json_arg(raw),
            None => Ok(base),
        };
    }
    let Some(base_object) = base.as_object() else {
        return Err(anyhow!("base payload must be a JSON object"));
    };
    let mut merged: serde_json::Map<String, Value> = base_object
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(raw) = data {
        let extra = parse_json_arg(raw)?;
        let Some(extra_object) = extra.as_object() else {
            return Err(anyhow!("--data must be a JSON object"));
        };
        for (key, value) in extra_object {
            merged.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Object(merged))
}

pub fn parse_json_object(raw: Option<&str>) -> Result<Value> {
    match raw {
        Some(value) => {
            let parsed = parse_json_arg(value)?;
            if !parsed.is_object() {
                return Err(anyhow!("--data must be a JSON object"));
            }
            Ok(parsed)
        }
        None => Ok(Value::Object(Default::default())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_data_overrides_base_fields() {
        let merged = merge_data(
            json!({"name": "old", "enabled": true, "description": null}),
            Some(r#"{"name":"new","model":"m"}"#),
        )
        .unwrap();
        assert_eq!(
            merged,
            json!({"name": "new", "enabled": true, "model": "m"})
        );
    }

    #[test]
    fn merge_data_keeps_explicit_nulls_from_data() {
        let merged = merge_data(
            json!({"name": "space", "parent_space_id": null}),
            Some(r#"{"default_model":null}"#),
        )
        .unwrap();
        assert_eq!(merged, json!({"name": "space", "default_model": null}));
    }

    #[test]
    fn server_url_normalization_trims_trailing_slash() {
        assert_eq!(
            normalize_server_url("http://127.0.0.1:8080/").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert!(normalize_server_url("file:///tmp/server").is_err());
    }
}
