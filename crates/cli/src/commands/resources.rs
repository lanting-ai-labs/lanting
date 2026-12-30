use std::fs;

use anyhow::{Context, Result, anyhow};
use serde_json::json;

use super::core::mime_for_path;
use super::{Ctx, push_opt, read_text_file, split_ids, write_bytes};
use crate::config::{merge_data, parse_json_arg, parse_json_object};
use crate::{
    ActivityArgs, ActivityCmd, AgentsArgs, AgentsCmd, ArtifactsArgs, ArtifactsCmd, FilesArgs,
    FilesCmd, ImportsArgs, ImportsCmd, KnowledgeArgs, KnowledgeCmd, MediaArgs, MediaCmd,
    MemoriesArgs, MemoriesCmd, ModelsArgs, ModelsCmd, NotificationsArgs, NotificationsCmd,
    ProjectsArgs, ProjectsCmd, PromptsArgs, PromptsCmd, PulseArgs, PulseCmd, SearchArgs, SearchCmd,
    SitesArgs, SitesCmd, TasksArgs, TasksCmd, UsageArgs, UsageCmd,
};
use crate::{ConnectorsArgs, ConnectorsCmd};

pub async fn models(ctx: &Ctx, args: ModelsArgs) -> Result<()> {
    match args.cmd {
        ModelsCmd::List { all } => {
            let mut query = Vec::new();
            if all {
                query.push(("all", "true".to_owned()));
            }
            ctx.print(&ctx.api.get("/models", &query).await?)
        }
        ModelsCmd::Providers => ctx.print(&ctx.api.get("/providers", &[]).await?),
        ModelsCmd::Configs { scope } => {
            let mut query = Vec::new();
            push_opt(&mut query, "scope", scope);
            ctx.print(&ctx.api.get("/model-configs", &query).await?)
        }
        ModelsCmd::ConfigCreate {
            scope,
            name,
            base_url,
            token,
            data,
        } => {
            let body = merge_data(
                json!({
                    "scope": scope,
                    "name": name,
                    "base_url": base_url,
                    "token": token,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/model-configs", body).await?)
        }
        ModelsCmd::ConfigUpdate { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/model-configs/{id}"), body).await?)
        }
        ModelsCmd::ConfigDelete { id } => {
            ctx.api.delete(&format!("/model-configs/{id}")).await?;
            println!("model configuration deleted");
            Ok(())
        }
        ModelsCmd::Fetch {
            base_url,
            token,
            config_id,
        } => {
            let body = merge_data(
                json!({"base_url": base_url, "token": token, "config_id": config_id}),
                None,
            )?;
            ctx.print(&ctx.api.post("/model-configs/fetch-models", body).await?)
        }
    }
}

pub async fn connectors(ctx: &Ctx, args: ConnectorsArgs) -> Result<()> {
    match args.cmd {
        ConnectorsCmd::List => ctx.print(&ctx.api.get("/connectors", &[]).await?),
        ConnectorsCmd::Create {
            name,
            prompt,
            agent_id,
            model,
            project,
            enabled,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "prompt": prompt,
                    "agent_id": agent_id,
                    "model": model,
                    "project_id": project,
                    "enabled": enabled,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/connectors", body).await?)
        }
        ConnectorsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/connectors/{id}"), body).await?)
        }
        ConnectorsCmd::Delete { id } => {
            ctx.api.delete(&format!("/connectors/{id}")).await?;
            println!("connector deleted");
            Ok(())
        }
        ConnectorsCmd::RotateToken { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/connectors/{id}/rotate-token"))
                .await?,
        ),
        ConnectorsCmd::Trigger { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/connectors/{id}/trigger"))
                .await?,
        ),
    }
}

pub async fn projects(ctx: &Ctx, args: ProjectsArgs) -> Result<()> {
    match args.cmd {
        ProjectsCmd::List => ctx.print(&ctx.api.get("/projects", &[]).await?),
        ProjectsCmd::Create {
            name,
            instructions,
            default_model,
            visibility,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "instructions": instructions,
                    "default_model": default_model,
                    "visibility": visibility,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/projects", body).await?)
        }
        ProjectsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/projects/{id}"), body).await?)
        }
        ProjectsCmd::Delete { id } => {
            ctx.api.delete(&format!("/projects/{id}")).await?;
            println!("project deleted");
            Ok(())
        }
        ProjectsCmd::Members { id } => {
            ctx.print(&ctx.api.get(&format!("/projects/{id}/members"), &[]).await?)
        }
        ProjectsCmd::SetMember { id, user_id, role } => ctx.print(
            &ctx.api
                .put(
                    &format!("/projects/{id}/members/{user_id}"),
                    json!({"role": role}),
                )
                .await?,
        ),
        ProjectsCmd::RemoveMember { id, user_id } => {
            ctx.api
                .delete(&format!("/projects/{id}/members/{user_id}"))
                .await?;
            println!("project member removed");
            Ok(())
        }
        ProjectsCmd::Shares { id } => {
            ctx.print(&ctx.api.get(&format!("/projects/{id}/shares"), &[]).await?)
        }
        ProjectsCmd::Share { id, expires } => {
            let body = merge_data(json!({"expires_in_hours": expires}), None)?;
            ctx.print(
                &ctx.api
                    .post(&format!("/projects/{id}/shares"), body)
                    .await?,
            )
        }
        ProjectsCmd::RevokeShare { share_id } => ctx.print(
            &ctx.api
                .delete(&format!("/project-shares/{share_id}"))
                .await?,
        ),
        ProjectsCmd::Import { token } => ctx.print(
            &ctx.api
                .post_empty(&format!("/project-shares/{token}/import"))
                .await?,
        ),
    }
}

pub async fn agents(ctx: &Ctx, args: AgentsArgs) -> Result<()> {
    match args.cmd {
        AgentsCmd::List => ctx.print(&ctx.api.get("/agents", &[]).await?),
        AgentsCmd::Create {
            name,
            model,
            description,
            system_prompt,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "model": model,
                    "description": description,
                    "system_prompt": system_prompt,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/agents", body).await?)
        }
        AgentsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/agents/{id}"), body).await?)
        }
        AgentsCmd::Delete { id } => {
            ctx.api.delete(&format!("/agents/{id}")).await?;
            println!("agent deleted");
            Ok(())
        }
        AgentsCmd::Draft { description, model } => {
            let body = merge_data(json!({"description": description, "model": model}), None)?;
            ctx.print(&ctx.api.post("/agent-builder/draft", body).await?)
        }
        AgentsCmd::Versions { id } => {
            ctx.print(&ctx.api.get(&format!("/agents/{id}/versions"), &[]).await?)
        }
        AgentsCmd::Restore { id, version } => ctx.print(
            &ctx.api
                .post_empty(&format!("/agents/{id}/versions/{version}/restore"))
                .await?,
        ),
        AgentsCmd::Publish { id, category, data } => {
            let body = merge_data(json!({"category": category}), data.as_deref())?;
            ctx.print(&ctx.api.put(&format!("/agents/{id}/store"), body).await?)
        }
        AgentsCmd::Unpublish { id } => {
            ctx.print(&ctx.api.delete(&format!("/agents/{id}/store")).await?)
        }
        AgentsCmd::StoreList {
            query,
            category,
            sort,
            limit,
            offset,
        } => {
            let mut params = Vec::new();
            push_opt(&mut params, "q", query);
            push_opt(&mut params, "category", category);
            push_opt(&mut params, "sort", sort);
            push_opt(&mut params, "limit", limit);
            push_opt(&mut params, "offset", offset);
            ctx.print(&ctx.api.get("/agent-store", &params).await?)
        }
        AgentsCmd::StoreGet { id } => {
            ctx.print(&ctx.api.get(&format!("/agent-store/{id}"), &[]).await?)
        }
        AgentsCmd::StoreInstall { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/agent-store/{id}/install"))
                .await?,
        ),
        AgentsCmd::StoreFavorite { id, off } => {
            let path = format!("/agent-store/{id}/favorite");
            let result = if off {
                ctx.api.delete(&path).await?
            } else {
                ctx.api.put(&path, json!({})).await?
            };
            ctx.print(&result)
        }
        AgentsCmd::Share { id, expires } => {
            let body = merge_data(json!({"expires_in_hours": expires}), None)?;
            ctx.print(&ctx.api.post(&format!("/agents/{id}/shares"), body).await?)
        }
        AgentsCmd::Shares { id } => {
            ctx.print(&ctx.api.get(&format!("/agents/{id}/shares"), &[]).await?)
        }
        AgentsCmd::RevokeShare { share_id } => {
            ctx.print(&ctx.api.delete(&format!("/agent-shares/{share_id}")).await?)
        }
        AgentsCmd::ImportShare { token } => ctx.print(
            &ctx.api
                .post_empty(&format!("/agent-shares/{token}/install"))
                .await?,
        ),
        AgentsCmd::Templates => ctx.print(&ctx.api.get("/agent-templates", &[]).await?),
        AgentsCmd::ActionsImport { openapi, base_url } => {
            let openapi = parse_json_arg(&openapi)?;
            let body = merge_data(json!({"openapi": openapi, "base_url": base_url}), None)?;
            ctx.print(&ctx.api.post("/agent-actions/openapi", body).await?)
        }
        AgentsCmd::ActionOAuthStart { id, name } => ctx.print(
            &ctx.api
                .post_empty(&format!("/agents/{id}/actions/{name}/oauth/start"))
                .await?,
        ),
        AgentsCmd::ActionOAuthDisconnect { id, name } => ctx.print(
            &ctx.api
                .delete(&format!("/agents/{id}/actions/{name}/oauth"))
                .await?,
        ),
    }
}

