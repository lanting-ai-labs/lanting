//! Static checks over the SQL files.
//!
//! These tests need no database: they read the migration and the role
//! bootstrap script and assert the invariants the isolation model rests on, so
//! a regression shows up in CI without a Postgres instance.

/// Every migration, in the order `sqlx::migrate` applies them. The invariants
/// below are checked over the whole schema, not one file at a time, so a new
/// migration cannot add a table without the policies and indexes.
const MIGRATION: &str = concat!(
    include_str!("../migrations/0001_init.sql"),
    "\n",
    include_str!("../migrations/0002_projects_usage_credentials.sql"),
    "\n",
    include_str!("../migrations/0003_knowledge.sql"),
    "\n",
    include_str!("../migrations/0004_computers.sql"),
    "\n",
    include_str!("../migrations/0005_tool_approvals.sql"),
    "\n",
    include_str!("../migrations/0006_document_objects.sql"),
    "\n",
    include_str!("../migrations/0007_memories.sql"),
    "\n",
    include_str!("../migrations/0008_agents.sql"),
    "\n",
    include_str!("../migrations/0009_audit_events.sql"),
    "\n",
    include_str!("../migrations/0010_pat_tokens.sql"),
    "\n",
    include_str!("../migrations/0011_integrations_agent_runtime.sql"),
    "\n",
    include_str!("../migrations/0012_memory_embeddings.sql"),
    "\n",
    include_str!("../migrations/0013_workspace_identity.sql"),
    "\n",
    include_str!("../migrations/0014_user_preferences.sql"),
    "\n",
    include_str!("../migrations/0015_chatgpt_parity.sql"),
    "\n",
    include_str!("../migrations/0016_scheduled_tasks.sql"),
    "\n",
    include_str!("../migrations/0017_artifacts.sql"),
    "\n",
    include_str!("../migrations/0030_scim_directory.sql"),
    "\n",
    include_str!("../migrations/0031_legal_hold.sql"),
    "\n",
    include_str!("../migrations/0032_agent_builder.sql"),
    "\n",
    include_str!("../migrations/0033_agent_shares.sql"),
    "\n",
    include_str!("../migrations/0034_task_schedules.sql"),
    "\n",
    include_str!("../migrations/0035_run_actor.sql"),
    "\n",
    include_str!("../migrations/0036_mcp_user_oauth.sql"),
    "\n",
    include_str!("../migrations/0037_memory_user_scope.sql"),
    "\n",
    include_str!("../migrations/0038_agent_actions.sql"),
    "\n",
    include_str!("../migrations/0039_agent_action_oauth.sql"),
    "\n",
    include_str!("../migrations/0040_agent_store.sql"),
    "\n",
    include_str!("../migrations/0041_user_files.sql"),
    "\n",
    include_str!("../migrations/0042_agent_store_analytics.sql"),
    "\n",
    include_str!("../migrations/0043_builder_profiles.sql"),
    "\n",
    include_str!("../migrations/0044_space_run_quota.sql"),
    "\n",
    include_str!("../migrations/0045_project_shares.sql"),
    "\n",
    include_str!("../migrations/0046_artifact_shares.sql"),
    "\n",
    include_str!("../migrations/0047_project_collaboration.sql"),
    "\n",
    include_str!("../migrations/0048_memory_sources.sql"),
    "\n",
    include_str!("../migrations/0049_session_drafts.sql"),
    "\n",
    include_str!("../migrations/0050_artifact_export_tokens.sql"),
    "\n",
    include_str!("../migrations/0051_saml_sso.sql"),
    "\n",
    include_str!("../migrations/0052_user_file_video.sql"),
    "\n",
    include_str!("../migrations/0053_artifact_comments.sql"),
    "\n",
    include_str!("../migrations/0054_artifact_presentations.sql"),
    "\n",
    include_str!("../migrations/0055_task_webhooks.sql"),
    "\n",
    include_str!("../migrations/0056_task_shares.sql"),
    "\n",
    include_str!("../migrations/0057_sites.sql"),
    "\n",
    include_str!("../migrations/0058_public_profiles.sql"),
    "\n",
    include_str!("../migrations/0059_locked_chats.sql"),
    "\n",
    include_str!("../migrations/0060_mcp_multi_account_oauth.sql"),
    "\n",
    include_str!("../migrations/0061_locked_chat_mutation.sql"),
    "\n",
    include_str!("../migrations/0062_github_connections.sql"),
    "\n",
    include_str!("../migrations/0063_agent_hooks.sql"),
    "\n",
    include_str!("../migrations/0064_agent_command_hooks.sql"),
    "\n",
    include_str!("../migrations/0065_service_accounts.sql"),
    "\n",
    include_str!("../migrations/0066_environment_profiles.sql"),
    "\n",
    include_str!("../migrations/0067_environment_secrets.sql"),
    "\n",
    include_str!("../migrations/0068_member_run_quota.sql"),
    "\n",
    include_str!("../migrations/0069_workspace_domains.sql"),
    "\n",
    include_str!("../migrations/0070_workspace_ip_allowlist.sql"),
    "\n",
    include_str!("../migrations/0071_audit_webhook_streaming.sql"),
    "\n",
    include_str!("../migrations/0072_agent_store_policy.sql"),
    "\n",
    include_str!("../migrations/0073_workspace_defaults.sql"),
    "\n",
    include_str!("../migrations/0074_file_exports.sql"),
    "\n",
    include_str!("../migrations/0075_group_chat_reads.sql"),
    "\n",
    include_str!("../migrations/0076_space_hierarchy_local_auth.sql"),
    "\n",
    include_str!("../migrations/0077_workspace_plugin_manifest.sql"),
    "\n",
    include_str!("../migrations/0078_model_configs.sql"),
    "\n",
    include_str!("../migrations/0079_gitlab_connections.sql"),
    "\n",
    include_str!("../migrations/0080_connectors.sql"),
    "\n",
    include_str!("../migrations/0081_project_sources_and_connection_urls.sql"),
    "\n",
    include_str!("../migrations/0082_workspace_model_settings.sql"),
    "\n",
    include_str!("../migrations/0083_agent_workspace_profiles.sql"),
    "\n",
    include_str!("../migrations/0084_plans_and_goals.sql"),
    "\n",
    include_str!("../migrations/0085_backfill_exact_model_references.sql"),
    "\n",
    include_str!("../migrations/0086_platform_product_upgrade.sql"),
    "\n",
    include_str!("../migrations/0087_platform_admin_directory_rls.sql"),
);
const BOOTSTRAP: &str = include_str!("../sql/bootstrap_roles.sql");
const FILE_EXPORTS: &str = include_str!("../src/file_exports.rs");

