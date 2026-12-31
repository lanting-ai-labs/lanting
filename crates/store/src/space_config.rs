//! Effective configuration of a space, including inherited parent values.

use lanting_types::{SpaceId, TenantId};

use crate::error::Result;
use crate::models::{McpServerRow, SkillRow, SpaceRow, SpaceSettingsRow, WorkspacePluginRow};
use crate::tx::TenantTx;
use crate::{integrations, spaces, workspace_plugins};

/// A space together with the configuration inherited from its ancestors.
pub struct EffectiveSpaceConfig {
    /// The requested space.
    pub space: SpaceRow,
    /// Ancestor chain root first, ending with `space`.
    pub ancestors: Vec<SpaceRow>,
    /// Effective settings after inheritance and child overrides.
    pub settings: SpaceSettingsRow,
    /// Effective MCP servers, child entries overriding parent names.
    pub mcp_servers: Vec<McpServerRow>,
    /// Effective skills, child entries overriding parent names.
    pub skills: Vec<SkillRow>,
    /// Effective workspace plugins, child entries overriding parent ids.
    pub plugins: Vec<WorkspacePluginRow>,
}

fn default_settings(tenant_id: TenantId, space_id: SpaceId) -> SpaceSettingsRow {
    SpaceSettingsRow {
        tenant_id,
        space_id,
        allowed_models: Vec::new(),
        allowed_ip_cidrs: Vec::new(),
        agent_store_browsing_enabled: true,
        agent_store_publishing_enabled: true,
        default_model: None,
        embedding_model: None,
        speech_model: None,
        transcription_model: None,
        workspace_instructions: String::new(),
        retention_days: None,
        run_quota_per_day: None,
        member_run_quota_per_day: None,
        legal_hold_enabled: false,
        legal_hold_reason: String::new(),
        legal_hold_updated_at: None,
        updated_at: chrono::Utc::now(),
    }
}

fn effective_chain(chain: &[SpaceRow]) -> &[SpaceRow] {
    // A space with inherit_from_parent=false starts a fresh configuration
    // branch; everything above it is ignored, while the branch root itself is
    // still included.
    let start = chain
        .iter()
        .rposition(|space| !space.inherit_from_parent)
        .unwrap_or(0);
    &chain[start..]
}

fn merge_settings(effective: &mut SpaceSettingsRow, own: &SpaceSettingsRow) {
    if !own.allowed_models.is_empty() {
        effective.allowed_models = own.allowed_models.clone();
    }
    if !own.allowed_ip_cidrs.is_empty() {
        effective.allowed_ip_cidrs = own.allowed_ip_cidrs.clone();
    }
    effective.agent_store_browsing_enabled &= own.agent_store_browsing_enabled;
    effective.agent_store_publishing_enabled &= own.agent_store_publishing_enabled;
    if own.default_model.is_some() {
        effective.default_model = own.default_model.clone();
    }
    if own.embedding_model.is_some() {
        effective.embedding_model = own.embedding_model.clone();
    }
    if own.speech_model.is_some() {
        effective.speech_model = own.speech_model.clone();
    }
    if own.transcription_model.is_some() {
        effective.transcription_model = own.transcription_model.clone();
    }
    if !own.workspace_instructions.trim().is_empty() {
        if !effective.workspace_instructions.trim().is_empty() {
            effective.workspace_instructions.push_str("\n\n");
        }
        effective
            .workspace_instructions
            .push_str(own.workspace_instructions.trim());
    }
    if own.retention_days.is_some() {
        effective.retention_days = own.retention_days;
    }
    if own.run_quota_per_day.is_some() {
        effective.run_quota_per_day = own.run_quota_per_day;
    }
    if own.member_run_quota_per_day.is_some() {
        effective.member_run_quota_per_day = own.member_run_quota_per_day;
    }
    if own.legal_hold_enabled {
        effective.legal_hold_enabled = true;
        effective.legal_hold_reason = own.legal_hold_reason.clone();
        effective.legal_hold_updated_at = own.legal_hold_updated_at;
    }
    if own.updated_at > effective.updated_at {
        effective.updated_at = own.updated_at;
    }
}

/// Resolves the effective settings of `space_id`.
pub async fn effective_space_settings(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let chain = spaces::ancestors(tx, space_id).await?;
    let chain = effective_chain(&chain);
    let mut effective = default_settings(tenant_id, space_id);
    for space in chain {
        let own = integrations::get_own_space_settings(tx, space.id).await?;
        merge_settings(&mut effective, &own);
    }
    effective.space_id = space_id;
    effective.tenant_id = tenant_id;
    Ok(effective)
}

