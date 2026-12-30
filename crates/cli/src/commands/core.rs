use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use reqwest::Method;
use serde_json::{Map, Value, json};

use super::{Ctx, parse_pairs, push_opt, require_id, split_ids, write_bytes};
use crate::api::normalize_run_event;
use crate::config::{
    cli_state_path, client_config_path, load_cli_state, load_token, merge_data, parse_json_arg,
    parse_json_object, remove_token, resolve_active_space, resolve_server_url, save_cli_state,
    set_active_space, set_server, store_token,
};
use crate::{
    ApiArgs, AuthArgs, AuthCmd, ChatArgs, ConfigArgs, ConfigCmd, MeArgs, MeCmd, RunsArgs, RunsCmd,
    SessionsArgs, SessionsCmd, SpacesArgs, SpacesCmd,
};

pub async fn config(ctx: &Ctx, args: ConfigArgs) -> Result<()> {
    match args.cmd {
        ConfigCmd::Show => {
            let client = crate::config::load_client_config();
            let state = load_cli_state();
            ctx.print(&json!({
                "server_url": resolve_server_url(None),
                "server_name": client.server_name,
                "active_space": resolve_active_space(None),
                "default_model": state.default_model,
                "token_configured": load_token().is_some(),
                "client_config": client_config_path(),
                "cli_state": cli_state_path(),
            }))
        }
        ConfigCmd::SetServer { url, name } => {
            let saved = set_server(&url, name.as_deref())?;
            ctx.print(&serde_json::to_value(saved)?)
        }
        ConfigCmd::UseSpace { space_id } => {
            let state = set_active_space(&space_id)?;
            ctx.print(&serde_json::to_value(state)?)
        }
        ConfigCmd::SetDefaultModel { model } => {
            let mut state = load_cli_state();
            state.default_model = Some(model.trim().to_owned());
            save_cli_state(&state)?;
            ctx.print(&serde_json::to_value(state)?)
        }
    }
}

