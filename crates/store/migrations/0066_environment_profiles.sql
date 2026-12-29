-- Reusable cloud-computer environment profiles.
--
-- Profiles capture non-secret setup only: image, resource limits, install and
-- start scripts, publication state and visibility. Credentials, personal
-- values and network-secret substitution remain outside this table.

CREATE TABLE environment_profiles (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name               text        NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    description        text        NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
    image              text        NOT NULL CHECK (char_length(btrim(image)) BETWEEN 1 AND 500),
    cpu_limit          integer     NOT NULL CHECK (cpu_limit BETWEEN 1 AND 64),
    memory_mb          integer     NOT NULL CHECK (memory_mb BETWEEN 256 AND 262144),
    install_script     text        NOT NULL DEFAULT '' CHECK (char_length(install_script) <= 20000),
    start_script       text        NOT NULL DEFAULT '' CHECK (char_length(start_script) <= 10000),
    env_vars           jsonb       NOT NULL DEFAULT '{}'::jsonb CHECK (
        jsonb_typeof(env_vars) = 'object' AND pg_column_size(env_vars) <= 262144
    ),
    required_secrets   text[]      NOT NULL DEFAULT '{}' CHECK (cardinality(required_secrets) <= 32),
    network_secrets    text[]      NOT NULL DEFAULT '{}' CHECK (cardinality(network_secrets) <= 32),
    vpn_secret         text        CHECK (
        vpn_secret IS NULL
        OR (char_length(vpn_secret) BETWEEN 1 AND 128 AND vpn_secret = upper(vpn_secret))
    ),
    allowed_hosts      text[]      NOT NULL DEFAULT '{}' CHECK (cardinality(allowed_hosts) <= 64),
    published          boolean     NOT NULL DEFAULT false,
    visibility         text        NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'space')),
    CONSTRAINT environment_profiles_published_visibility_check
        CHECK (NOT published OR visibility = 'space'),
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX environment_profiles_tenant_space_name_idx
    ON environment_profiles (tenant_id, space_id, lower(btrim(name)));
CREATE INDEX environment_profiles_tenant_space_updated_idx
    ON environment_profiles (tenant_id, space_id, updated_at DESC);

ALTER TABLE environment_profiles ENABLE ROW LEVEL SECURITY;
ALTER TABLE environment_profiles FORCE ROW LEVEL SECURITY;
CREATE POLICY environment_profiles_tenant_isolation ON environment_profiles
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