pub async fn knowledge(ctx: &Ctx, args: KnowledgeArgs) -> Result<()> {
    match args.cmd {
        KnowledgeCmd::Collections { project } => {
            let mut query = Vec::new();
            push_opt(&mut query, "project_id", project);
            ctx.print(&ctx.api.get("/collections", &query).await?)
        }
        KnowledgeCmd::CollectionCreate { name, project } => {
            let body = merge_data(json!({"name": name, "project_id": project}), None)?;
            ctx.print(&ctx.api.post("/collections", body).await?)
        }
        KnowledgeCmd::CollectionRename { id, name } => ctx.print(
            &ctx.api
                .patch(&format!("/collections/{id}"), json!({"name": name}))
                .await?,
        ),
        KnowledgeCmd::CollectionDelete { id } => {
            ctx.api.delete(&format!("/collections/{id}")).await?;
            println!("collection deleted");
            Ok(())
        }
        KnowledgeCmd::Documents {
            collection,
            project,
        } => {
            let mut query = Vec::new();
            push_opt(&mut query, "collection_id", collection);
            push_opt(&mut query, "project_id", project);
            ctx.print(&ctx.api.get("/documents", &query).await?)
        }
        KnowledgeCmd::DocumentAdd {
            collection,
            name,
            mime,
            content,
            file,
        } => {
            let content = match (content, file) {
                (Some(content), _) => content,
                (None, Some(path)) => read_text_file(&path)?,
                (None, None) => return Err(anyhow!("provide --content or --file")),
            };
            let body = merge_data(
                json!({
                    "collection_id": collection,
                    "name": name,
                    "mime": mime,
                    "content": content,
                }),
                None,
            )?;
            ctx.print(&ctx.api.post("/documents", body).await?)
        }
        KnowledgeCmd::DocumentDelete { id } => {
            ctx.api.delete(&format!("/documents/{id}")).await?;
            println!("document deleted");
            Ok(())
        }
        KnowledgeCmd::Search {
            query: text,
            collection,
            project,
            top_k,
        } => {
            let mut query = vec![("q", text)];
            push_opt(&mut query, "collection_id", collection);
            push_opt(&mut query, "project_id", project);
            push_opt(&mut query, "top_k", top_k);
            ctx.print(&ctx.api.get("/knowledge/search", &query).await?)
        }
        KnowledgeCmd::Chunk { id } => ctx.print(&ctx.api.get(&format!("/chunks/{id}"), &[]).await?),
    }
}