/// Tables that must be protected by row level security.
const TENANT_SCOPED_TABLES: &[&str] = &[
    "spaces",
    "memberships",
    "api_keys",
    "projects",
    "sessions",
    "messages",
    "runs",
    "run_steps",
    "run_events",
    "usage_records",
    "provider_credentials",
    "collections",
    "documents",
    "chunks",
    "computers",
    "tool_approvals",
    "memories",
    "agents",
    "audit_events",
    "mcp_servers",
    "skills",
    "space_settings",
    "session_summaries",
    "oidc_identities",
    "invitations",
    "message_feedback",
    "scheduled_tasks",
    "artifacts",
    "artifact_comments",
    "scim_users",
    "agent_versions",
    "mcp_user_oauth",
    "agent_action_oauth_tokens",
    "user_files",
    "agent_store_favorites",
    "project_members",
    "session_drafts",
    "session_read_cursors",
    "mcp_user_oauth_accounts",
    "github_connections",
    "gitlab_connections",
    "agent_hooks",
    "service_accounts",
    "environment_profiles",
    "environment_secrets",
    "workspace_domains",
    "audit_webhooks",
    "audit_webhook_deliveries",
    "workspace_plugins",
    "model_configs",
    "plans",
    "plan_steps",
    "goals",
    "goal_steps",
    "goal_events",
    "local_devices",
    "local_workspace_grants",
    "local_executor_jobs",
    "connector_bots",
    "connector_identities",
    "connector_sessions",
    "connector_events",
    "skill_revisions",
    "skill_files",
    "agent_listing_versions",
    "agent_installations",
];