pub async fn auth(ctx: &Ctx, args: AuthArgs) -> Result<()> {
    match args.cmd {
        AuthCmd::Status => {
            let auth_config = ctx.api.public_get("/auth/config").await?;
            let logged_in = ctx.api.token().is_some();
            let me = if logged_in {
                ctx.api.get("/me", &[]).await.ok()
            } else {
                None
            };
            ctx.print(&json!({
                "auth": auth_config,
                "logged_in": logged_in && me.is_some(),
                "me": me,
                "server_url": ctx.api.base(),
            }))
        }
        AuthCmd::Login {
            email,
            password,
            token,
        } => {
            if let Some(token) = token {
                store_token(&token)?;
                println!("token stored");
                return Ok(());
            }
            let email = email.ok_or_else(|| anyhow!("--email is required for password login"))?;
            let password =
                password.ok_or_else(|| anyhow!("--password or LANTING_PASSWORD is required"))?;
            let result = ctx
                .api
                .public_post(
                    "/auth/password/login",
                    json!({"email": email, "password": password}),
                )
                .await?;
            let access_token = require_id(&result, "access_token")?;
            store_token(&access_token)?;
            let mut view = result.clone();
            if let Some(object) = view.as_object_mut() {
                object.remove("access_token");
            }
            ctx.print(&view)
        }
        AuthCmd::Logout => {
            remove_token()?;
            println!("logged out");
            Ok(())
        }
        AuthCmd::ChangePassword { current, new } => {
            let result = ctx
                .api
                .post(
                    "/auth/password/change",
                    json!({"current_password": current, "new_password": new}),
                )
                .await?;
            ctx.print(&result)
        }
        AuthCmd::Setup {
            name,
            description,
            default_model,
            data,
        } => {
            let body = merge_data(
                json!({
                    "workspace_name": name,
                    "description": description,
                    "default_model": default_model,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/auth/setup", body).await?)
        }
    }
}

pub async fn me(ctx: &Ctx, args: MeArgs) -> Result<()> {
    match args.cmd {
        MeCmd::Show => ctx.print(&ctx.api.get("/me", &[]).await?),
        MeCmd::Update { display_name, data } => {
            let body = merge_data(json!({"display_name": display_name}), data.as_deref())?;
            ctx.print(&ctx.api.patch("/me", body).await?)
        }
        MeCmd::Export => ctx.print(&ctx.api.get("/me/export", &[]).await?),
        MeCmd::Delete { yes } => {
            if !yes {
                return Err(anyhow!("refusing to delete account without --yes"));
            }
            ctx.api.delete("/me").await?;
            println!("account deleted");
            Ok(())
        }
        MeCmd::BuilderShow => ctx.print(&ctx.api.get("/me/builder-profile", &[]).await?),
        MeCmd::BuilderSet {
            name,
            website,
            data,
        } => {
            let body = merge_data(
                json!({"display_name": name, "website_url": website}),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.put("/me/builder-profile", body).await?)
        }
        MeCmd::BuilderVerify => ctx.print(&ctx.api.post_empty("/me/builder-profile/verify").await?),
        MeCmd::PublicShow => ctx.print(&ctx.api.get("/me/public-profile", &[]).await?),
        MeCmd::PublicSet {
            slug,
            bio,
            public,
            data,
        } => {
            let body = merge_data(
                json!({"slug": slug, "bio": bio, "is_public": public}),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.put("/me/public-profile", body).await?)
        }
        MeCmd::PublicAddSite { site_id } => ctx.print(
            &ctx.api
                .put(&format!("/me/public-profile/sites/{site_id}"), json!({}))
                .await?,
        ),
        MeCmd::PublicRemoveSite { site_id } => ctx.print(
            &ctx.api
                .delete(&format!("/me/public-profile/sites/{site_id}"))
                .await?,
        ),
        MeCmd::PinStatus => ctx.print(&ctx.api.get("/me/locked-chat-pin", &[]).await?),
        MeCmd::PinSet { pin, current_pin } => {
            let body = merge_data(json!({"pin": pin, "current_pin": current_pin}), None)?;
            ctx.print(&ctx.api.put("/me/locked-chat-pin", body).await?)
        }
        MeCmd::PinClear { pin } => {
            let result = ctx
                .api
                .request(
                    Method::DELETE,
                    "/me/locked-chat-pin",
                    &[],
                    Some(json!({"pin": pin})),
                )
                .await?;
            ctx.print(&result)
        }
        MeCmd::Unlock { pin } => ctx.print(
            &ctx.api
                .post("/me/locked-chat/unlock", json!({"pin": pin}))
                .await?,
        ),
    }
}

pub async fn spaces(ctx: &Ctx, args: SpacesArgs) -> Result<()> {
    match args.cmd {
        SpacesCmd::List => ctx.print(&ctx.api.get("/spaces", &[]).await?),
        SpacesCmd::Create {
            name,
            description,
            parent,
            no_inherit,
            default_model,
            instructions,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "description": description,
                    "parent_space_id": parent,
                    "inherit_from_parent": !no_inherit,
                    "default_model": default_model,
                    "workspace_instructions": instructions,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/spaces", body).await?)
        }
        SpacesCmd::Update { id, name, data } => {
            let body = merge_data(json!({"name": name}), data.as_deref())?;
            ctx.print(&ctx.api.patch(&format!("/spaces/{id}"), body).await?)
        }
        SpacesCmd::Delete { id } => {
            ctx.api.delete(&format!("/spaces/{id}")).await?;
            println!("space deleted");
            Ok(())
        }
        SpacesCmd::Use { id } => {
            let state = set_active_space(&id)?;
            ctx.print(&serde_json::to_value(state)?)
        }
    }
}

pub async fn sessions(ctx: &Ctx, args: SessionsArgs) -> Result<()> {
    match args.cmd {
        SessionsCmd::List {
            project,
            archived,
            limit,
            offset,
        } => {
            let mut query = Vec::new();
            push_opt(&mut query, "project_id", project);
            push_opt(&mut query, "archived", archived);
            push_opt(&mut query, "limit", limit);
            push_opt(&mut query, "offset", offset);
            ctx.print(&ctx.api.get("/sessions", &query).await?)
        }
        SessionsCmd::Create {
            title,
            project,
            temporary,
            group_chat,
            participants,
            data,
        } => {
            let body = merge_data(
                json!({
                    "title": title,
                    "project_id": project,
                    "temporary": temporary,
                    "group_chat": group_chat,
                    "participant_user_ids": split_ids(participants.as_deref()),
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/sessions", body).await?)
        }
        SessionsCmd::Search {
            query: text,
            project,
            limit,
            offset,
        } => {
            let mut query = vec![("q", text)];
            push_opt(&mut query, "project_id", project);
            push_opt(&mut query, "limit", limit);
            push_opt(&mut query, "offset", offset);
            ctx.print(&ctx.api.get("/sessions/search", &query).await?)
        }
        SessionsCmd::Messages { id, limit, before } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit);
            push_opt(&mut query, "before", before);
            ctx.print(
                &ctx.api
                    .get(&format!("/sessions/{id}/messages"), &query)
                    .await?,
            )
        }
        SessionsCmd::Rename { id, title } => ctx.print(
            &ctx.api
                .patch(&format!("/sessions/{id}"), json!({"title": title}))
                .await?,
        ),
        SessionsCmd::Pin { id, off } => ctx.print(
            &ctx.api
                .patch(&format!("/sessions/{id}"), json!({"pinned": !off}))
                .await?,
        ),
        SessionsCmd::Archive { id, off } => ctx.print(
            &ctx.api
                .patch(&format!("/sessions/{id}"), json!({"archived": !off}))
                .await?,
        ),
        SessionsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/sessions/{id}"), body).await?)
        }
        SessionsCmd::Delete { id } => {
            ctx.api.delete(&format!("/sessions/{id}")).await?;
            println!("session deleted");
            Ok(())
        }
        SessionsCmd::Bulk {
            action,
            ids,
            all,
            project,
            target_project,
            confirm,
        } => {
            let body = merge_data(
                json!({
                    "action": action,
                    "session_ids": split_ids(ids.as_deref()),
                    "all": all,
                    "project_id": project,
                    "target_project_id": target_project,
                    "confirm": confirm,
                }),
                None,
            )?;
            ctx.print(&ctx.api.post("/sessions/bulk", body).await?)
        }
        SessionsCmd::Export { id, format, output } => {
            let text = ctx
                .api
                .get_text(&format!("/sessions/{id}/export"), &[("format", format)])
                .await?;
            ctx.print_text(&text, output.as_deref())
        }
        SessionsCmd::Share { id, expires } => {
            let body = merge_data(json!({"expires_in_hours": expires}), None)?;
            ctx.print(
                &ctx.api
                    .post(&format!("/sessions/{id}/shares"), body)
                    .await?,
            )
        }
        SessionsCmd::Shares { id } => {
            ctx.print(&ctx.api.get(&format!("/sessions/{id}/shares"), &[]).await?)
        }
        SessionsCmd::RevokeShare { share_id } => {
            ctx.print(&ctx.api.delete(&format!("/shares/{share_id}")).await?)
        }
        SessionsCmd::Fork { token } => {
            ctx.print(&ctx.api.post_empty(&format!("/shares/{token}/fork")).await?)
        }
        SessionsCmd::DraftGet { id } => {
            ctx.print(&ctx.api.get(&format!("/sessions/{id}/draft"), &[]).await?)
        }
        SessionsCmd::DraftSet { id, text } => ctx.print(
            &ctx.api
                .put(&format!("/sessions/{id}/draft"), json!({"text": text}))
                .await?,
        ),
        SessionsCmd::Lock { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/sessions/{id}/lock")).await?)
        }
        SessionsCmd::Unlock { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/sessions/{id}/unlock"))
                .await?,
        ),
        SessionsCmd::Feedback { id } => ctx.print(
            &ctx.api
                .get(&format!("/sessions/{id}/feedback"), &[])
                .await?,
        ),
        SessionsCmd::SetFeedback {
            message_id,
            rating,
            reason,
        } => {
            let rating = match rating.as_str() {
                "up" => json!("up"),
                "down" => json!("down"),
                "clear" | "null" | "none" => Value::Null,
                other => return Err(anyhow!("rating must be up, down or clear: {other}")),
            };
            ctx.print(
                &ctx.api
                    .put(
                        &format!("/messages/{message_id}/feedback"),
                        json!({"rating": rating, "reason": reason.unwrap_or_default()}),
                    )
                    .await?,
            )
        }
        SessionsCmd::Family { id } => {
            ctx.print(&ctx.api.get(&format!("/sessions/{id}/family"), &[]).await?)
        }
        SessionsCmd::Participants { id } => ctx.print(
            &ctx.api
                .get(&format!("/sessions/{id}/participants"), &[])
                .await?,
        ),
        SessionsCmd::AddParticipants { id, user_ids } => ctx.print(
            &ctx.api
                .post(
                    &format!("/sessions/{id}/participants"),
                    json!({"user_ids": split_ids(Some(&user_ids))}),
                )
                .await?,
        ),
        SessionsCmd::RemoveParticipant { id, user_id } => {
            ctx.api
                .delete(&format!("/sessions/{id}/participants/{user_id}"))
                .await?;
            println!("participant removed");
            Ok(())
        }
        SessionsCmd::Reads { id } => {
            ctx.print(&ctx.api.get(&format!("/sessions/{id}/reads"), &[]).await?)
        }
        SessionsCmd::MarkRead { id, message_id } => ctx.print(
            &ctx.api
                .post(
                    &format!("/sessions/{id}/reads"),
                    json!({"message_id": message_id}),
                )
                .await?,
        ),
    }
}

pub(crate) fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "rs" => "text/x-rust",
        "ts" | "tsx" => "text/typescript",
        "js" | "jsx" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn build_attachments(paths: &[std::path::PathBuf]) -> Result<Vec<Value>> {
    let mut attachments = Vec::new();
    for path in paths {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("attachment")
            .to_owned();
        let mime = mime_for_path(path);
        if mime.starts_with("text/") || mime == "application/json" || mime == "application/yaml" {
            let text = String::from_utf8(bytes)
                .with_context(|| format!("{} is not valid UTF-8", path.display()))?;
            attachments.push(json!({"type": "text", "name": name, "mime": mime, "text": text}));
        } else if mime.starts_with("image/") {
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            attachments.push(json!({
                "type": "image",
                "name": name,
                "mime": mime,
                "url": format!("data:{mime};base64,{encoded}"),
            }));
        } else {
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            attachments.push(json!({
                "type": "document",
                "name": name,
                "mime": mime,
                "data_base64": encoded,
            }));
        }
    }
    Ok(attachments)
}

pub async fn chat(ctx: &Ctx, args: ChatArgs) -> Result<()> {
    let session_id = if let Some(id) = args.session {
        id
    } else {
        let title = args
            .title
            .unwrap_or_else(|| args.message.chars().take(40).collect::<String>());
        let created = ctx
            .api
            .post(
                "/sessions",
                json!({"title": title, "project_id": args.project}),
            )
            .await?;
        require_id(&created, "id")?
    };
    let mut body = Map::new();
    body.insert(
        "input".to_owned(),
        json!({"type": "text", "text": args.message}),
    );
    if let Some(model) = args.model.or_else(|| load_cli_state().default_model) {
        body.insert("model".to_owned(), json!(model));
    }
    if let Some(agent) = args.agent {
        body.insert("agent_id".to_owned(), json!(agent));
    }
    if let Some(reasoning) = args.reasoning {
        body.insert("reasoning_effort".to_owned(), json!(reasoning));
    }
    if args.permission != "request" {
        body.insert("permission_mode".to_owned(), json!(args.permission));
    }
    if let Some(mode) = args.mode {
        body.insert("mode".to_owned(), json!(mode));
    }
    if let Some(max_steps) = args.max_steps {
        body.insert("max_steps".to_owned(), json!(max_steps));
    }
    if !args.attachments.is_empty() {
        body.insert(
            "attachments".to_owned(),
            Value::Array(build_attachments(&args.attachments)?),
        );
    }
    if !args.knowledge.is_empty() {
        body.insert(
            "knowledge_collection_ids".to_owned(),
            Value::Array(args.knowledge.iter().cloned().map(Value::String).collect()),
        );
    }
    if !args.mcp_accounts.is_empty() {
        let mut selections = Vec::new();
        for raw in &args.mcp_accounts {
            let (server_id, connection_id) = raw
                .split_once(':')
                .ok_or_else(|| anyhow!("--mcp-account must be SERVER_ID:CONNECTION_ID"))?;
            selections.push(json!({
                "server_id": server_id.trim(),
                "connection_id": connection_id.trim(),
            }));
        }
        body.insert("mcp_accounts".to_owned(), Value::Array(selections));
    }
    let run = ctx
        .api
        .post(&format!("/sessions/{session_id}/runs"), Value::Object(body))
        .await?;
    let run_id = require_id(&run, "id")?;
    if args.no_stream {
        return ctx.print(&json!({"session_id": session_id, "run": run}));
    }
    eprintln!("session {session_id} · run {run_id}");
    stream_run(ctx, &run_id, args.events, args.approve).await
}

async fn stream_run(ctx: &Ctx, run_id: &str, print_events: bool, auto_approve: bool) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let approver = if auto_approve {
        let api = ctx.api.clone();
        let run_id = run_id.to_owned();
        let stop = stop.clone();
        Some(tokio::spawn(async move {
            let mut approved: HashSet<String> = HashSet::new();
            while !stop.load(Ordering::Relaxed) {
                if let Ok(Value::Array(approvals)) =
                    api.get(&format!("/runs/{run_id}/approvals"), &[]).await
                {
                    for approval in approvals {
                        let id = approval.get("id").and_then(Value::as_str).unwrap_or("");
                        let status = approval.get("status").and_then(Value::as_str).unwrap_or("");
                        if !id.is_empty() && status == "pending" && approved.insert(id.to_owned()) {
                            let name = approval
                                .get("tool_name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool");
                            eprintln!("✅ 自动批准工具调用 {name} ({id})");
                            let _ = api
                                .post(&format!("/approvals/{id}"), json!({"decision": "approved"}))
                                .await;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }))
    } else {
        None
    };

    let mut printed_text = false;
    let mut reasoning_open = false;
    let mut run_error: Option<String> = None;
    let result = ctx
        .api
        .stream_events(
            &format!("/runs/{run_id}/events"),
            &[("from_seq", "0".to_owned())],
            |raw| {
                let event = normalize_run_event(&raw);
                if print_events {
                    println!("{}", serde_json::to_string(&event.value)?);
                    return Ok(());
                }
                match event.kind.as_str() {
                    "message.delta" => {
                        if let Some(text) = event.text() {
                            print!("{text}");
                            let _ = std::io::stdout().flush();
                            printed_text = true;
                        }
                    }
                    "reasoning.delta" => {
                        if !reasoning_open {
                            eprintln!("🧠 思考中…");
                            reasoning_open = true;
                        }
                    }
                    "tool.call" => {
                        if reasoning_open {
                            eprintln!("✅ 思考完成");
                            reasoning_open = false;
                        }
                        let name = event.string("name").unwrap_or("tool");
                        let id = event.string("id").unwrap_or("");
                        eprintln!("🔧 调用工具 {name} ({id})");
                    }
                    "tool.result" => {
                        let id = event.string("id").unwrap_or("");
                        if event.bool("is_error").unwrap_or(false) {
                            eprintln!("⚠️ 工具调用失败 ({id})");
                        } else {
                            eprintln!("✅ 工具调用完成 ({id})");
                        }
                    }
                    "subrun.started" => {
                        eprintln!("🤖 子任务启动 {}", event.string("run_id").unwrap_or(""));
                    }
                    "subrun.finished" => {
                        eprintln!("✅ 子任务完成 {}", event.string("run_id").unwrap_or(""));
                    }
                    "run.completed" => {
                        if printed_text {
                            println!();
                            printed_text = false;
                        }
                        if reasoning_open {
                            eprintln!("✅ 思考完成");
                            reasoning_open = false;
                        }
                        eprintln!("✅ 回复完成");
                    }
                    "run.error" => {
                        if printed_text {
                            println!();
                            printed_text = false;
                        }
                        let message = event
                            .string("message")
                            .or_else(|| event.string("code"))
                            .unwrap_or("run failed");
                        eprintln!("⚠️ 运行失败: {message}");
                        run_error = Some(message.to_owned());
                    }
                    _ => {}
                }
                Ok(())
            },
        )
        .await;

    stop.store(true, Ordering::Relaxed);
    if let Some(handle) = approver {
        handle.abort();
    }
    if printed_text {
        println!();
    }
    result?;
    if let Some(error) = run_error {
        return Err(anyhow!(error));
    }
    Ok(())
}

pub async fn runs(ctx: &Ctx, args: RunsArgs) -> Result<()> {
    match args.cmd {
        RunsCmd::Cancel { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/runs/{id}/cancel")).await?)
        }
        RunsCmd::Events {
            id,
            from_seq,
            verbose,
        } => {
            let mut query = Vec::new();
            push_opt(&mut query, "from_seq", from_seq);
            ctx.api
                .stream_events(&format!("/runs/{id}/events"), &query, |raw| {
                    let event = normalize_run_event(&raw);
                    if verbose {
                        println!("{}", serde_json::to_string_pretty(&event.value)?);
                    } else {
                        println!("{} {}", event.kind, serde_json::to_string(&event.value)?);
                    }
                    Ok(())
                })
                .await
        }
        RunsCmd::Tree { id } => ctx.print(&ctx.api.get(&format!("/runs/{id}/tree"), &[]).await?),
        RunsCmd::Approvals { id } => {
            ctx.print(&ctx.api.get(&format!("/runs/{id}/approvals"), &[]).await?)
        }
        RunsCmd::Approve { id } => ctx.print(
            &ctx.api
                .post(&format!("/approvals/{id}"), json!({"decision": "approved"}))
                .await?,
        ),
        RunsCmd::Deny { id } => ctx.print(
            &ctx.api
                .post(&format!("/approvals/{id}"), json!({"decision": "denied"}))
                .await?,
        ),
    }
}

pub async fn raw_api(ctx: &Ctx, args: ApiArgs) -> Result<()> {
    if !args.path.starts_with('/') {
        return Err(anyhow!("API path must start with /"));
    }
    let method = match args.method.to_ascii_uppercase().as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PUT" => Method::PUT,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        other => return Err(anyhow!("unsupported method {other}")),
    };
    let pairs = args
        .query
        .iter()
        .flat_map(|item| parse_pairs(item))
        .collect::<Vec<_>>();
    let query = pairs
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect::<Vec<_>>();
    let body = args.data.as_deref().map(parse_json_arg).transpose()?;
    if args.text {
        let text = ctx
            .api
            .request_text(method, &args.path, &query, body)
            .await?;
        return ctx.print_text(&text, args.output.as_deref());
    }
    if args.output.is_some() {
        let bytes = ctx.api.request_bytes(method, &args.path, &query).await?;
        if let Some(output) = args.output.as_deref() {
            write_bytes(output, &bytes)?;
            eprintln!("wrote {}", output.display());
        }
        return Ok(());
    }
    let value = ctx.api.request(method, &args.path, &query, body).await?;
    ctx.print(&value)
}
