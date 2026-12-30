use anyhow::{Result, anyhow};
use serde_json::json;

use super::{Ctx, push_opt, read_text_file, split_ids};
use crate::config::{merge_data, parse_json_object};
use crate::{
    ApiKeysArgs, ApiKeysCmd, ComputersArgs, ComputersCmd, CredentialsArgs, CredentialsCmd,
    EnvironmentsArgs, EnvironmentsCmd, HooksArgs, HooksCmd, IntegrationsArgs, IntegrationsCmd,
    McpArgs, McpCmd, PluginsArgs, PluginsCmd, SecretsArgs, SecretsCmd, ServiceAccountsArgs,
    ServiceAccountsCmd, SkillsArgs, SkillsCmd, WorkspaceArgs, WorkspaceCmd,
};

pub async fn mcp(ctx: &Ctx, args: McpArgs) -> Result<()> {
    match args.cmd {
        McpCmd::List => ctx.print(&ctx.api.get("/mcp-servers", &[]).await?),
        McpCmd::Create {
            name,
            transport,
            endpoint,
            oauth_enabled,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "transport": transport,
                    "endpoint": endpoint,
                    "oauth_enabled": oauth_enabled,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/mcp-servers", body).await?)
        }
        McpCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/mcp-servers/{id}"), body).await?)
        }
        McpCmd::Delete { id } => {
            ctx.api.delete(&format!("/mcp-servers/{id}")).await?;
            println!("mcp server deleted");
            Ok(())
        }
        McpCmd::OAuthStart {
            id,
            label,
            account_hint,
        } => {
            let body = merge_data(json!({"label": label, "account_hint": account_hint}), None)?;
            ctx.print(
                &ctx.api
                    .post(&format!("/mcp-servers/{id}/oauth/start"), body)
                    .await?,
            )
        }
        McpCmd::OAuthDefault { id, connection_id } => ctx.print(
            &ctx.api
                .put(
                    &format!("/mcp-servers/{id}/oauth/{connection_id}/default"),
                    json!({}),
                )
                .await?,
        ),
        McpCmd::OAuthDisconnect { id, connection_id } => {
            let path = match connection_id {
                Some(connection_id) => format!("/mcp-servers/{id}/oauth/{connection_id}"),
                None => format!("/mcp-servers/{id}/oauth"),
            };
            ctx.print(&ctx.api.delete(&path).await?)
        }
        McpCmd::CallApp {
            name,
            arguments,
            approved,
        } => {
            let arguments = crate::config::parse_json_arg(&arguments)?;
            let body = merge_data(
                json!({"name": name, "arguments": arguments, "approved": approved}),
                None,
            )?;
            ctx.print(&ctx.api.post("/mcp-apps/call", body).await?)
        }
    }
}

pub async fn skills(ctx: &Ctx, args: SkillsArgs) -> Result<()> {
    match args.cmd {
        SkillsCmd::List => ctx.print(&ctx.api.get("/skills", &[]).await?),
        SkillsCmd::Import {
            repository_url,
            markdown,
            zip_base64,
            zip_name,
            data,
        } => {
            let body = merge_data(
                json!({
                    "repository_url": repository_url,
                    "markdown": markdown,
                    "zip_base64": zip_base64,
                    "zip_name": zip_name,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/skills/import", body).await?)
        }
        SkillsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/skills/{id}"), body).await?)
        }
        SkillsCmd::Delete { id } => {
            ctx.api.delete(&format!("/skills/{id}")).await?;
            println!("skill deleted");
            Ok(())
        }
    }
}

pub async fn plugins(ctx: &Ctx, args: PluginsArgs) -> Result<()> {
    match args.cmd {
        PluginsCmd::List => ctx.print(&ctx.api.get("/plugins", &[]).await?),
        PluginsCmd::Create {
            plugin_id,
            name,
            data,
        } => {
            let body = merge_data(
                json!({"plugin_id": plugin_id, "name": name}),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/plugins", body).await?)
        }
        PluginsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/plugins/{id}"), body).await?)
        }
        PluginsCmd::Delete { id } => {
            ctx.api.delete(&format!("/plugins/{id}")).await?;
            println!("plugin deleted");
            Ok(())
        }
    }
}

pub async fn hooks(ctx: &Ctx, args: HooksArgs) -> Result<()> {
    match args.cmd {
        HooksCmd::List => ctx.print(&ctx.api.get("/hooks", &[]).await?),
        HooksCmd::Create { data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.post("/hooks", body).await?)
        }
        HooksCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.put(&format!("/hooks/{id}"), body).await?)
        }
        HooksCmd::Delete { id } => {
            ctx.api.delete(&format!("/hooks/{id}")).await?;
            println!("hook deleted");
            Ok(())
        }
    }
}

