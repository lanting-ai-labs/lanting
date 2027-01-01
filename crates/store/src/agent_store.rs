//! Public Agent Store listings and installation metadata.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::agent_actions::StoredAgentAction;
use crate::error::{Result, StoreError};
use crate::models::{AgentId, AgentListingId, AgentListingMetricRow, AgentListingRow, AgentRow};
use crate::tx::TenantTx;
use crate::{Store, agents, builder_profiles, users};

/// Sort order of a public catalog query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentListingSort {
    /// Most installed listings first.
    Popular,
    /// Recently published listings first.
    Newest,
}

/// Filters for a public Agent Store query.
#[derive(Clone, Copy, Debug)]
pub struct AgentListingFilter<'a> {
    /// The internal market is visible only inside this tenant.
    pub tenant_id: TenantId,
    /// Free-text search across name, description, creator and tags.
    pub query: &'a str,
    /// Optional category filter.
    pub category: Option<&'a str>,
    /// Sort order.
    pub sort: AgentListingSort,
    /// Maximum number of rows.
    pub limit: i64,
    /// Number of rows to skip.
    pub offset: i64,
    /// Optional listing ids used by the personal favorites filter.
    pub favorite_ids: Option<&'a [AgentListingId]>,
}

/// Publishes or refreshes one Agent Store listing.
pub async fn publish(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
    user_id: UserId,
    category: &str,
    tags: &[String],
) -> Result<AgentListingRow> {
    let agent = agents::get(tx, agent_id).await?;
    if agent.space_id != space_id {
        return Err(StoreError::not_found("agent", agent_id));
    }
    if !agent.enabled {
        return Err(StoreError::Conflict(
            "disabled Agents cannot be published to the store".to_owned(),
        ));
    }
    if agent.visibility != "team" {
        return Err(StoreError::Conflict(
            "share this Agent with the team before publishing it to the market".to_owned(),
        ));
    }
    let creator = users::get(tx, user_id).await?;
    let builder = builder_profiles::get(tx, user_id).await?;
    let creator_name = builder
        .as_ref()
        .map(|profile| profile.display_name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(&creator.display_name);
    let creator_website = builder
        .as_ref()
        .and_then(|profile| profile.website_url.as_deref());
    let creator_domain = builder
        .as_ref()
        .and_then(|profile| profile.domain.as_deref());
    let creator_domain_verified = builder
        .as_ref()
        .is_some_and(|profile| profile.verified_at.is_some());
    let action_names = listing_action_names(&agent);
    let mcp_servers = mcp_server_names(tx, space_id, &agent.mcp_server_ids).await?;
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentListingRow>(
        "INSERT INTO agent_listings
             (id, tenant_id, space_id, agent_id, created_by_user_id, creator_name,
              creator_website, creator_domain, creator_domain_verified,
              name, role, description, version, model, tools, skills, mcp_servers,
              conversation_starters, action_names, category, tags)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
                 $16, $17, $18, $19, $20, $21)
         ON CONFLICT (tenant_id, agent_id) DO UPDATE
            SET created_by_user_id = EXCLUDED.created_by_user_id,
                creator_name = EXCLUDED.creator_name,
                creator_website = EXCLUDED.creator_website,
                creator_domain = EXCLUDED.creator_domain,
                creator_domain_verified = EXCLUDED.creator_domain_verified,
                name = EXCLUDED.name,
                role = EXCLUDED.role,
                description = EXCLUDED.description,
                version = EXCLUDED.version,
                model = EXCLUDED.model,
                tools = EXCLUDED.tools,
                skills = EXCLUDED.skills,
                mcp_servers = EXCLUDED.mcp_servers,
                conversation_starters = EXCLUDED.conversation_starters,
                action_names = EXCLUDED.action_names,
                category = EXCLUDED.category,
                tags = EXCLUDED.tags,
                published = true,
                published_at = CASE
                    WHEN agent_listings.published THEN agent_listings.published_at
                    ELSE now()
                END,
                updated_at = now()
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(user_id.into_inner())
    .bind(creator_name)
    .bind(creator_website)
    .bind(creator_domain)
    .bind(creator_domain_verified)
    .bind(&agent.name)
    .bind(&agent.role)
    .bind(&agent.description)
    .bind(agent.version)
    .bind(&agent.model)
    .bind(&agent.tools)
    .bind(&agent.skills)
    .bind(mcp_servers)
    .bind(&agent.conversation_starters)
    .bind(&action_names)
    .bind(category)
    .bind(tags)
    .fetch_one(tx.conn())
    .await?;
    set_agent_catalog_listing(tx, agent_id, Some(row.id)).await?;
    record_listing_version(tx, &row, Some(user_id)).await?;
    Ok(row)
}

/// Keeps a published listing's public metadata aligned with its source Agent.
pub async fn sync_after_update(
    tx: &mut TenantTx<'_>,
    agent: &AgentRow,
) -> Result<Option<AgentListingRow>> {
    let tenant_id = tx.tenant_id();
    let action_names = listing_action_names(agent);
    let mcp_servers = mcp_server_names(tx, agent.space_id, &agent.mcp_server_ids).await?;
    let row = sqlx::query_as::<_, AgentListingRow>(
        "UPDATE agent_listings
            SET name = $2,
                role = $3,
                description = $4,
                version = $5,
                model = $6,
                tools = $7,
                skills = $8,
                mcp_servers = $9,
                conversation_starters = $10,
                action_names = $11,
                published = published AND $12 AND $13 = 'team',
                updated_at = now()
          WHERE tenant_id = $1 AND agent_id = $14
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(&agent.name)
    .bind(&agent.role)
    .bind(&agent.description)
    .bind(agent.version)
    .bind(&agent.model)
    .bind(&agent.tools)
    .bind(&agent.skills)
    .bind(mcp_servers)
    .bind(&agent.conversation_starters)
    .bind(&action_names)
    .bind(agent.enabled)
    .bind(&agent.visibility)
    .bind(agent.id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    if let Some(row) = row.as_ref() {
        record_listing_version(tx, row, None).await?;
    }
    Ok(row)
}

async fn record_listing_version(
    tx: &mut TenantTx<'_>,
    row: &AgentListingRow,
    user_id: Option<UserId>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO agent_listing_versions
             (id, listing_id, tenant_id, version, definition, published_by)
         VALUES (
             $1, $2, $3, $4,
             jsonb_build_object(
                 'name', $5::text,
                 'role', $6::text,
                 'description', $7::text,
                 'model', $8::text,
                 'tools', $9::text[],
                 'skills', $10::text[],
                 'conversation_starters', $11::text[],
                 'action_names', $12::text[]
             ),
             NULLIF($13::uuid, '00000000-0000-0000-0000-000000000000'::uuid)
         )
         ON CONFLICT (listing_id, version) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(row.id.into_inner())
    .bind(tx.tenant_id().into_inner())
    .bind(row.version)
    .bind(&row.name)
    .bind(&row.role)
    .bind(&row.description)
    .bind(&row.model)
    .bind(&row.tools)
    .bind(&row.skills)
    .bind(&row.conversation_starters)
    .bind(&row.action_names)
    .bind(user_id.map(|id| id.into_inner()))
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Returns installed source versions keyed by listing id.
pub async fn installed_versions(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<HashMap<AgentListingId, i32>> {
    let rows = sqlx::query_as::<_, (Uuid, i32)>(
        "SELECT i.listing_id, v.version
           FROM agent_installations i
           JOIN agent_listing_versions v
             ON v.tenant_id = i.tenant_id AND v.id = i.source_version_id
          WHERE i.tenant_id = $1 AND i.space_id = $2",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, version)| (AgentListingId::new(id), version))
        .collect())
}

/// Links a locally installed Agent to the immutable source version.
pub async fn record_installation(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
    listing: &AgentListingRow,
    installed_by: UserId,
) -> Result<()> {
    let source_version_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM agent_listing_versions
          WHERE tenant_id = $1 AND listing_id = $2 AND version = $3",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(listing.id.into_inner())
    .bind(listing.version)
    .fetch_one(tx.conn())
    .await?;
    let definition: serde_json::Value =
        sqlx::query_scalar("SELECT definition FROM agent_listing_versions WHERE id = $1")
            .bind(source_version_id)
            .fetch_one(tx.conn())
            .await?;
    sqlx::query(
        "INSERT INTO agent_installations
             (id, tenant_id, space_id, agent_id, listing_id,
              source_version_id, base_definition, installed_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id, space_id, agent_id) DO UPDATE
            SET listing_id = EXCLUDED.listing_id,
                source_version_id = EXCLUDED.source_version_id,
                base_definition = EXCLUDED.base_definition,
                installed_by = EXCLUDED.installed_by,
                updated_at = now()",
    )
    .bind(Uuid::new_v4())
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(listing.id.into_inner())
    .bind(source_version_id)
    .bind(definition)
    .bind(installed_by.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Applies an explicitly requested upstream update to an installed copy.
/// Existing session definitions remain versioned by `agents::update`.
pub async fn update_installation(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    listing: &AgentListingRow,
    user_id: UserId,
) -> Result<AgentRow> {
    let installed = find_installed_agent(tx, space_id, listing.id)
        .await?
        .ok_or_else(|| StoreError::not_found("agent_installation", listing.id))?;
    let source = agents::get(tx, listing.agent_id).await?;
    let updated = agents::update(
        tx,
        space_id,
        installed.id,
        agents::AgentUpdate {
            role: Some(&source.role),
            description: Some(&source.description),
            system_prompt: Some(&source.system_prompt),
            model: Some(&source.model),
            tools: Some(&source.tools),
            skills: Some(&source.skills),
            budget: Some(source.budget),
            conversation_starters: Some(&source.conversation_starters),
            actions: Some(source.actions),
            ..agents::AgentUpdate::default()
        },
        user_id,
    )
    .await?;
    record_installation(tx, space_id, installed.id, listing, user_id).await?;
    Ok(updated)
}

/// One field changed by an upstream Agent revision.
#[derive(Clone, Debug, serde::Serialize)]
pub struct AgentUpdateChange {
    pub field: String,
    pub current: serde_json::Value,
    pub incoming: serde_json::Value,
    pub locally_modified: bool,
}

/// A user-confirmable update preview for an installed Agent.
#[derive(Clone, Debug, serde::Serialize)]
pub struct AgentUpdatePreview {
    pub agent_id: AgentId,
    pub current_version: i32,
    pub incoming_version: i32,
    pub changes: Vec<AgentUpdateChange>,
}

/// Compares an installed copy with its source listing without changing it.
pub async fn preview_installation_update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    listing: &AgentListingRow,
) -> Result<AgentUpdatePreview> {
    let installed = find_installed_agent(tx, space_id, listing.id)
        .await?
        .ok_or_else(|| StoreError::not_found("agent_installation", listing.id))?;
    let source = agents::get(tx, listing.agent_id).await?;
    let (base, current_version): (serde_json::Value, i32) = sqlx::query_as(
        "SELECT i.base_definition, v.version
           FROM agent_installations i
           JOIN agent_listing_versions v
             ON v.tenant_id = i.tenant_id AND v.id = i.source_version_id
          WHERE i.tenant_id = $1 AND i.space_id = $2 AND i.agent_id = $3",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(installed.id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    let fields = [
        (
            "role",
            serde_json::json!(installed.role),
            serde_json::json!(source.role),
        ),
        (
            "description",
            serde_json::json!(installed.description),
            serde_json::json!(source.description),
        ),
        (
            "system_prompt",
            serde_json::json!(installed.system_prompt),
            serde_json::json!(source.system_prompt),
        ),
        (
            "model",
            serde_json::json!(installed.model),
            serde_json::json!(source.model),
        ),
        (
            "tools",
            serde_json::json!(installed.tools),
            serde_json::json!(source.tools),
        ),
        (
            "skills",
            serde_json::json!(installed.skills),
            serde_json::json!(source.skills),
        ),
        (
            "conversation_starters",
            serde_json::json!(installed.conversation_starters),
            serde_json::json!(source.conversation_starters),
        ),
    ];
    let changes = fields
        .into_iter()
        .filter(|(_, current, incoming)| current != incoming)
        .map(|(field, current, incoming)| AgentUpdateChange {
            field: field.to_owned(),
            locally_modified: base.get(field).is_some_and(|base| base != &current),
            current,
            incoming,
        })
        .collect();
    Ok(AgentUpdatePreview {
        agent_id: installed.id,
        current_version,
        incoming_version: listing.version,
        changes,
    })
}

/// Saves the upstream revision as a separate installed copy, leaving the
/// locally modified installation untouched.
pub async fn save_update_copy(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    listing: &AgentListingRow,
    user_id: UserId,
) -> Result<AgentRow> {
    let source = agents::get(tx, listing.agent_id).await?;
    let existing = agents::list(tx, space_id).await?;
    let base_name = format!("{}（更新副本）", source.name.trim());
    let mut name = base_name.clone();
    let mut suffix = 2usize;
    while existing.iter().any(|agent| agent.name == name) {
        name = format!("{base_name} {suffix}");
        suffix += 1;
    }
    let actions = StoredAgentAction::list_to_value(
        &StoredAgentAction::parse_list(&source.actions)
            .into_iter()
            .map(StoredAgentAction::without_secret)
            .collect::<Vec<_>>(),
    );
    let row = agents::create(
        tx,
        agents::NewAgent {
            space_id,
            role: &source.role,
            name: &name,
            description: &source.description,
            system_prompt: &source.system_prompt,
            model: &source.model,
            tools: &source.tools,
            skills: &source.skills,
            mcp_server_ids: &[],
            budget: Some(source.budget),
            conversation_starters: &source.conversation_starters,
            knowledge_collection_ids: &[],
            actions: &actions,
            created_by_user_id: user_id,
            visibility: "team",
        },
    )
    .await?;
    set_agent_catalog_listing(tx, row.id, Some(listing.id)).await?;
    record_installation(tx, space_id, row.id, listing, user_id).await?;
    record_install(tx, listing.id).await?;
    Ok(row)
}

/// Removes an Agent from the public catalog without deleting its listing row.
pub async fn unpublish(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
) -> Result<AgentListingRow> {
    let agent = agents::get(tx, agent_id).await?;
    if agent.space_id != space_id {
        return Err(StoreError::not_found("agent", agent_id));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentListingRow>(
        "UPDATE agent_listings
            SET published = false, updated_at = now()
          WHERE tenant_id = $1 AND agent_id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("agent_listing", agent_id))?;
    set_agent_catalog_listing(tx, agent_id, None).await?;
    Ok(row)
}

/// Unpublishes every listing owned by one space and clears catalog links.
pub async fn unpublish_all_for_space(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let unpublished = sqlx::query(
        "UPDATE agent_listings
            SET published = false, updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND published",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE agents
            SET catalog_listing_id = NULL
          WHERE tenant_id = $1
            AND space_id = $2
            AND catalog_listing_id IS NOT NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(unpublished)
}

/// Loads the listing managed by one source Agent, including unpublished rows.
pub async fn get_for_agent(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
) -> Result<Option<AgentListingRow>> {
    let agent = agents::get(tx, agent_id).await?;
    if agent.space_id != space_id {
        return Err(StoreError::not_found("agent", agent_id));
    }
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, AgentListingRow>(
        "SELECT *
           FROM agent_listings
          WHERE tenant_id = $1 AND agent_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Returns the installed Agent copy for one listing, when already installed.
pub async fn find_installed_agent(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    listing_id: AgentListingId,
) -> Result<Option<AgentRow>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, AgentRow>(
        "SELECT *
           FROM agents
          WHERE tenant_id = $1 AND space_id = $2 AND catalog_listing_id = $3
          ORDER BY created_at, id
          LIMIT 1",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(listing_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Marks a newly installed copy as belonging to a Store listing.
pub async fn set_agent_catalog_listing(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    listing_id: Option<AgentListingId>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE agents
            SET catalog_listing_id = $3
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(listing_id.map(AgentListingId::into_inner))
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("agent", agent_id));
    }
    Ok(())
}

/// Lists Store listing ids installed in one space.
pub async fn installed_listing_ids(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<HashSet<AgentListingId>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_scalar::<_, Uuid>(
        "SELECT catalog_listing_id
           FROM agents
          WHERE tenant_id = $1 AND space_id = $2 AND catalog_listing_id IS NOT NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(AgentListingId::new).collect())
}

/// Atomically increments the install counter of a published listing.
pub async fn record_install(
    tx: &mut TenantTx<'_>,
    listing_id: AgentListingId,
) -> Result<AgentListingRow> {
    let row = sqlx::query_as::<_, AgentListingRow>(
        "UPDATE agent_listings
            SET install_count = install_count + 1, updated_at = now()
          WHERE id = $1 AND published
         RETURNING *",
    )
    .bind(listing_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
    sqlx::query(
        "INSERT INTO agent_listing_metrics (listing_id, day, installs, runs)
         VALUES ($1, (now() AT TIME ZONE 'UTC')::date, 1, 0)
         ON CONFLICT (listing_id, day) DO UPDATE
            SET installs = agent_listing_metrics.installs + 1",
    )
    .bind(listing_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(row)
}

/// Adds or removes one personal favorite. Returns the resulting state.
pub async fn set_favorite(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    listing_id: AgentListingId,
    favorite: bool,
) -> Result<bool> {
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM agent_listings WHERE id = $1 AND published
         )",
    )
    .bind(listing_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    if !exists {
        return Err(StoreError::not_found("agent_listing", listing_id));
    }
    let tenant_id = tx.tenant_id();
    if favorite {
        sqlx::query(
            "INSERT INTO agent_store_favorites (tenant_id, user_id, listing_id)
             VALUES ($1, $2, $3)
             ON CONFLICT (tenant_id, user_id, listing_id) DO NOTHING",
        )
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .bind(listing_id.into_inner())
        .execute(tx.conn())
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM agent_store_favorites
              WHERE tenant_id = $1 AND user_id = $2 AND listing_id = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .bind(listing_id.into_inner())
        .execute(tx.conn())
        .await?;
    }
    Ok(favorite)
}

/// Lists the listing ids favorited by one user.
pub async fn list_favorite_ids(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
) -> Result<HashSet<AgentListingId>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_scalar::<_, Uuid>(
        "SELECT listing_id
           FROM agent_store_favorites
          WHERE tenant_id = $1 AND user_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(AgentListingId::new).collect())
}

fn listing_action_names(agent: &AgentRow) -> Vec<String> {
    StoredAgentAction::parse_list(&agent.actions)
        .into_iter()
        .map(|action| action.name)
        .collect()
}

async fn mcp_server_names(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[Uuid],
) -> Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let tenant_id = tx.tenant_id();
    sqlx::query_scalar::<_, String>(
        "SELECT name
           FROM mcp_servers
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = ANY($3)
          ORDER BY name",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(ids)
    .fetch_all(tx.conn())
    .await
    .map_err(Into::into)
}

impl Store {
    /// Searches published Agent Store listings inside one tenant.
    pub async fn list_agent_listings(
        &self,
        filter: AgentListingFilter<'_>,
    ) -> Result<Vec<AgentListingRow>> {
        let escaped = filter
            .query
            .trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let category = filter.category.unwrap_or_default();
        let limit = filter.limit.clamp(1, 50);
        let offset = filter.offset.max(0);
        let favorite_ids = filter
            .favorite_ids
            .map(|ids| ids.iter().map(|id| id.into_inner()).collect::<Vec<_>>());
        let sql = match filter.sort {
            AgentListingSort::Popular => {
                "SELECT *
                   FROM agent_listings
                  WHERE published
                    AND (name ILIKE $1 ESCAPE '\\'
                         OR description ILIKE $1 ESCAPE '\\'
                         OR creator_name ILIKE $1 ESCAPE '\\'
                         OR array_to_string(tags, ' ') ILIKE $1 ESCAPE '\\')
                    AND ($2 = '' OR category = $2)
                    AND ($5::uuid[] IS NULL OR id = ANY($5))
                    AND tenant_id = $6
                  ORDER BY install_count DESC, run_count DESC, published_at DESC, id
                  LIMIT $3 OFFSET $4"
            }
            AgentListingSort::Newest => {
                "SELECT *
                   FROM agent_listings
                  WHERE published
                    AND (name ILIKE $1 ESCAPE '\\'
                         OR description ILIKE $1 ESCAPE '\\'
                         OR creator_name ILIKE $1 ESCAPE '\\'
                         OR array_to_string(tags, ' ') ILIKE $1 ESCAPE '\\')
                    AND ($2 = '' OR category = $2)
                    AND ($5::uuid[] IS NULL OR id = ANY($5))
                    AND tenant_id = $6
                  ORDER BY published_at DESC, install_count DESC, id
                  LIMIT $3 OFFSET $4"
            }
        };
        sqlx::query_as::<_, AgentListingRow>(sql)
            .bind(pattern)
            .bind(category)
            .bind(limit)
            .bind(offset)
            .bind(favorite_ids)
            .bind(filter.tenant_id.into_inner())
            .fetch_all(&self.pool)
            .await
            .map_err(Into::into)
    }

    /// Loads one Store listing, including unpublished rows for management.
    pub async fn get_agent_listing(
        &self,
        listing_id: AgentListingId,
    ) -> Result<Option<AgentListingRow>> {
        sqlx::query_as::<_, AgentListingRow>("SELECT * FROM agent_listings WHERE id = $1")
            .bind(listing_id.into_inner())
            .fetch_optional(&self.pool)
            .await
            .map_err(Into::into)
    }

    /// Loads one published Store listing.
    pub async fn get_published_agent_listing(
        &self,
        listing_id: AgentListingId,
    ) -> Result<Option<AgentListingRow>> {
        sqlx::query_as::<_, AgentListingRow>(
            "SELECT * FROM agent_listings WHERE id = $1 AND published",
        )
        .bind(listing_id.into_inner())
        .fetch_optional(&self.pool)
        .await
        .map_err(Into::into)
    }

    /// Loads a published listing only when it belongs to the caller's
    /// organization. This is the access path used by the internal market.
    pub async fn get_internal_agent_listing(
        &self,
        tenant_id: TenantId,
        listing_id: AgentListingId,
    ) -> Result<Option<AgentListingRow>> {
        sqlx::query_as::<_, AgentListingRow>(
            "SELECT * FROM agent_listings
              WHERE tenant_id = $1 AND id = $2 AND published",
        )
        .bind(tenant_id.into_inner())
        .bind(listing_id.into_inner())
        .fetch_optional(&self.pool)
        .await
        .map_err(Into::into)
    }

    /// Lists daily installation and run metrics for one listing.
    pub async fn list_agent_listing_metrics(
        &self,
        listing_id: AgentListingId,
        since: NaiveDate,
    ) -> Result<Vec<AgentListingMetricRow>> {
        sqlx::query_as::<_, AgentListingMetricRow>(
            "SELECT day, installs, runs
               FROM agent_listing_metrics
              WHERE listing_id = $1 AND day >= $2
              ORDER BY day",
        )
        .bind(listing_id.into_inner())
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(Into::into)
    }
}