/// Global tables: `tenants` is readable per tenant, `users` is shared, and
/// share links / PATs are looked up by an unguessable token before any tenant
/// is known.
const GLOBAL_TABLES: &[&str] = &[
    "tenants",
    "users",
    "pat_tokens",
    "session_shares",
    "agent_shares",
    "project_shares",
    "artifact_shares",
    "artifact_export_tokens",
    "file_export_tokens",
    "saml_assertions",
    "saml_auth_requests",
    "saml_auth_codes",
    "agent_action_oauth_states",
    "agent_listings",
    "agent_listing_metrics",
    "builder_profiles",
    "task_webhooks",
    "task_shares",
    "sites",
    "public_profiles",
    "public_profile_sites",
    "locked_chat_pins",
    "locked_chat_unlocks",
    "service_account_tokens",
    "local_credentials",
    "auth_sessions",
    "platform_admins",
    "platform_admin_emails",
    "connector_oauth_states",
    "platform_audit_events",
    "model_services",
];

/// Indexes that are allowed to not lead with `tenant_id`.
///
/// Both entries are the mandated idempotency keys: a step is unique per
/// `(run_id, step_index)` and an event sequence is unique per `(run_id, seq)`.
/// Everything else must lead with `tenant_id` so it can serve the row level
/// security predicate.
const INDEX_WHITELIST: &[(&str, &str)] = &[
    (
        "run_steps_run_id_step_index_key",
        "idempotency key (run_id, step_index)",
    ),
    ("run_events_run_id_seq_key", "idempotency key (run_id, seq)"),
    (
        "chunks_embedding_hnsw_idx",
        "pgvector HNSW index over a single column; the tenant predicate is a filter on top (ADR 0009)",
    ),
    (
        "chunks_tsv_gin_idx",
        "GIN index over the tsvector column; the tenant predicate is a filter on top (ADR 0009)",
    ),
    (
        "memories_embedding_hnsw_idx",
        "pgvector HNSW index over a single column; tenant isolation is enforced by RLS",
    ),
    (
        "agent_listings_discovery_idx",
        "public cross-tenant Agent Store catalog ordering; only public listing metadata is stored",
    ),
    (
        "platform_audit_events_created_idx",
        "deployment-level administrator audit stream is global",
    ),
];

/// The predicate every tenant scoped policy must use.
const TENANT_PREDICATE: &str = "tenant_id = current_setting('app.tenant_id')::uuid";