pub async fn integrations(ctx: &Ctx, args: IntegrationsArgs) -> Result<()> {
    match args.cmd {
        IntegrationsCmd::GitHubStatus => ctx.print(&ctx.api.get("/github/connection", &[]).await?),
        IntegrationsCmd::GitHubConnect { token } => ctx.print(
            &ctx.api
                .put("/github/connection", json!({"token": token}))
                .await?,
        ),
        IntegrationsCmd::GitHubDisconnect => {
            ctx.print(&ctx.api.delete("/github/connection").await?)
        }
        IntegrationsCmd::GitLabStatus => ctx.print(&ctx.api.get("/gitlab/connection", &[]).await?),
        IntegrationsCmd::GitLabConnect { token } => ctx.print(
            &ctx.api
                .put("/gitlab/connection", json!({"token": token}))
                .await?,
        ),
        IntegrationsCmd::GitLabDisconnect => {
            ctx.print(&ctx.api.delete("/gitlab/connection").await?)
        }
    }
}

pub async fn credentials(ctx: &Ctx, args: CredentialsArgs) -> Result<()> {
    match args.cmd {
        CredentialsCmd::List => ctx.print(&ctx.api.get("/credentials", &[]).await?),
        CredentialsCmd::Create {
            provider,
            api_key,
            label,
        } => ctx.print(
            &ctx.api
                .post(
                    "/credentials",
                    json!({"provider": provider, "api_key": api_key, "label": label}),
                )
                .await?,
        ),
        CredentialsCmd::Delete { id } => {
            ctx.api.delete(&format!("/credentials/{id}")).await?;
            println!("credential deleted");
            Ok(())
        }
    }
}

pub async fn api_keys(ctx: &Ctx, args: ApiKeysArgs) -> Result<()> {
    match args.cmd {
        ApiKeysCmd::List => ctx.print(&ctx.api.get("/api-keys", &[]).await?),
        ApiKeysCmd::Create { name, scopes } => {
            let scopes = split_ids(scopes.as_deref());
            ctx.print(
                &ctx.api
                    .post("/api-keys", json!({"name": name, "scopes": scopes}))
                    .await?,
            )
        }
        ApiKeysCmd::Delete { id } => {
            ctx.api.delete(&format!("/api-keys/{id}")).await?;
            println!("api key revoked");
            Ok(())
        }
    }
}

pub async fn service_accounts(ctx: &Ctx, args: ServiceAccountsArgs) -> Result<()> {
    match args.cmd {
        ServiceAccountsCmd::List => ctx.print(&ctx.api.get("/service-accounts", &[]).await?),
        ServiceAccountsCmd::Create { name, role, data } => {
            let body = merge_data(json!({"name": name, "role": role}), data.as_deref())?;
            ctx.print(&ctx.api.post("/service-accounts", body).await?)
        }
        ServiceAccountsCmd::Update { id, enabled } => ctx.print(
            &ctx.api
                .patch(
                    &format!("/service-accounts/{id}"),
                    json!({"enabled": enabled}),
                )
                .await?,
        ),
        ServiceAccountsCmd::Delete { id } => {
            ctx.api.delete(&format!("/service-accounts/{id}")).await?;
            println!("service account deleted");
            Ok(())
        }
        ServiceAccountsCmd::Tokens { id } => ctx.print(
            &ctx.api
                .get(&format!("/service-accounts/{id}/tokens"), &[])
                .await?,
        ),
        ServiceAccountsCmd::TokenCreate {
            id,
            name,
            scopes,
            ttl,
            data,
        } => {
            let body = merge_data(
                json!({"name": name, "scopes": split_ids(scopes.as_deref()), "ttl": ttl}),
                data.as_deref(),
            )?;
            ctx.print(
                &ctx.api
                    .post(&format!("/service-accounts/{id}/tokens"), body)
                    .await?,
            )
        }
        ServiceAccountsCmd::TokenRevoke { id, token_id } => ctx.print(
            &ctx.api
                .delete(&format!("/service-accounts/{id}/tokens/{token_id}"))
                .await?,
        ),
    }
}

