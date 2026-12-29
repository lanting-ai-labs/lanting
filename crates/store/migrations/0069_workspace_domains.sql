-- Verified workspace email domains and automatic membership joining.
--
-- Domains are unique inside a tenant so an authenticated email domain maps to
-- one workspace deterministically. Only member/viewer auto-join roles are
-- allowed; administrators and owners must still be granted explicitly.

CREATE TABLE workspace_domains (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    domain              text        NOT NULL CHECK (
        char_length(domain) BETWEEN 3 AND 253
        AND domain = lower(btrim(domain))
        AND domain LIKE '%.%'
    ),
    verification_token  text        CHECK (
        verification_token IS NULL
        OR char_length(verification_token) BETWEEN 16 AND 128
    ),
    auto_join_role      text        NOT NULL DEFAULT 'member'
        CHECK (auto_join_role IN ('member', 'viewer')),
    created_by_user_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    verified_at         timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CHECK (
        (verified_at IS NULL AND verification_token IS NOT NULL)
        OR (verified_at IS NOT NULL AND verification_token IS NULL)
    )
);

CREATE UNIQUE INDEX workspace_domains_tenant_domain_key
    ON workspace_domains (tenant_id, domain);
CREATE INDEX workspace_domains_tenant_space_created_idx
    ON workspace_domains (tenant_id, space_id, created_at DESC, id);

ALTER TABLE workspace_domains ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_domains FORCE ROW LEVEL SECURITY;
CREATE POLICY workspace_domains_tenant_isolation ON workspace_domains
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