/// Drops `--` line comments so assertions only look at executable SQL.
fn strip_comments(sql: &str) -> String {
    sql.lines()
        .map(|line| match line.find("--") {
            Some(index) => &line[..index],
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits a script into whitespace normalised statements.
fn statements(sql: &str) -> Vec<String> {
    strip_comments(sql)
        .split(';')
        .map(|statement| statement.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|statement| !statement.is_empty())
        .collect()
}

/// `(index name, column list)` of a `CREATE [UNIQUE] INDEX` statement.
fn parse_index(statement: &str) -> Option<(String, String)> {
    let rest = statement
        .strip_prefix("CREATE UNIQUE INDEX ")
        .or_else(|| statement.strip_prefix("CREATE INDEX "))?;
    let (name, tail) = rest.split_once(" ON ")?;
    let start = tail.find('(')?;
    let end = start + tail[start..].find(')')?;

    Some((name.to_owned(), tail[start + 1..end].to_owned()))
}

/// `(policy name, table, body)` of a `CREATE POLICY` statement.
fn parse_policy(statement: &str) -> Option<(String, String, String)> {
    let rest = statement.strip_prefix("CREATE POLICY ")?;
    let (name, tail) = rest.split_once(" ON ")?;
    let (table, body) = tail.split_once(' ')?;

    Some((name.to_owned(), table.to_owned(), body.to_owned()))
}

/// `(table, body)` of a `CREATE TABLE` statement.
fn parse_table(statement: &str) -> Option<(String, String)> {
    let rest = statement.strip_prefix("CREATE TABLE ")?;
    let (table, body) = rest.split_once(" (")?;

    Some((table.to_owned(), body.to_owned()))
}

#[test]
fn every_tenant_scoped_table_enables_and_forces_row_level_security() {
    let statements = statements(MIGRATION);

    for table in TENANT_SCOPED_TABLES {
        assert!(
            statements.contains(&format!("ALTER TABLE {table} ENABLE ROW LEVEL SECURITY")),
            "{table} must ENABLE ROW LEVEL SECURITY"
        );
        assert!(
            statements.contains(&format!("ALTER TABLE {table} FORCE ROW LEVEL SECURITY")),
            "{table} must FORCE ROW LEVEL SECURITY, otherwise the table owner bypasses the policies"
        );
    }
}

#[test]
fn every_tenant_scoped_table_has_a_policy_with_using_and_with_check() {
    let policies: Vec<(String, String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_policy(statement))
        .collect();

    for table in TENANT_SCOPED_TABLES {
        let (_, _, body) = policies
            .iter()
            .find(|(_, policy_table, _)| policy_table == table)
            .unwrap_or_else(|| panic!("{table} must have a CREATE POLICY"));

        assert!(
            body.contains(&format!("USING ({TENANT_PREDICATE})")),
            "{table} policy must filter reads on `{TENANT_PREDICATE}`"
        );
        assert!(
            body.contains(&format!("WITH CHECK ({TENANT_PREDICATE})")),
            "{table} policy must filter writes on `{TENANT_PREDICATE}`"
        );
    }
}

#[test]
fn the_tenants_policy_only_exposes_the_current_tenant_row() {
    let policies: Vec<(String, String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_policy(statement))
        .collect();

    let (_, _, body) = policies
        .iter()
        .find(|(_, table, _)| table == "tenants")
        .expect("tenants must have a CREATE POLICY");

    assert!(
        body.contains("USING (id = current_setting('app.tenant_id')::uuid)"),
        "the tenants policy must match on the tenant id"
    );
}

#[test]
fn users_is_a_global_table_without_row_level_security() {
    let statements = statements(MIGRATION);

    assert!(
        !statements
            .iter()
            .any(|statement| statement.contains("ROW LEVEL SECURITY")
                && statement.contains("ALTER TABLE users ")),
        "users is global: a tenant predicate would break the login lookup by email"
    );
    // The decision is documented in the migration itself.
    assert!(
        MIGRATION.contains("`users` deliberately has NO row level security"),
        "the migration must explain why users has no row level security"
    );
}

#[test]
fn project_collaboration_uses_restrictive_acl_policies() {
    let sql = statements(MIGRATION);
    for policy in [
        "projects_acl_select",
        "projects_acl_update",
        "sessions_project_acl",
        "collections_project_acl",
        "documents_project_acl",
        "messages_project_acl",
        "runs_project_acl",
        "artifacts_project_acl",
        "memories_project_acl",
        "session_drafts_project_acl",
        "sessions_locked_select",
        "sessions_locked_update",
        "sessions_locked_delete",
    ] {
        assert!(
            sql.iter().any(|statement| {
                statement.contains(&format!("CREATE POLICY {policy}"))
                    && statement.contains(" AS RESTRICTIVE ")
            }),
            "{policy} must be a restrictive project ACL policy"
        );
    }
    assert!(
        sql.iter()
            .any(|statement| statement.contains("CREATE FUNCTION app_project_write_access"))
    );
    assert!(
        sql.iter()
            .any(|statement| statement.contains("app_session_write_access(session_id)"))
    );
}

#[test]
fn every_table_is_created_exactly_once() {
    let tables: Vec<String> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement).map(|(table, _)| table))
        .collect();

    for table in TENANT_SCOPED_TABLES.iter().chain(GLOBAL_TABLES) {
        assert_eq!(
            tables.iter().filter(|created| *created == table).count(),
            1,
            "{table} must be created exactly once"
        );
    }
    assert_eq!(tables.len(), 97, "unexpected extra table in the migration");
}

#[test]
fn file_export_tokens_has_the_expected_shape_and_index() {
    let statements = statements(MIGRATION);
    let bodies: Vec<(String, String)> = statements
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();
    let (_, body) = bodies
        .iter()
        .find(|(created, _)| created == "file_export_tokens")
        .expect("file_export_tokens must be created");

    for column in [
        "id uuid PRIMARY KEY",
        "tenant_id uuid NOT NULL REFERENCES tenants (id) ON DELETE CASCADE",
        "space_id uuid NOT NULL REFERENCES spaces (id) ON DELETE CASCADE",
        "file_id uuid NOT NULL REFERENCES user_files (id) ON DELETE CASCADE",
        "created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL",
        "token_hash text NOT NULL UNIQUE",
        "expires_at timestamptz NOT NULL",
        "created_at timestamptz NOT NULL DEFAULT now()",
    ] {
        assert!(
            body.contains(column),
            "file_export_tokens must carry `{column}`; body was: {body}"
        );
    }

    let indexes: Vec<(String, String)> = statements
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();
    let columns = indexes
        .iter()
        .find(|(name, _)| name == "file_export_tokens_tenant_file_created_idx")
        .map(|(_, columns)| columns.as_str())
        .expect("file_export_tokens_tenant_file_created_idx must exist");
    assert_eq!(
        columns, "tenant_id, file_id, created_at DESC",
        "file export lookup needs (file_id, created_at) under tenant_id"
    );
}

#[test]
fn session_read_cursors_has_the_expected_shape_indexes_and_policies() {
    let statements = statements(MIGRATION);
    let bodies: Vec<(String, String)> = statements
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();
    let (_, body) = bodies
        .iter()
        .find(|(created, _)| created == "session_read_cursors")
        .expect("session_read_cursors must be created");

    for column in [
        "id uuid PRIMARY KEY",
        "tenant_id uuid NOT NULL REFERENCES tenants (id) ON DELETE CASCADE",
        "space_id uuid NOT NULL REFERENCES spaces (id) ON DELETE CASCADE",
        "session_id uuid NOT NULL REFERENCES sessions (id) ON DELETE CASCADE",
        "user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE",
        "last_read_message_id uuid NOT NULL REFERENCES messages (id) ON DELETE CASCADE",
        "read_at timestamptz NOT NULL DEFAULT now()",
    ] {
        assert!(
            body.contains(column),
            "session_read_cursors must carry `{column}`; body was: {body}"
        );
    }

    let indexes: Vec<(String, String)> = statements
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();
    let columns_of = |name: &str| -> String {
        indexes
            .iter()
            .find(|(index, _)| index == name)
            .unwrap_or_else(|| panic!("index {name} must exist"))
            .1
            .clone()
    };
    assert_eq!(
        columns_of("session_read_cursors_session_user_key"),
        "tenant_id, session_id, user_id",
        "each participant has one read cursor per group session"
    );
    assert_eq!(
        columns_of("session_read_cursors_tenant_session_read_idx"),
        "tenant_id, session_id, read_at DESC",
        "listing read cursors needs (session_id, read_at DESC) under tenant_id"
    );
    assert!(
        statements.iter().any(|statement| {
            statement
                == "CREATE UNIQUE INDEX session_read_cursors_session_user_key ON session_read_cursors (tenant_id, session_id, user_id)"
        }),
        "the per-participant cursor key must be enforced by a unique index"
    );

    for table_state in ["ENABLE", "FORCE"] {
        assert!(
            statements.contains(&format!(
                "ALTER TABLE session_read_cursors {table_state} ROW LEVEL SECURITY"
            )),
            "session_read_cursors must {table_state} ROW LEVEL SECURITY"
        );
    }

    let policies: Vec<(String, String, String)> = statements
        .iter()
        .filter_map(|statement| parse_policy(statement))
        .collect();
    let body_of = |name: &str| -> String {
        policies
            .iter()
            .find(|(policy, _, _)| policy == name)
            .unwrap_or_else(|| panic!("policy {name} must exist"))
            .2
            .clone()
    };

    let tenant_policy = body_of("session_read_cursors_tenant_isolation");
    assert!(tenant_policy.contains(&format!("USING ({TENANT_PREDICATE})")));
    assert!(tenant_policy.contains(&format!("WITH CHECK ({TENANT_PREDICATE})")));

    let project_acl = body_of("session_read_cursors_project_acl");
    assert!(project_acl.starts_with("AS RESTRICTIVE FOR ALL"));
    assert!(project_acl.contains("USING (app_session_read_access(session_id))"));
    assert!(project_acl.contains("WITH CHECK (app_session_write_access(session_id))"));

    let project_acl_delete = body_of("session_read_cursors_project_acl_delete");
    assert!(project_acl_delete.starts_with("AS RESTRICTIVE FOR DELETE"));
    assert!(project_acl_delete.contains("USING (app_session_write_access(session_id))"));
}

#[test]
fn file_export_creation_filters_on_file_ownership() {
    let source = FILE_EXPORTS
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        source.contains(
            "INSERT INTO file_export_tokens (id, tenant_id, space_id, file_id, \
             created_by_user_id, token_hash, expires_at) SELECT $1, tenant_id, \
             space_id, id, $5, $6, $7 FROM user_files WHERE tenant_id = $2 AND \
             space_id = $3 AND id = $4 AND user_id = $5 RETURNING *"
        ),
        "file export creation must insert from user_files only after filtering \
         on tenant_id, space_id, file id, and user_id"
    );
}