pub async fn computers(ctx: &Ctx, args: ComputersArgs) -> Result<()> {
    match args.cmd {
        ComputersCmd::List => ctx.print(&ctx.api.get("/computers", &[]).await?),
        ComputersCmd::Create {
            name,
            image,
            cpu_limit,
            memory_mb,
            environment_id,
            data,
        } => {
            let body = merge_data(
                json!({
                    "name": name,
                    "image": image,
                    "cpu_limit": cpu_limit,
                    "memory_mb": memory_mb,
                    "environment_id": environment_id,
                }),
                data.as_deref(),
            )?;
            ctx.print(&ctx.api.post("/computers", body).await?)
        }
        ComputersCmd::Get { id } => {
            ctx.print(&ctx.api.get(&format!("/computers/{id}"), &[]).await?)
        }
        ComputersCmd::Delete { id } => {
            ctx.api.delete(&format!("/computers/{id}")).await?;
            println!("computer deleted");
            Ok(())
        }
        ComputersCmd::Exec {
            id,
            command,
            cwd,
            timeout_ms,
        } => ctx.print(
            &ctx.api
                .post(
                    &format!("/computers/{id}/exec"),
                    json!({"command": command, "cwd": cwd, "timeout_ms": timeout_ms}),
                )
                .await?,
        ),
        ComputersCmd::FsList { id, path } => ctx.print(
            &ctx.api
                .get(&format!("/computers/{id}/fs"), &[("path", path)])
                .await?,
        ),
        ComputersCmd::FsRead { id, path } => ctx.print(
            &ctx.api
                .get(&format!("/computers/{id}/fs/read"), &[("path", path)])
                .await?,
        ),
        ComputersCmd::FsWrite {
            id,
            path,
            content,
            file,
        } => {
            let content = match (content, file) {
                (Some(content), _) => content,
                (None, Some(file)) => read_text_file(&file)?,
                (None, None) => return Err(anyhow!("provide --content or --file")),
            };
            ctx.api
                .put(
                    &format!("/computers/{id}/fs/write"),
                    json!({"path": path, "content": content}),
                )
                .await?;
            println!("file written");
            Ok(())
        }
        ComputersCmd::Browser {
            id,
            action,
            url,
            element_ref,
            selector,
            text,
            key,
            amount,
            full_page,
            data,
        } => {
            let body = merge_data(
                json!({
                    "action": action,
                    "url": url,
                    "ref": element_ref,
                    "selector": selector,
                    "text": text,
                    "key": key,
                    "amount": amount,
                    "full_page": full_page.then_some(true),
                }),
                data.as_deref(),
            )?;
            ctx.print(
                &ctx.api
                    .post(&format!("/computers/{id}/browser"), body)
                    .await?,
            )
        }
    }
}

pub async fn environments(ctx: &Ctx, args: EnvironmentsArgs) -> Result<()> {
    match args.cmd {
        EnvironmentsCmd::List => ctx.print(&ctx.api.get("/environments", &[]).await?),
        EnvironmentsCmd::Create { data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.post("/environments", body).await?)
        }
        EnvironmentsCmd::Update { id, data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch(&format!("/environments/{id}"), body).await?)
        }
        EnvironmentsCmd::Delete { id } => {
            ctx.api.delete(&format!("/environments/{id}")).await?;
            println!("environment deleted");
            Ok(())
        }
    }
}

pub async fn secrets(ctx: &Ctx, args: SecretsArgs) -> Result<()> {
    match args.cmd {
        SecretsCmd::List => ctx.print(&ctx.api.get("/me/environment-secrets", &[]).await?),
        SecretsCmd::Set { name, value } => ctx.print(
            &ctx.api
                .put(
                    &format!("/me/environment-secrets/{name}"),
                    json!({"value": value}),
                )
                .await?,
        ),
        SecretsCmd::Delete { name } => {
            ctx.api
                .delete(&format!("/me/environment-secrets/{name}"))
                .await?;
            println!("secret deleted");
            Ok(())
        }
    }
}