/// Resolves MCP servers from the ancestor chain with child entries overriding
/// parent entries of the same name.
pub async fn effective_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<McpServerRow>> {
    let chain = spaces::ancestors(tx, space_id).await?;
    let chain = effective_chain(&chain);
    let mut result: Vec<McpServerRow> = Vec::new();
    for space in chain {
        for row in integrations::list_mcp_servers(tx, space.id).await? {
            if let Some(index) = result.iter().position(|item| item.name == row.name) {
                result[index] = row;
            } else {
                result.push(row);
            }
        }
    }
    Ok(result)
}

/// Worker view of effective MCP servers, including sealed credentials.
pub async fn worker_effective_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<integrations::WorkerMcpServer>> {
    let chain = spaces::ancestors(tx, space_id).await?;
    let chain = effective_chain(&chain);
    let mut result: Vec<integrations::WorkerMcpServer> = Vec::new();
    for space in chain {
        for row in integrations::worker_mcp_servers(tx, space.id).await? {
            if let Some(index) = result.iter().position(|item| item.row.name == row.row.name) {
                result[index] = row;
            } else {
                result.push(row);
            }
        }
    }
    Ok(result)
}

/// Resolves skills from the ancestor chain with child entries overriding
/// parent entries of the same name.
pub async fn effective_skills(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SkillRow>> {
    let chain = spaces::ancestors(tx, space_id).await?;
    let chain = effective_chain(&chain);
    let mut result: Vec<SkillRow> = Vec::new();
    for space in chain {
        for row in integrations::list_skills(tx, space.id).await? {
            if let Some(index) = result.iter().position(|item| item.name == row.name) {
                result[index] = row;
            } else {
                result.push(row);
            }
        }
    }
    Ok(result)
}

/// Resolves plugins from the ancestor chain with child entries overriding
/// parent entries of the same plugin id.
pub async fn effective_plugins(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<WorkspacePluginRow>> {
    let chain = spaces::ancestors(tx, space_id).await?;
    let chain = effective_chain(&chain);
    let mut result: Vec<WorkspacePluginRow> = Vec::new();
    for space in chain {
        for row in workspace_plugins::list(tx, space.id).await? {
            if let Some(index) = result
                .iter()
                .position(|item| item.plugin_id == row.plugin_id)
            {
                result[index] = row;
            } else {
                result.push(row);
            }
        }
    }
    Ok(result)
}

/// Resolves the complete effective team configuration of a space.
pub async fn effective_config(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<EffectiveSpaceConfig> {
    let ancestors = spaces::ancestors(tx, space_id).await?;
    let space = ancestors
        .last()
        .cloned()
        .ok_or_else(|| crate::error::StoreError::not_found("space", space_id))?;
    let settings = effective_space_settings(tx, space_id).await?;
    let mcp_servers = effective_mcp_servers(tx, space_id).await?;
    let skills = effective_skills(tx, space_id).await?;
    let plugins = effective_plugins(tx, space_id).await?;
    Ok(EffectiveSpaceConfig {
        space,
        ancestors,
        settings,
        mcp_servers,
        skills,
        plugins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn space(id: u128, parent: Option<u128>, inherit: bool) -> SpaceRow {
        SpaceRow {
            id: SpaceId::new(Uuid::from_u128(id)),
            tenant_id: TenantId::new(Uuid::from_u128(1)),
            name: format!("space-{id}"),
            description: String::new(),
            parent_space_id: parent.map(|value| SpaceId::new(Uuid::from_u128(value))),
            inherit_from_parent: inherit,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn effective_chain_includes_root_and_child_and_resets_on_opt_out() {
        let root = space(10, None, true);
        let parent = space(11, Some(10), true);
        let child = space(12, Some(11), true);
        let chain = vec![root.clone(), parent.clone(), child.clone()];
        assert_eq!(effective_chain(&chain).len(), 3);

        let mut opted_out = child.clone();
        opted_out.inherit_from_parent = false;
        let chain = vec![root, parent, opted_out];
        let effective = effective_chain(&chain);
        assert_eq!(effective.len(), 1);
        assert_eq!(effective[0].id, child.id);
    }

    #[test]
    fn merge_settings_keeps_parent_defaults_until_child_overrides() {
        let tenant = TenantId::new(Uuid::from_u128(1));
        let requested = SpaceId::new(Uuid::from_u128(12));
        let mut effective = default_settings(tenant, requested);
        effective.allowed_models = vec!["model-a".to_owned()];
        effective.default_model = Some("model-a".to_owned());
        effective.workspace_instructions = "parent rule".to_owned();
        let mut own = default_settings(tenant, requested);
        own.workspace_instructions = "child rule".to_owned();
        own.agent_store_browsing_enabled = false;
        merge_settings(&mut effective, &own);
        assert_eq!(effective.allowed_models, vec!["model-a".to_owned()]);
        assert_eq!(effective.default_model.as_deref(), Some("model-a"));
        assert_eq!(
            effective.workspace_instructions,
            "parent rule\n\nchild rule"
        );
        assert!(!effective.agent_store_browsing_enabled);
    }
}
