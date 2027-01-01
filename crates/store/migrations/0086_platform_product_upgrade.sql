-- Platform administration, local execution, unified model services, Feishu
-- bots, skill bundles and versioned internal Agent installations.
--
-- This is an expand migration. Existing tables and selectors remain readable
-- while the application moves to the new resources.

CREATE TABLE platform_admins (
    user_id    uuid        PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    granted_by uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Bootstrap can run before the first user has signed in through OIDC. This
-- email grant becomes effective as soon as that account exists.
CREATE TABLE platform_admin_emails (
    email      text        PRIMARY KEY,
    granted_by uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform_audit_events (
    id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id    uuid        REFERENCES users (id) ON DELETE SET NULL,
    tenant_id  uuid        REFERENCES tenants (id) ON DELETE SET NULL,
    space_id   uuid        REFERENCES spaces (id) ON DELETE SET NULL,
    action     text        NOT NULL,
    resource   text        NOT NULL DEFAULT '',
    metadata   jsonb       NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX platform_audit_events_created_idx
    ON platform_audit_events (created_at DESC);

-- Owner and admin were two names for the same space-level manager. New writes
-- use admin; owner stays in the constraint only for rolling upgrades.
UPDATE memberships SET role = 'admin' WHERE role = 'owner';
UPDATE invitations SET role = 'admin' WHERE role = 'owner';

CREATE TABLE local_devices (
    id               uuid        PRIMARY KEY,
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id          uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name             text        NOT NULL,
    platform         text        NOT NULL CHECK (platform IN ('linux', 'macos', 'windows')),
    executor_version text        NOT NULL DEFAULT '',
    token_hash       text        NOT NULL UNIQUE,
    capabilities     jsonb       NOT NULL DEFAULT '{}'::jsonb,
    status           text        NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'revoked')),
    last_seen_at     timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now(),
    revoked_at       timestamptz
);

CREATE INDEX local_devices_tenant_user_idx
    ON local_devices (tenant_id, user_id, status, last_seen_at DESC);

CREATE TABLE local_workspace_grants (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    device_id   uuid        NOT NULL REFERENCES local_devices (id) ON DELETE CASCADE,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    space_id    uuid        REFERENCES spaces (id) ON DELETE CASCADE,
    label       text        NOT NULL,
    path_hash   text        NOT NULL,
    access      text        NOT NULL DEFAULT 'read_write'
        CHECK (access IN ('read', 'read_write')),
    created_at  timestamptz NOT NULL DEFAULT now(),
    revoked_at  timestamptz
);

CREATE INDEX local_workspace_grants_device_idx
    ON local_workspace_grants (tenant_id, device_id, user_id)
    WHERE revoked_at IS NULL;

CREATE TABLE local_executor_jobs (
    id                uuid        PRIMARY KEY,
    tenant_id         uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id          uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    device_id         uuid        NOT NULL REFERENCES local_devices (id) ON DELETE CASCADE,
    user_id           uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    run_id            uuid        REFERENCES runs (id) ON DELETE SET NULL,
    permission_mode   text        NOT NULL
        CHECK (permission_mode IN ('request', 'approve_for_me', 'full_access')),
    execution_target  text        NOT NULL
        CHECK (execution_target IN ('local_sandbox', 'local_host')),
    operation         jsonb       NOT NULL,
    status            text        NOT NULL DEFAULT 'queued'
        CHECK (status IN (
            'queued', 'leased', 'waiting_approval', 'running',
            'completed', 'failed', 'cancelled'
        )),
    lease_owner       text,
    lease_expires_at  timestamptz,
    result            jsonb,
    error             jsonb,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    finished_at       timestamptz,
    CONSTRAINT local_executor_permission_target CHECK (
        (permission_mode = 'full_access' AND execution_target = 'local_host')
        OR
        (permission_mode IN ('request', 'approve_for_me')
         AND execution_target = 'local_sandbox')
    )
);

CREATE INDEX local_executor_jobs_device_queue_idx
    ON local_executor_jobs (tenant_id, device_id, status, created_at)
    WHERE status IN ('queued', 'leased');

-- One encrypted service record replaces team/personal model_configs and
-- provider_credentials. A platform service has no tenant; all other rows are
-- tenant scoped.
CREATE TABLE model_services (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        REFERENCES spaces (id) ON DELETE CASCADE,
    user_id            uuid        REFERENCES users (id) ON DELETE CASCADE,
    scope              text        NOT NULL
        CHECK (scope IN ('platform', 'team', 'personal')),
    name               text        NOT NULL,
    provider           text        NOT NULL DEFAULT 'openai-compat',
    base_url           text        NOT NULL DEFAULT '',
    api_key_ciphertext bytea       NOT NULL,
    api_key_nonce      bytea       NOT NULL,
    models             jsonb       NOT NULL DEFAULT '[]'::jsonb,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    revoked_at         timestamptz,
    CONSTRAINT model_services_scope_owner CHECK (
        (scope = 'platform' AND tenant_id IS NULL AND space_id IS NULL AND user_id IS NULL)
        OR
        (scope = 'team' AND tenant_id IS NOT NULL AND space_id IS NOT NULL AND user_id IS NULL)
        OR
        (scope = 'personal' AND tenant_id IS NOT NULL AND space_id IS NOT NULL AND user_id IS NOT NULL)
    )
);

CREATE INDEX model_services_tenant_scope_idx
    ON model_services (tenant_id, space_id, scope, created_at DESC);

INSERT INTO model_services
    (id, tenant_id, space_id, user_id, scope, name, provider, base_url,
     api_key_ciphertext, api_key_nonce, models, created_at, updated_at, revoked_at)
SELECT id, tenant_id, space_id, user_id, scope, name, provider, base_url,
       api_key_ciphertext, api_key_nonce, models, created_at, updated_at, revoked_at
  FROM model_configs
ON CONFLICT (id) DO NOTHING;

INSERT INTO model_services
    (id, tenant_id, space_id, user_id, scope, name, provider, base_url,
     api_key_ciphertext, api_key_nonce, models, created_at, updated_at, revoked_at)
SELECT id, tenant_id, space_id, NULL, 'team',
       CASE WHEN btrim(label) = '' THEN provider ELSE label END,
       provider, base_url, ciphertext, nonce, '[]'::jsonb,
       created_at, created_at, revoked_at
  FROM provider_credentials
ON CONFLICT (id) DO NOTHING;

ALTER TABLE model_services ENABLE ROW LEVEL SECURITY;
ALTER TABLE model_services FORCE ROW LEVEL SECURITY;
CREATE POLICY model_services_tenant_isolation ON model_services
    USING (
        scope = 'platform'
        OR tenant_id = current_setting('app.tenant_id')::uuid
    )
    WITH CHECK (
        scope = 'platform'
        OR tenant_id = current_setting('app.tenant_id')::uuid
    );

-- Feishu bots use an outbound long connection. A lease elects one worker for
-- each bot; event ids and reply ids make reconnect retries idempotent.
CREATE TABLE connector_bots (
    id                    uuid        PRIMARY KEY,
    tenant_id             uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id              uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    connector_id          uuid        NOT NULL REFERENCES scheduled_tasks (id) ON DELETE CASCADE,
    kind                  text        NOT NULL DEFAULT 'feishu'
        CHECK (kind IN ('feishu')),
    agent_id              uuid        REFERENCES agents (id) ON DELETE SET NULL,
    app_id                text        NOT NULL,
    app_secret_ciphertext bytea       NOT NULL,
    app_secret_nonce      bytea       NOT NULL,
    allowed_modes         text[]      NOT NULL DEFAULT ARRAY['request', 'approve_for_me']
        CHECK (
            cardinality(allowed_modes) > 0
            AND allowed_modes <@ ARRAY['request', 'approve_for_me']::text[]
        ),
    enabled               boolean     NOT NULL DEFAULT true,
    lease_owner           text,
    lease_expires_at      timestamptz,
    created_by_user_id    uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, connector_id),
    UNIQUE (tenant_id, app_id)
);

