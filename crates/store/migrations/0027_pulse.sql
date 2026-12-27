-- Personalized proactive daily briefs.

CREATE TABLE pulse_digests (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    title      text        NOT NULL,
    summary    text        NOT NULL,
    items      jsonb       NOT NULL DEFAULT '[]'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    read_at    timestamptz
);

CREATE INDEX pulse_digests_owner_idx
    ON pulse_digests (tenant_id, space_id, user_id, created_at DESC);

ALTER TABLE pulse_digests ENABLE ROW LEVEL SECURITY;
ALTER TABLE pulse_digests FORCE ROW LEVEL SECURITY;
CREATE POLICY pulse_digests_tenant_isolation ON pulse_digests
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