#[test]
fn tenant_scoped_tables_carry_a_not_null_tenant_id() {
    let bodies: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();

    for table in TENANT_SCOPED_TABLES {
        let (_, body) = bodies
            .iter()
            .find(|(created, _)| created == table)
            .unwrap_or_else(|| panic!("{table} must be created"));
        assert!(
            body.contains("tenant_id uuid NOT NULL"),
            "{table} must carry a `tenant_id uuid NOT NULL` column"
        );
    }
}

#[test]
fn usage_records_carries_the_accounting_columns() {
    let bodies: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();

    let (_, body) = bodies
        .iter()
        .find(|(created, _)| created == "usage_records")
        .expect("usage_records must be created");

    for column in [
        "id uuid PRIMARY KEY",
        "space_id uuid NOT NULL",
        "session_id uuid NOT NULL",
        "run_id uuid NOT NULL",
        "provider text NOT NULL",
        "model text NOT NULL",
        "input_tokens bigint NOT NULL",
        "output_tokens bigint NOT NULL",
        "created_at timestamptz NOT NULL",
    ] {
        assert!(
            body.contains(column),
            "usage_records must carry `{column}`; body was: {body}"
        );
    }
}

#[test]
fn provider_credentials_stores_ciphertext_and_a_nonce_only() {
    let bodies: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();

    let (_, body) = bodies
        .iter()
        .find(|(created, _)| created == "provider_credentials")
        .expect("provider_credentials must be created");

    for column in [
        "space_id uuid NOT NULL",
        "provider text NOT NULL",
        "label text NOT NULL",
        "ciphertext bytea NOT NULL",
        "nonce bytea NOT NULL",
        "created_at timestamptz NOT NULL",
        "revoked_at timestamptz",
    ] {
        assert!(
            body.contains(column),
            "provider_credentials must carry `{column}`; body was: {body}"
        );
    }

    // The plaintext key must never be a column of the table.
    for forbidden in ["api_key", "plaintext", "secret text"] {
        assert!(
            !body.contains(forbidden),
            "provider_credentials must not store `{forbidden}` in the clear"
        );
    }
}

