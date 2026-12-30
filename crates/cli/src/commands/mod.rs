mod admin;
mod core;
mod resources;

use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use crate::api::Api;
use crate::config::{load_token, resolve_active_space, resolve_server_url, store_token};
use crate::{Cli, Command};

#[derive(Clone)]
pub struct Ctx {
    pub api: Api,
    pub compact: bool,
}

impl Ctx {
    pub fn print(&self, value: &Value) -> Result<()> {
        if self.compact {
            println!("{}", serde_json::to_string(value)?);
        } else {
            println!("{}", serde_json::to_string_pretty(value)?);
        }
        Ok(())
    }

    pub fn print_text(&self, text: &str, output: Option<&Path>) -> Result<()> {
        if let Some(path) = output {
            fs::write(path, text).with_context(|| format!("write {}", path.display()))?;
            eprintln!("wrote {}", path.display());
        } else {
            print!("{text}");
            if !text.ends_with('\n') {
                println!();
            }
        }
        Ok(())
    }
}

pub async fn run(cli: Cli) -> Result<()> {
    let token = cli.token.clone().or_else(load_token);
    if let Command::Auth(args) = &cli.command
        && let crate::AuthCmd::Login {
            token: Some(token), ..
        } = &args.cmd
    {
        store_token(token)?;
        println!("token stored");
        return Ok(());
    }
    let server = resolve_server_url(cli.server.as_deref());
    let space = resolve_active_space(cli.space.as_deref());
    let ctx = Ctx {
        api: Api::new(server, token, space),
        compact: cli.compact,
    };
    match cli.command {
        Command::Config(args) => core::config(&ctx, args).await,
        Command::Auth(args) => core::auth(&ctx, args).await,
        Command::Me(args) => core::me(&ctx, args).await,
        Command::Spaces(args) => core::spaces(&ctx, args).await,
        Command::Sessions(args) => core::sessions(&ctx, args).await,
        Command::Chat(args) => core::chat(&ctx, args).await,
        Command::Runs(args) => core::runs(&ctx, args).await,
        Command::Api(args) => core::raw_api(&ctx, args).await,
        Command::Models(args) => resources::models(&ctx, args).await,
        Command::Projects(args) => resources::projects(&ctx, args).await,
        Command::Agents(args) => resources::agents(&ctx, args).await,
        Command::Knowledge(args) => resources::knowledge(&ctx, args).await,
        Command::Files(args) => resources::files(&ctx, args).await,
        Command::Media(args) => resources::media(&ctx, args).await,
        Command::Memories(args) => resources::memories(&ctx, args).await,
        Command::Tasks(args) => resources::tasks(&ctx, args).await,
        Command::Connectors(args) => resources::connectors(&ctx, args).await,
        Command::Artifacts(args) => resources::artifacts(&ctx, args).await,
        Command::Sites(args) => resources::sites(&ctx, args).await,
        Command::Prompts(args) => resources::prompts(&ctx, args).await,
        Command::Search(args) => resources::search(&ctx, args).await,
        Command::Usage(args) => resources::usage(&ctx, args).await,
        Command::Notifications(args) => resources::notifications(&ctx, args).await,
        Command::Activity(args) => resources::activity(&ctx, args).await,
        Command::Pulse(args) => resources::pulse(&ctx, args).await,
        Command::Imports(args) => resources::imports(&ctx, args).await,
        Command::Mcp(args) => admin::mcp(&ctx, args).await,
        Command::Skills(args) => admin::skills(&ctx, args).await,
        Command::Plugins(args) => admin::plugins(&ctx, args).await,
        Command::Hooks(args) => admin::hooks(&ctx, args).await,
        Command::Integrations(args) => admin::integrations(&ctx, args).await,
        Command::Credentials(args) => admin::credentials(&ctx, args).await,
        Command::ApiKeys(args) => admin::api_keys(&ctx, args).await,
        Command::ServiceAccounts(args) => admin::service_accounts(&ctx, args).await,
        Command::Computers(args) => admin::computers(&ctx, args).await,
        Command::Environments(args) => admin::environments(&ctx, args).await,
        Command::Secrets(args) => admin::secrets(&ctx, args).await,
        Command::Workspace(args) => admin::workspace(&ctx, args).await,
    }
}

pub fn push_opt<T: ToString>(
    query: &mut Vec<(&'static str, String)>,
    key: &'static str,
    value: Option<T>,
) {
    if let Some(value) = value {
        let text = value.to_string();
        if !text.is_empty() {
            query.push((key, text));
        }
    }
}

pub fn split_ids(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or_default()
        .split(|ch: char| ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn parse_pairs(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|item| item.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

pub fn require_id(value: &Value, field: &str) -> Result<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("response is missing {field}"))
}

pub fn read_text_file(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("read {}", path.display()))
}

pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::File::create(path).with_context(|| format!("write {}", path.display()))?;
    file.write_all(bytes)?;
    Ok(())
}