pub async fn files(ctx: &Ctx, args: FilesArgs) -> Result<()> {
    match args.cmd {
        FilesCmd::List {
            kind,
            limit,
            offset,
        } => {
            let mut query = Vec::new();
            push_opt(&mut query, "kind", kind);
            push_opt(&mut query, "limit", limit);
            push_opt(&mut query, "offset", offset);
            ctx.print(&ctx.api.get("/files", &query).await?)
        }
        FilesCmd::Upload { path, name, mime } => {
            let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            let name = name.unwrap_or_else(|| {
                path.file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("file")
                    .to_owned()
            });
            let mime = mime.unwrap_or_else(|| mime_for_path(&path).to_owned());
            let query = vec![("name", name), ("mime", mime.clone())];
            ctx.print(&ctx.api.upload_bytes("/files", &query, &mime, bytes).await?)
        }
        FilesCmd::Get { id } => ctx.print(&ctx.api.get(&format!("/files/{id}"), &[]).await?),
        FilesCmd::Export { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/files/{id}/exports")).await?)
        }
        FilesCmd::Download { id, output } => {
            let bytes = ctx
                .api
                .request_bytes(reqwest::Method::GET, &format!("/files/{id}/content"), &[])
                .await?;
            write_bytes(&output, &bytes)?;
            eprintln!("wrote {}", output.display());
            Ok(())
        }
        FilesCmd::Delete { id } => {
            ctx.api.delete(&format!("/files/{id}")).await?;
            println!("file deleted");
            Ok(())
        }
    }
}