#[test]
fn every_index_leads_with_tenant_id_or_is_whitelisted() {
    let indexes: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();

    assert!(!indexes.is_empty(), "the migration must create indexes");

    for (name, columns) in &indexes {
        if INDEX_WHITELIST
            .iter()
            .any(|(allowed, _)| *allowed == name.as_str())
        {
            continue;
        }
        assert!(
            columns.contains("tenant_id"),
            "index {name} on ({columns}) must lead with tenant_id, or be added to INDEX_WHITELIST"
        );
        let first = columns.split(',').next().unwrap_or_default().trim();
        assert_eq!(
            first, "tenant_id",
            "index {name} must LEAD with tenant_id, not just contain it"
        );
    }
}

#[test]
fn hot_path_indexes_exist() {
    let indexes: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();
    let columns_of = |name: &str| -> String {
        indexes
            .iter()
            .find(|(index, _)| index == name)
            .unwrap_or_else(|| panic!("index {name} must exist"))
            .1
            .clone()
    };

    assert_eq!(
        columns_of("run_events_run_id_seq_key"),
        "run_id, seq",
        "the event log needs its (run_id, seq) idempotency key"
    );
    assert_eq!(
        columns_of("sessions_tenant_space_updated_idx"),
        "tenant_id, space_id, updated_at DESC",
        "the session sidebar needs (tenant_id, space_id, updated_at desc)"
    );
    assert_eq!(
        columns_of("messages_tenant_session_created_idx"),
        "tenant_id, session_id, created_at",
        "replaying a session needs (session_id, created_at) under tenant_id"
    );
    assert_eq!(
        columns_of("usage_records_tenant_space_created_idx"),
        "tenant_id, space_id, created_at DESC",
        "the usage summary and the daily quota need (space_id, created_at) under tenant_id"
    );
    assert_eq!(
        columns_of("provider_credentials_tenant_space_idx"),
        "tenant_id, space_id, created_at DESC",
        "listing credentials needs (space_id, created_at) under tenant_id"
    );
}

