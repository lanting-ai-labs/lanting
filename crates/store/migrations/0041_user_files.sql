-- Personal file library shared across conversations.
--
-- Binary content lives in object storage under a tenant/space/user scoped key;
-- this table stores metadata only. Queries filter by user_id in addition to
-- the tenant RLS policy so one space member cannot list another member's files.

CREATE TABLE user_files (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name        text        NOT NULL,
    mime        text        NOT NULL,
    kind        text        NOT NULL CHECK (kind IN ('text', 'image', 'document', 'audio')),
    byte_size   bigint      NOT NULL CHECK (byte_size > 0),
    object_key  text        NOT NULL UNIQUE,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX user_files_tenant_space_user_created_idx
    ON user_files (tenant_id, space_id, user_id, created_at DESC);

ALTER TABLE user_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE user_files FORCE ROW LEVEL SECURITY;
CREATE POLICY user_files_tenant_isolation ON user_files
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