pub async fn media(ctx: &Ctx, args: MediaArgs) -> Result<()> {
    match args.cmd {
        MediaCmd::List { session, limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "session_id", session);
            push_opt(&mut query, "limit", limit);
            ctx.print(&ctx.api.get("/media", &query).await?)
        }
    }
}

pub async fn memories(ctx: &Ctx, args: MemoriesArgs) -> Result<()> {
    match args.cmd {
        MemoriesCmd::List => ctx.print(&ctx.api.get("/memories", &[]).await?),
        MemoriesCmd::Create {
            scope,
            content,
            pinned,
            project,
            data,
        } => {
            let body = merge_data(
                json!({
                    "scope": scope,
                    "content": content,
                    "pinned": pinned,
                    "project_id": project,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/memories", body).await?)
        }
        MemoriesCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/memories/{id}"), body).await?)
        }
        MemoriesCmd::Delete { id } => {
            ctx.api.delete(&format!("/memories/{id}")).await?;
            println!("memory deleted");
            Ok(())
        }
    }
}

pub async fn tasks(ctx: &Ctx, args: TasksArgs) -> Result<()> {
    match args.cmd {
        TasksCmd::List => ctx.print(&ctx.api.get("/tasks", &[]).await?),
        TasksCmd::Create {
            name,
            prompt,
            schedule_kind,
            interval_minutes,
            timezone,
            run_time,
            weekdays,
            day_of_month,
            run_at,
            model,
            project,
            session,
            enabled,
            data,
        } => {
            let weekdays: Option<Vec<u32>> = weekdays.map(|raw| {
                raw.split(',')
                    .filter_map(|item| item.trim().parse::<u32>().ok())
                    .collect()
            });
            let body = merge_data(
                json!({
                    "name": name,
                    "prompt": prompt,
                    "schedule_kind": schedule_kind,
                    "interval_minutes": interval_minutes,
                    "timezone": timezone,
                    "run_time": run_time,
                    "weekdays": weekdays,
                    "day_of_month": day_of_month,
                    "run_at": run_at,
                    "model": model,
                    "project_id": project,
                    "session_id": session,
                    "enabled": enabled,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/tasks", body).await?)
        }
        TasksCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/tasks/{id}"), body).await?)
        }
        TasksCmd::Delete { id } => {
            ctx.api.delete(&format!("/tasks/{id}")).await?;
            println!("task deleted");
            Ok(())
        }
        TasksCmd::RunNow { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/tasks/{id}/run-now")).await?)
        }
        TasksCmd::WebhookCreate { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/tasks/{id}/webhook")).await?)
        }
        TasksCmd::WebhookDelete { id } => {
            ctx.print(&ctx.api.delete(&format!("/tasks/{id}/webhook")).await?)
        }
        TasksCmd::Shares { id } => {
            ctx.print(&ctx.api.get(&format!("/tasks/{id}/shares"), &[]).await?)
        }
        TasksCmd::Share { id, expires } => {
            let body = merge_data(json!({"expires_in_hours": expires}), None)?;
            ctx.print(&ctx.api.post(&format!("/tasks/{id}/shares"), body).await?)
        }
        TasksCmd::RevokeShare { share_id } => {
            ctx.print(&ctx.api.delete(&format!("/task-shares/{share_id}")).await?)
        }
        TasksCmd::Import { token } => ctx.print(
            &ctx.api
                .post_empty(&format!("/task-shares/{token}/import"))
                .await?,
        ),
    }
}

pub async fn artifacts(ctx: &Ctx, args: ArtifactsArgs) -> Result<()> {
    match args.cmd {
        ArtifactsCmd::List { session } => ctx.print(
            &ctx.api
                .get(&format!("/sessions/{session}/artifacts"), &[])
                .await?,
        ),
        ArtifactsCmd::SpaceList { limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit);
            ctx.print(&ctx.api.get("/artifacts", &query).await?)
        }
        ArtifactsCmd::Get { id } => {
            ctx.print(&ctx.api.get(&format!("/artifacts/{id}"), &[]).await?)
        }
        ArtifactsCmd::Create {
            session,
            title,
            content,
            kind,
            language,
            message,
            data,
        } => {
            let body = merge_data(
                json!({
                    "title": title,
                    "content": content,
                    "kind": kind,
                    "language": language,
                    "message_id": message,
                }),
                data.as_deref(),
            )?;
            ctx.print(
                &ctx.api
                    .post(&format!("/sessions/{session}/artifacts"), body)
                    .await?,
            )
        }
        ArtifactsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/artifacts/{id}"), body).await?)
        }
        ArtifactsCmd::Delete { id } => {
            ctx.api.delete(&format!("/artifacts/{id}")).await?;
            println!("artifact deleted");
            Ok(())
        }
        ArtifactsCmd::Versions { id } => ctx.print(
            &ctx.api
                .get(&format!("/artifacts/{id}/versions"), &[])
                .await?,
        ),
        ArtifactsCmd::Restore { id, version } => ctx.print(
            &ctx.api
                .post_empty(&format!("/artifacts/{id}/versions/{version}/restore"))
                .await?,
        ),
        ArtifactsCmd::Export {
            id,
            format,
            expires,
        } => {
            let body = merge_data(
                json!({"format": format, "expires_in_seconds": expires}),
                None,
            )?;
            ctx.print(
                &ctx.api
                    .post(&format!("/artifacts/{id}/exports"), body)
                    .await?,
            )
        }
        ArtifactsCmd::Shares { id } => {
            ctx.print(&ctx.api.get(&format!("/artifacts/{id}/shares"), &[]).await?)
        }
        ArtifactsCmd::Share { id, expires } => {
            let body = merge_data(json!({"expires_in_hours": expires}), None)?;
            ctx.print(
                &ctx.api
                    .post(&format!("/artifacts/{id}/shares"), body)
                    .await?,
            )
        }
        ArtifactsCmd::RevokeShare { share_id } => ctx.print(
            &ctx.api
                .delete(&format!("/artifact-shares/{share_id}"))
                .await?,
        ),
        ArtifactsCmd::Import { token } => ctx.print(
            &ctx.api
                .post_empty(&format!("/artifact-shares/{token}/import"))
                .await?,
        ),
        ArtifactsCmd::Comments { id } => ctx.print(
            &ctx.api
                .get(&format!("/artifacts/{id}/comments"), &[])
                .await?,
        ),
        ArtifactsCmd::CommentAdd { id, body } => ctx.print(
            &ctx.api
                .post(&format!("/artifacts/{id}/comments"), json!({"body": body}))
                .await?,
        ),
        ArtifactsCmd::CommentResolve {
            id,
            comment_id,
            reopen,
        } => ctx.print(
            &ctx.api
                .patch(
                    &format!("/artifacts/{id}/comments/{comment_id}"),
                    json!({"resolved": !reopen}),
                )
                .await?,
        ),
        ArtifactsCmd::CommentDelete { id, comment_id } => {
            ctx.api
                .delete(&format!("/artifacts/{id}/comments/{comment_id}"))
                .await?;
            println!("comment deleted");
            Ok(())
        }
        ArtifactsCmd::SiteGet { id } => {
            ctx.print(&ctx.api.get(&format!("/artifacts/{id}/site"), &[]).await?)
        }
        ArtifactsCmd::SitePublish {
            id,
            title,
            description,
            data,
        } => {
            let body = merge_data(
                json!({"title": title, "description": description}),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post(&format!("/artifacts/{id}/site"), body).await?)
        }
        ArtifactsCmd::SiteUnpublish { id } => {
            ctx.api.delete(&format!("/artifacts/{id}/site")).await?;
            println!("site unpublished");
            Ok(())
        }
    }
}

pub async fn sites(ctx: &Ctx, args: SitesArgs) -> Result<()> {
    match args.cmd {
        SitesCmd::List => ctx.print(&ctx.api.get("/sites", &[]).await?),
        SitesCmd::Remix { slug } => {
            ctx.print(&ctx.api.post_empty(&format!("/sites/{slug}/remix")).await?)
        }
    }
}

pub async fn prompts(ctx: &Ctx, args: PromptsArgs) -> Result<()> {
    match args.cmd {
        PromptsCmd::List => ctx.print(&ctx.api.get("/prompts", &[]).await?),
        PromptsCmd::Create { title, body } => ctx.print(
            &ctx.api
                .post("/prompts", json!({"title": title, "body": body}))
                .await?,
        ),
        PromptsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/prompts/{id}"), body).await?)
        }
        PromptsCmd::Delete { id } => {
            ctx.api.delete(&format!("/prompts/{id}")).await?;
            println!("prompt deleted");
            Ok(())
        }
    }
}

pub async fn search(ctx: &Ctx, args: SearchArgs) -> Result<()> {
    match args.cmd {
        SearchCmd::Query { query: text, limit } => {
            let mut query = vec![("q", text)];
            push_opt(&mut query, "limit", limit);
            ctx.print(&ctx.api.get("/search", &query).await?)
        }
    }
}

pub async fn usage(ctx: &Ctx, args: UsageArgs) -> Result<()> {
    let (path, from, to) = match args.cmd {
        UsageCmd::Summary { from, to } => ("/usage", from, to),
        UsageCmd::Breakdown { from, to } => ("/usage/breakdown", from, to),
    };
    let mut query = Vec::new();
    push_opt(&mut query, "from", from);
    push_opt(&mut query, "to", to);
    ctx.print(&ctx.api.get(path, &query).await?)
}

pub async fn notifications(ctx: &Ctx, args: NotificationsArgs) -> Result<()> {
    match args.cmd {
        NotificationsCmd::List { limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit.or(Some(50)));
            ctx.print(&ctx.api.get("/notifications", &query).await?)
        }
        NotificationsCmd::Read { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/notifications/{id}/read"))
                .await?,
        ),
        NotificationsCmd::ReadAll => {
            ctx.print(&ctx.api.post_empty("/notifications/read-all").await?)
        }
    }
}

