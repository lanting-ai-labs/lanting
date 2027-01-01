//! Creates the first tenant, space and owner invitation for a self-hosted install.

use std::process::ExitCode;

use chrono::{Duration, Utc};
use lanting_authz::Role;
use lanting_store::{Store, invitations, spaces, tenants};
use lanting_types::TenantId;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn env_required(name: &str) -> Result<String, String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is required"))
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok((tenant, space, token)) => {
            println!("tenant_id={tenant}");
            println!("space_id={space}");
            println!("owner_invite_token={token}");
            println!("Open the app, sign in with OIDC, then redeem this token once.");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("lanting-bootstrap: {err}");
            ExitCode::from(1)
        }
    }
}

async fn run() -> Result<(TenantId, Uuid, String), String> {
    let database_url = std::env::var("LANTING_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "LANTING_DATABASE_URL is required".to_owned())?;
    let tenant = env_required("LANTING_BOOTSTRAP_TENANT_ID")?
        .parse::<TenantId>()
        .map_err(|_| "LANTING_BOOTSTRAP_TENANT_ID must be a UUID".to_owned())?;
    let tenant_name = env_or("LANTING_BOOTSTRAP_TENANT_NAME", "lanting");
    let tenant_slug = env_or(
        "LANTING_BOOTSTRAP_TENANT_SLUG",
        &format!("lanting-{tenant}"),
    );
    let space_name = env_or("LANTING_BOOTSTRAP_SPACE_NAME", "General");
    let owner_email = env_required("LANTING_BOOTSTRAP_OWNER_EMAIL")?.to_ascii_lowercase();
    if !owner_email.contains('@') {
        return Err("LANTING_BOOTSTRAP_OWNER_EMAIL must be an email address".to_owned());
    }

    let store = Store::connect(&database_url)
        .await
        .map_err(|err| format!("could not connect to PostgreSQL: {err}"))?;
    let mut tx = store
        .begin_tenant(tenant)
        .await
        .map_err(|err| format!("could not begin tenant transaction: {err}"))?;
    match tenants::get(&mut tx).await {
        Ok(_) => {}
        Err(err) if err.is_not_found() => {
            tenants::create(&mut tx, &tenant_slug, &tenant_name)
                .await
                .map_err(|err| format!("could not create tenant: {err}"))?;
        }
        Err(err) => return Err(format!("could not inspect tenant: {err}")),
    }
    let space = match spaces::list(&mut tx).await {
        Ok(rows) => match rows.into_iter().find(|row| row.name == space_name) {
            Some(row) => row,
            None => spaces::create(&mut tx, &space_name)
                .await
                .map_err(|err| format!("could not create space: {err}"))?,
        },
        Err(err) => return Err(format!("could not list spaces: {err}")),
    };
    let token = format!(
        "lanting_invite_{}_{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    );
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
    invitations::create(
        &mut tx,
        invitations::NewInvitation {
            space_id: space.id,
            email: &owner_email,
            role: Role::Admin,
            token_hash: &token_hash,
            created_by: None,
            expires_at: Utc::now() + Duration::days(7),
        },
    )
    .await
    .map_err(|err| format!("could not create owner invitation: {err}"))?;
    tx.commit()
        .await
        .map_err(|err| format!("could not commit bootstrap transaction: {err}"))?;
    store
        .bootstrap_platform_admin_email(&owner_email)
        .await
        .map_err(|err| format!("could not grant the first platform administrator: {err}"))?;
    Ok((tenant, space.id.into_inner(), token))
}