CREATE TABLE connector_identities (
    connector_bot_id uuid        NOT NULL REFERENCES connector_bots (id) ON DELETE CASCADE,
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    external_user_id text        NOT NULL,
    user_id          uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (connector_bot_id, external_user_id)
);

CREATE TABLE connector_sessions (
    connector_bot_id uuid        NOT NULL REFERENCES connector_bots (id) ON DELETE CASCADE,
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id         uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    external_chat_id text        NOT NULL,
    external_thread  text        NOT NULL DEFAULT '',
    session_id       uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (connector_bot_id, external_chat_id, external_thread)
);

CREATE TABLE connector_events (
    connector_bot_id    uuid        NOT NULL REFERENCES connector_bots (id) ON DELETE CASCADE,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    external_message_id text        NOT NULL,
    external_chat_id    text        NOT NULL,
    external_thread     text        NOT NULL DEFAULT '',
    status              text        NOT NULL DEFAULT 'received'
        CHECK (status IN ('received', 'running', 'replied', 'ignored', 'failed')),
    reply_message_id    text,
    error               text,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (connector_bot_id, external_message_id)
);

CREATE TABLE connector_oauth_states (
    state_hash text        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    bot_id     uuid        NOT NULL REFERENCES connector_bots (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Complete skill bundles are immutable. Existing skills become revision 1
-- with their body stored as SKILL.md.
CREATE TABLE skill_revisions (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    skill_id    uuid        NOT NULL REFERENCES skills (id) ON DELETE CASCADE,
    revision    integer     NOT NULL CHECK (revision > 0),
    created_by  uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (skill_id, revision)
);

CREATE TABLE skill_files (
    revision_id uuid        NOT NULL REFERENCES skill_revisions (id) ON DELETE CASCADE,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    path        text        NOT NULL CHECK (
        path <> ''
        AND left(path, 1) <> '/'
        AND position('..' IN path) = 0
        AND position('\' IN path) = 0
    ),
    kind        text        NOT NULL CHECK (kind IN ('text', 'image', 'pdf', 'binary')),
    mime        text        NOT NULL DEFAULT 'application/octet-stream',
    size_bytes  bigint      NOT NULL CHECK (size_bytes >= 0),
    sha256      text        NOT NULL,
    content     bytea       NOT NULL,
    PRIMARY KEY (revision_id, path)
);

ALTER TABLE skills ADD COLUMN current_revision_id uuid REFERENCES skill_revisions (id);

WITH first_revisions AS (
    INSERT INTO skill_revisions (id, tenant_id, skill_id, revision, created_at)
    SELECT gen_random_uuid(), tenant_id, id, 1, updated_at FROM skills
    RETURNING id, skill_id
)
UPDATE skills
   SET current_revision_id = first_revisions.id
  FROM first_revisions
 WHERE skills.id = first_revisions.skill_id;

INSERT INTO skill_files
    (revision_id, tenant_id, path, kind, mime, size_bytes, sha256, content)
SELECT current_revision_id, tenant_id, 'SKILL.md', 'text', 'text/markdown',
       octet_length(convert_to(body, 'UTF8')),
       encode(sha256(convert_to(body, 'UTF8')), 'hex'),
       convert_to(body, 'UTF8')
  FROM skills;

-- Internal Agent catalog versions and installations. A listing can only be
-- discovered inside its owning tenant after this migration.
CREATE TABLE agent_listing_versions (
    id           uuid        PRIMARY KEY,
    listing_id   uuid        NOT NULL REFERENCES agent_listings (id) ON DELETE CASCADE,
    tenant_id    uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    version      integer     NOT NULL CHECK (version > 0),
    definition   jsonb       NOT NULL,
    published_by uuid        REFERENCES users (id) ON DELETE SET NULL,
    published_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (listing_id, version)
);

INSERT INTO agent_listing_versions
    (id, listing_id, tenant_id, version, definition, published_by, published_at)
SELECT gen_random_uuid(), id, tenant_id, version,
       jsonb_build_object(
           'name', name, 'role', role, 'description', description,
           'model', model, 'tools', tools, 'skills', skills,
           'mcp_servers', mcp_servers,
           'conversation_starters', conversation_starters,
           'action_names', action_names
       ),
       created_by_user_id, published_at
  FROM agent_listings;

CREATE TABLE agent_installations (
    id                uuid        PRIMARY KEY,
    tenant_id         uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id          uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id          uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    listing_id        uuid        NOT NULL REFERENCES agent_listings (id) ON DELETE RESTRICT,
    source_version_id uuid        NOT NULL REFERENCES agent_listing_versions (id) ON DELETE RESTRICT,
    base_definition   jsonb       NOT NULL,
    installed_by      uuid        REFERENCES users (id) ON DELETE SET NULL,
    installed_at      timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, space_id, agent_id)
);

INSERT INTO agent_installations
    (id, tenant_id, space_id, agent_id, listing_id, source_version_id, base_definition)
SELECT gen_random_uuid(), a.tenant_id, a.space_id, a.id, l.id, v.id, v.definition
  FROM agents a
  JOIN agent_listings l ON l.id = a.catalog_listing_id
  JOIN agent_listing_versions v ON v.listing_id = l.id AND v.version = l.version
 WHERE a.tenant_id <> l.tenant_id
ON CONFLICT (tenant_id, space_id, agent_id) DO NOTHING;

-- RLS for all new tenant data. model_services is declared above because its
-- platform-scoped rows are deployment-global.
ALTER TABLE local_devices ENABLE ROW LEVEL SECURITY;
ALTER TABLE local_devices FORCE ROW LEVEL SECURITY;
CREATE POLICY local_devices_tenant_isolation ON local_devices
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE local_workspace_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE local_workspace_grants FORCE ROW LEVEL SECURITY;
CREATE POLICY local_workspace_grants_tenant_isolation ON local_workspace_grants
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE local_executor_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE local_executor_jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY local_executor_jobs_tenant_isolation ON local_executor_jobs
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE connector_bots ENABLE ROW LEVEL SECURITY;
ALTER TABLE connector_bots FORCE ROW LEVEL SECURITY;
CREATE POLICY connector_bots_tenant_isolation ON connector_bots
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE connector_identities ENABLE ROW LEVEL SECURITY;
ALTER TABLE connector_identities FORCE ROW LEVEL SECURITY;
CREATE POLICY connector_identities_tenant_isolation ON connector_identities
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE connector_sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE connector_sessions FORCE ROW LEVEL SECURITY;
CREATE POLICY connector_sessions_tenant_isolation ON connector_sessions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE connector_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE connector_events FORCE ROW LEVEL SECURITY;
CREATE POLICY connector_events_tenant_isolation ON connector_events
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE skill_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE skill_revisions FORCE ROW LEVEL SECURITY;
CREATE POLICY skill_revisions_tenant_isolation ON skill_revisions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE skill_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE skill_files FORCE ROW LEVEL SECURITY;
CREATE POLICY skill_files_tenant_isolation ON skill_files
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE agent_listing_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_listing_versions FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_listing_versions_tenant_isolation ON agent_listing_versions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE agent_installations ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_installations FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_installations_tenant_isolation ON agent_installations
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