pub async fn activity(ctx: &Ctx, args: ActivityArgs) -> Result<()> {
    match args.cmd {
        ActivityCmd::List { limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit.or(Some(20)));
            ctx.print(&ctx.api.get("/activity", &query).await?)
        }
    }
}

pub async fn pulse(ctx: &Ctx, args: PulseArgs) -> Result<()> {
    match args.cmd {
        PulseCmd::List { limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit.or(Some(10)));
            ctx.print(&ctx.api.get("/pulse", &query).await?)
        }
        PulseCmd::Generate => ctx.print(&ctx.api.post_empty("/pulse/generate").await?),
        PulseCmd::Read { id } => {
            ctx.print(&ctx.api.post_empty(&format!("/pulse/{id}/read")).await?)
        }
    }
}

pub async fn imports(ctx: &Ctx, args: ImportsArgs) -> Result<()> {
    match args.cmd {
        ImportsCmd::Preview { source, payload } => {
            let payload = parse_json_arg(&payload)?;
            ctx.print(
                &ctx.api
                    .post(
                        "/imports/preview",
                        json!({"source": source, "payload": payload}),
                    )
                    .await?,
            )
        }
        ImportsCmd::Run { source, payload } => {
            let payload = parse_json_arg(&payload)?;
            ctx.print(
                &ctx.api
                    .post("/imports", json!({"source": source, "payload": payload}))
                    .await?,
            )
        }
        ImportsCmd::Scan { source, path } => {
            let body = merge_data(json!({"source": source, "path": path}), None)?;
            ctx.print(&ctx.api.post("/imports/scan", body).await?)
        }
        ImportsCmd::ScanImport { source, keys } => ctx.print(
            &ctx.api
                .post(
                    "/imports/scan/import",
                    json!({"source": source, "keys": split_ids(Some(&keys))}),
                )
                .await?,
        ),
    }
}