#[test]
fn knowledge_tables_carry_the_expected_columns() {
    let bodies: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();
    let body_of = |table: &str| -> String {
        bodies
            .iter()
            .find(|(created, _)| created == table)
            .unwrap_or_else(|| panic!("{table} must be created"))
            .1
            .clone()
    };

    let collections = body_of("collections");
    for column in [
        "id uuid PRIMARY KEY",
        "space_id uuid NOT NULL",
        "name text NOT NULL",
        "created_at timestamptz NOT NULL",
    ] {
        assert!(
            collections.contains(column),
            "collections must carry `{column}`; body was: {collections}"
        );
    }

    let documents = body_of("documents");
    for column in [
        "id uuid PRIMARY KEY",
        "space_id uuid NOT NULL",
        "collection_id uuid",
        "name text NOT NULL",
        "mime text NOT NULL",
        "byte_size bigint NOT NULL",
        "content text NOT NULL",
        "status text NOT NULL",
        "error text",
        "created_at timestamptz NOT NULL",
        "updated_at timestamptz NOT NULL",
    ] {
        assert!(
            documents.contains(column),
            "documents must carry `{column}`; body was: {documents}"
        );
    }
    for status in ["'pending'", "'indexing'", "'ready'", "'failed'"] {
        assert!(
            documents.contains(status),
            "documents.status must accept {status}"
        );
    }

    let chunks = body_of("chunks");
    for column in [
        "id uuid PRIMARY KEY",
        "space_id uuid NOT NULL",
        "document_id uuid NOT NULL",
        "chunk_index integer NOT NULL",
        "content text NOT NULL",
        "page integer",
        "char_offset integer NOT NULL",
        "embedding vector(1536)",
        "tsv tsvector",
        "created_at timestamptz NOT NULL",
    ] {
        assert!(
            chunks.contains(column),
            "chunks must carry `{column}`; body was: {chunks}"
        );
    }

    // The embedding has to stay nullable: a chunk of a document whose
    // embedding failed is still searchable through `tsv`.
    assert!(
        !chunks.contains("embedding vector(1536) NOT NULL"),
        "chunks.embedding must be nullable so a failed embedding does not lose the chunk"
    );
}

#[test]
fn knowledge_indexes_exist() {
    let indexes: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();
    let columns_of = |name: &str| -> String {
        indexes
            .iter()
            .find(|(index, _)| index == name)
            .unwrap_or_else(|| panic!("index {name} must exist"))
            .1
            .clone()
    };

    assert_eq!(
        columns_of("collections_tenant_space_name_key"),
        "tenant_id, space_id, name",
        "collection names are unique per space"
    );
    assert_eq!(
        columns_of("documents_tenant_space_status_idx"),
        "tenant_id, space_id, status",
        "the worker polls pending documents by (space, status)"
    );
    assert_eq!(
        columns_of("chunks_tenant_document_chunk_key"),
        "tenant_id, document_id, chunk_index",
        "chunks are keyed by (document, chunk_index) under tenant_id"
    );
    assert!(
        columns_of("chunks_embedding_hnsw_idx").contains("embedding vector_cosine_ops"),
        "the dense index must be an HNSW index over vector_cosine_ops"
    );
    assert!(
        columns_of("chunks_tsv_gin_idx").contains("tsv"),
        "the lexical index must be a GIN index over tsv"
    );

    // The unique index is declared UNIQUE: the idempotency key has to be
    // enforced by the database, not by the caller.
    let statements = statements(MIGRATION);
    let has_statement = |expected: &str| statements.iter().any(|statement| statement == expected);
    assert!(
        has_statement(
            "CREATE UNIQUE INDEX chunks_tenant_document_chunk_key ON chunks (tenant_id, document_id, chunk_index)"
        ),
        "chunks (tenant_id, document_id, chunk_index) must be a UNIQUE index"
    );
    assert!(
        has_statement("CREATE EXTENSION IF NOT EXISTS vector"),
        "the knowledge migration must enable pgvector"
    );
}

