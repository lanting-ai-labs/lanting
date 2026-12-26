-- lanting M1 schema: usage accounting and BYOK provider credentials.
--
-- `projects` and the `pinned` / `archived` / `project_id` columns of
-- `sessions` were already created by `0001_init.sql`, so this migration only
-- adds the two tables M1 introduces. No `ALTER TABLE` is needed: the columns
-- `projects.{instructions,default_model}` and
-- `sessions.{pinned,archived,project_id}` are already present in 0001.
--
-- Conventions follow 0001:
--   * every tenant scoped table carries `tenant_id uuid NOT NULL`
--   * business tables additionally carry `space_id uuid`
--   * every index leads with `tenant_id`
--   * row level security is enabled AND forced on every tenant scoped table
--
-- `provider_credentials` stores BYOK API keys as AEAD ciphertext only
-- (`ciphertext` + `nonce`, see `crates/store/src/crypto.rs`); the plaintext key
-- never reaches the database, a log line or an HTTP response.

-- ---------------------------------------------------------------------------
-- Tenant scoped tables
-- ---------------------------------------------------------------------------

-- One row per executed run: the token accounting the `/usage` endpoint sums
-- and the quota check counts. `space_id` and `session_id` identify the scope;
-- `provider` / `model` record what actually served the run.
CREATE TABLE usage_records (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id    uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    run_id        uuid        NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    provider      text        NOT NULL,
    model         text        NOT NULL,
    input_tokens  bigint      NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens bigint      NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    created_at    timestamptz NOT NULL DEFAULT now()
);

-- Bring your own key credentials. Only the AEAD ciphertext and its nonce are
-- stored: `ciphertext` is the ChaCha20-Poly1305 output over the API key, `nonce`
-- is the 12 byte nonce generated for that single encryption. Revoking sets
-- `revoked_at` instead of deleting the row so the audit trail survives.
CREATE TABLE provider_credentials (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    provider   text        NOT NULL,
    label      text        NOT NULL DEFAULT '',
    ciphertext bytea       NOT NULL,
    nonce      bytea       NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);

-- ---------------------------------------------------------------------------
-- Indexes
-- ---------------------------------------------------------------------------

-- Hot path: `/usage` sums the tokens of one space over a time window, and the
-- daily quota counts the runs of one space since midnight.
CREATE INDEX usage_records_tenant_space_created_idx
    ON usage_records (tenant_id, space_id, created_at DESC);
CREATE INDEX usage_records_tenant_run_idx ON usage_records (tenant_id, run_id);

-- Hot path: listing the live credentials of a space, newest first.
CREATE INDEX provider_credentials_tenant_space_idx
    ON provider_credentials (tenant_id, space_id, created_at DESC);

-- ---------------------------------------------------------------------------
-- Row level security
--
-- Same predicate as 0001: `app.tenant_id` is installed by
-- `Store::begin_tenant` with `set_config('app.tenant_id', $1, true)` and is
-- transaction local. A missing setting raises on the cast, so a query outside
-- a tenant transaction fails loudly instead of leaking rows.
-- ---------------------------------------------------------------------------

ALTER TABLE usage_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE usage_records FORCE ROW LEVEL SECURITY;
CREATE POLICY usage_records_tenant_isolation ON usage_records
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE provider_credentials ENABLE ROW LEVEL SECURITY;
ALTER TABLE provider_credentials FORCE ROW LEVEL SECURITY;
CREATE POLICY provider_credentials_tenant_isolation ON provider_credentials
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
