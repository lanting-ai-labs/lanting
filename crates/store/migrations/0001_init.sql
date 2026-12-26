-- lanting M0 schema.
--
-- Conventions used throughout this file:
--   * every tenant scoped table carries `tenant_id uuid NOT NULL`
--   * business tables additionally carry `space_id uuid`
--   * `run_steps` and `run_events` hang off a run, so they are scoped by
--     `tenant_id` only and reach the space through `runs`
--   * every index leads with `tenant_id`, so a tenant scoped query can always
--     use an index that matches the row level security predicate
--   * row level security is enabled AND forced on every tenant scoped table,
--     see crates/store/sql/bootstrap_roles.sql for the role model

-- ---------------------------------------------------------------------------
-- Global tables
-- ---------------------------------------------------------------------------

CREATE TABLE tenants (
    id         uuid        PRIMARY KEY,
    slug       text        NOT NULL UNIQUE,
    name       text        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- `users` is a global identity table: a human account can be a member of
-- several tenants, and authentication has to resolve an account by email
-- before any tenant is known. Row level security is therefore not enabled
-- here, see the comment above the policy section at the end of this file.
CREATE TABLE users (
    id           uuid        PRIMARY KEY,
    email        text        NOT NULL UNIQUE,
    display_name text        NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------------------
-- Tenant scoped tables
-- ---------------------------------------------------------------------------

CREATE TABLE spaces (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name       text        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE memberships (
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role       text        NOT NULL CHECK (role IN ('owner', 'admin', 'member', 'viewer')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id, user_id)
);

CREATE TABLE api_keys (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        REFERENCES spaces (id) ON DELETE CASCADE,
    name       text        NOT NULL,
    token_hash text        NOT NULL,
    scopes     text[]      NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);

CREATE TABLE projects (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name          text        NOT NULL,
    instructions  text        NOT NULL DEFAULT '',
    default_model text,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE sessions (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    project_id uuid        REFERENCES projects (id) ON DELETE SET NULL,
    title      text        NOT NULL DEFAULT '',
    pinned     boolean     NOT NULL DEFAULT false,
    archived   boolean     NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE runs (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id    uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    parent_run_id uuid        REFERENCES runs (id) ON DELETE SET NULL,
    status        text        NOT NULL CHECK (status IN (
                                  'queued',
                                  'streaming',
                                  'tool_call',
                                  'waiting_approval',
                                  'completed',
                                  'failed',
                                  'cancelled'
                              )),
    model         text        NOT NULL,
    budget        jsonb       NOT NULL DEFAULT '{}'::jsonb,
    usage         jsonb       NOT NULL DEFAULT '{}'::jsonb,
    error         jsonb,
    created_at    timestamptz NOT NULL DEFAULT now(),
    started_at    timestamptz,
    finished_at   timestamptz
);

CREATE TABLE messages (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    role       text        NOT NULL CHECK (role IN ('system', 'user', 'assistant', 'tool')),
    parts      jsonb       NOT NULL DEFAULT '[]'::jsonb,
    run_id     uuid        REFERENCES runs (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE run_steps (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    run_id     uuid        NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    step_index integer     NOT NULL,
    kind       text        NOT NULL,
    input      jsonb,
    output     jsonb,
    status     text        NOT NULL DEFAULT 'pending' CHECK (status IN (
                               'pending',
                               'running',
                               'succeeded',
                               'failed',
                               'cancelled'
                           )),
    attempt    integer     NOT NULL DEFAULT 1 CHECK (attempt > 0),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE run_events (
    id         bigserial   PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    run_id     uuid        NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    seq        bigint      NOT NULL CHECK (seq > 0),
    kind       text        NOT NULL,
    payload    jsonb       NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------------------
-- Indexes
--
-- Every index leads with `tenant_id` so that the planner can use it together
-- with the row level security predicate. The two UNIQUE indexes below are the
-- mandated idempotency keys of `run_steps` and `run_events`: they lead with
-- `run_id` on purpose and are the only exception, whitelisted in
-- `tests/migration_sql.rs`.
-- ---------------------------------------------------------------------------

-- Idempotency key of a step: a step of a run is addressed by its index, which
-- is what `ON CONFLICT (run_id, step_index)` in `run_steps::upsert_step` uses.
CREATE UNIQUE INDEX run_steps_run_id_step_index_key ON run_steps (run_id, step_index);
-- Idempotency key of the append only event log of a run.
CREATE UNIQUE INDEX run_events_run_id_seq_key ON run_events (run_id, seq);

CREATE INDEX spaces_tenant_created_idx ON spaces (tenant_id, created_at DESC);

CREATE INDEX memberships_tenant_user_idx ON memberships (tenant_id, user_id);

CREATE UNIQUE INDEX api_keys_tenant_token_hash_key ON api_keys (tenant_id, token_hash);
CREATE INDEX api_keys_tenant_space_idx ON api_keys (tenant_id, space_id);

CREATE INDEX projects_tenant_space_idx ON projects (tenant_id, space_id, created_at DESC);

-- Hot path: the session sidebar of a space, newest first.
CREATE INDEX sessions_tenant_space_updated_idx ON sessions (tenant_id, space_id, updated_at DESC);
CREATE INDEX sessions_tenant_project_idx ON sessions (tenant_id, project_id);

CREATE INDEX runs_tenant_session_created_idx ON runs (tenant_id, session_id, created_at DESC);
-- Hot path: the worker queue picks the oldest queued run of a tenant.
CREATE INDEX runs_tenant_queued_idx ON runs (tenant_id, created_at) WHERE status = 'queued';
CREATE INDEX runs_tenant_parent_idx ON runs (tenant_id, parent_run_id);

-- Hot path: replaying a session in chronological order.
CREATE INDEX messages_tenant_session_created_idx ON messages (tenant_id, session_id, created_at);

CREATE INDEX run_steps_tenant_run_step_idx ON run_steps (tenant_id, run_id, step_index);

-- Hot path: tailing the event log of a run from a sequence number.
CREATE INDEX run_events_tenant_run_seq_idx ON run_events (tenant_id, run_id, seq);

-- ---------------------------------------------------------------------------
-- Row level security
--
-- `current_setting('app.tenant_id')` is set by `Store::begin_tenant` with
-- `set_config('app.tenant_id', $1, true)`, which is transaction local. When the
-- setting is missing the cast raises an error, so a query issued outside of a
-- tenant transaction fails loudly instead of silently leaking rows.
-- ---------------------------------------------------------------------------

ALTER TABLE spaces ENABLE ROW LEVEL SECURITY;
ALTER TABLE spaces FORCE ROW LEVEL SECURITY;
CREATE POLICY spaces_tenant_isolation ON spaces
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE memberships ENABLE ROW LEVEL SECURITY;
ALTER TABLE memberships FORCE ROW LEVEL SECURITY;
CREATE POLICY memberships_tenant_isolation ON memberships
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE api_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE api_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY api_keys_tenant_isolation ON api_keys
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE projects ENABLE ROW LEVEL SECURITY;
ALTER TABLE projects FORCE ROW LEVEL SECURITY;
CREATE POLICY projects_tenant_isolation ON projects
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE sessions ENABLE ROW LEVEL SECURITY;
ALTER TABLE sessions FORCE ROW LEVEL SECURITY;
CREATE POLICY sessions_tenant_isolation ON sessions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE messages ENABLE ROW LEVEL SECURITY;
ALTER TABLE messages FORCE ROW LEVEL SECURITY;
CREATE POLICY messages_tenant_isolation ON messages
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE runs FORCE ROW LEVEL SECURITY;
CREATE POLICY runs_tenant_isolation ON runs
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE run_steps ENABLE ROW LEVEL SECURITY;
ALTER TABLE run_steps FORCE ROW LEVEL SECURITY;
CREATE POLICY run_steps_tenant_isolation ON run_steps
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE run_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE run_events FORCE ROW LEVEL SECURITY;
CREATE POLICY run_events_tenant_isolation ON run_events
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

-- `tenants` is a global table, but a tenant may only see and touch its own
-- row. Provisioning a new tenant sets `app.tenant_id` to the new tenant id
-- first, which makes the INSERT pass the WITH CHECK predicate.
ALTER TABLE tenants ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenants FORCE ROW LEVEL SECURITY;
CREATE POLICY tenants_self_isolation ON tenants
    USING (id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (id = current_setting('app.tenant_id')::uuid);

-- `users` deliberately has NO row level security and no policy.
-- A user account is global: the same account can belong to several tenants,
-- and the login flow has to look an account up by email before any tenant
-- context exists, so a tenant predicate on this table would break
-- authentication. Tenant membership is expressed by `memberships`, which is
-- tenant scoped and protected like every other tenant table.