#[test]
fn computers_carry_the_expected_columns_and_state_machine() {
    let bodies: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_table(statement))
        .collect();
    let body_of = |table: &str| -> String {
        bodies
            .iter()
            .find(|(created, _)| created == table)
            .unwrap_or_else(|| panic!("{table} must be created"))
            .1
            .clone()
    };

    let computers = body_of("computers");
    for column in [
        "id uuid PRIMARY KEY",
        "space_id uuid NOT NULL",
        "owner_user_id uuid NOT NULL",
        "name text NOT NULL",
        "image text NOT NULL",
        "state text NOT NULL",
        "cpu_limit integer NOT NULL",
        "memory_mb integer NOT NULL",
        "volume_key text NOT NULL",
        "expires_at timestamptz",
        "created_at timestamptz NOT NULL",
        "updated_at timestamptz NOT NULL",
    ] {
        assert!(
            computers.contains(column),
            "computers must carry `{column}`; body was: {computers}"
        );
    }
    for state in [
        "'provisioning'",
        "'ready'",
        "'idle'",
        "'suspended'",
        "'destroyed'",
    ] {
        assert!(
            computers.contains(state),
            "computers.state must accept {state}"
        );
    }
}

#[test]
fn computer_indexes_exist() {
    let indexes: Vec<(String, String)> = statements(MIGRATION)
        .iter()
        .filter_map(|statement| parse_index(statement))
        .collect();
    let columns_of = |name: &str| -> String {
        indexes
            .iter()
            .find(|(index, _)| index == name)
            .unwrap_or_else(|| panic!("index {name} must exist"))
            .1
            .clone()
    };

    assert_eq!(
        columns_of("computers_tenant_space_state_idx"),
        "tenant_id, space_id, state",
        "listing and quota count need (space_id, state) under tenant_id"
    );
    assert_eq!(
        columns_of("computers_tenant_owner_idx"),
        "tenant_id, owner_user_id",
        "listing a user's computers needs (owner_user_id) under tenant_id"
    );
}

#[test]
fn the_app_role_cannot_bypass_row_level_security() {
    let sql = strip_comments(BOOTSTRAP);

    assert!(
        sql.contains("NOBYPASSRLS"),
        "the bootstrap script must deny BYPASSRLS explicitly"
    );

    // Every occurrence of the attribute must be the negated form.
    for (index, _) in sql.match_indices("BYPASSRLS") {
        assert!(
            index >= 2 && &sql[index - 2..index] == "NO",
            "unexpected BYPASSRLS attribute in: {}",
            &sql[index.saturating_sub(40)..index + 9]
        );
    }

    assert!(
        sql.contains("CREATE ROLE lanting_owner NOLOGIN"),
        "migrations run as a NOLOGIN owner role"
    );
    assert!(
        sql.contains("CREATE ROLE lanting_app LOGIN NOSUPERUSER"),
        "the application role logs in but is not a superuser"
    );
    assert!(
        sql.contains(
            "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO lanting_app"
        ),
        "the application role needs DML grants on the tables"
    );
    assert!(
        sql.contains("ON ALL SEQUENCES IN SCHEMA public TO lanting_app"),
        "the application role needs grants on the sequences behind bigserial"
    );
    assert!(
        !sql.to_uppercase().contains("OWNER TO LANTING_APP"),
        "the application role must not own any table"
    );
}