pub async fn workspace(ctx: &Ctx, args: WorkspaceArgs) -> Result<()> {
    match args.cmd {
        WorkspaceCmd::Config => ctx.print(&ctx.api.get("/workspace/config", &[]).await?),
        WorkspaceCmd::Members => ctx.print(&ctx.api.get("/members", &[]).await?),
        WorkspaceCmd::MemberUpdate { user_id, role } => ctx.print(
            &ctx.api
                .patch(&format!("/members/{user_id}"), json!({"role": role}))
                .await?,
        ),
        WorkspaceCmd::MemberRemove { user_id } => {
            ctx.api.delete(&format!("/members/{user_id}")).await?;
            println!("member removed");
            Ok(())
        }
        WorkspaceCmd::Invitations => ctx.print(&ctx.api.get("/invitations", &[]).await?),
        WorkspaceCmd::Invite { email, role } => ctx.print(
            &ctx.api
                .post("/invitations", json!({"email": email, "role": role}))
                .await?,
        ),
        WorkspaceCmd::RevokeInvitation { id } => {
            ctx.api.delete(&format!("/invitations/{id}")).await?;
            println!("invitation revoked");
            Ok(())
        }
        WorkspaceCmd::AcceptInvitation { token } => {
            ctx.print(&ctx.api.post_empty(&format!("/invitations/{token}/accept")).await?)
        }
        WorkspaceCmd::Domains => ctx.print(&ctx.api.get("/space/domains", &[]).await?),
        WorkspaceCmd::DomainCreate { domain, role } => ctx.print(
            &ctx.api
                .post(
                    "/space/domains",
                    json!({"domain": domain, "auto_join_role": role.unwrap_or_else(|| "member".to_owned())}),
                )
                .await?,
        ),
        WorkspaceCmd::DomainVerify { id } => ctx.print(
            &ctx.api
                .post_empty(&format!("/space/domains/{id}/verify"))
                .await?,
        ),
        WorkspaceCmd::DomainDelete { id } => {
            ctx.api.delete(&format!("/space/domains/{id}")).await?;
            println!("domain deleted");
            Ok(())
        }
        WorkspaceCmd::AuditWebhook => {
            ctx.print(&ctx.api.get("/space/audit-webhook", &[]).await?)
        }
        WorkspaceCmd::AuditWebhookUpdate { data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.put("/space/audit-webhook", body).await?)
        }
        WorkspaceCmd::AuditWebhookRotate => ctx.print(
            &ctx.api
                .post_empty("/space/audit-webhook/rotate-secret")
                .await?,
        ),
        WorkspaceCmd::AuditWebhookTest => ctx.print(
            &ctx.api
                .post_empty("/space/audit-webhook/test")
                .await?,
        ),
        WorkspaceCmd::PolicyGet => ctx.print(&ctx.api.get("/space/settings", &[]).await?),
        WorkspaceCmd::PolicyUpdate { data } => {
            let body = parse_json_object(Some(&data))?;
            ctx.print(&ctx.api.patch("/space/settings", body).await?)
        }
        WorkspaceCmd::Audit { limit } => {
            let mut query = Vec::new();
            push_opt(&mut query, "limit", limit.or(Some(100)));
            ctx.print(&ctx.api.get("/audit-events", &query).await?)
        }
        WorkspaceCmd::AuditExport {
            format,
            from,
            to,
            action,
            limit,
            output,
        } => {
            let mut query = vec![("format", format)];
            push_opt(&mut query, "from", from);
            push_opt(&mut query, "to", to);
            push_opt(&mut query, "action", action);
            push_opt(&mut query, "limit", limit.or(Some(1000)));
            let text = ctx.api.get_text("/audit-events/export", &query).await?;
            ctx.print_text(&text, output.as_deref())
        }
        WorkspaceCmd::ComplianceExport {
            format,
            q,
            from,
            to,
            user_id,
            session_id,
            limit,
            output,
        } => {
            let mut query = vec![("format", format)];
            push_opt(&mut query, "q", q);
            push_opt(&mut query, "from", from);
            push_opt(&mut query, "to", to);
            push_opt(&mut query, "user_id", user_id);
            push_opt(&mut query, "session_id", session_id);
            push_opt(&mut query, "limit", limit.or(Some(100)));
            let text = ctx.api.get_text("/compliance/export", &query).await?;
            ctx.print_text(&text, output.as_deref())
        }
    }
}
