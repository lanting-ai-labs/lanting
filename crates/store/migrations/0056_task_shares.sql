-- Revocable public links for sharing scheduled task templates.
--
-- Like the other share tables this is global because a bearer token is
-- resolved before any tenant is known. Only the SHA-256 digest of the token
-- is stored; every management query still carries tenant_id.

CREATE TABLE task_shares (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    task_id            uuid        NOT NULL REFERENCES scheduled_tasks (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    expires_at         timestamptz,
    revoked_at         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX task_shares_tenant_task_idx
    ON task_shares (tenant_id, task_id, created_at DESC);
