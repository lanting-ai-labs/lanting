-- lanting M5 schema: user-visible long-term memories.

CREATE TABLE memories (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    project_id uuid        REFERENCES projects (id) ON DELETE CASCADE,
    user_id    uuid        REFERENCES users (id) ON DELETE CASCADE,
    scope      text        NOT NULL CHECK (scope IN ('user', 'space', 'project')),
    content    text        NOT NULL,
    pinned     boolean     NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (
        (scope = 'user' AND user_id IS NOT NULL)
        OR (scope = 'project' AND project_id IS NOT NULL)
        OR scope = 'space'
    )
);

CREATE INDEX memories_tenant_space_pinned_idx
    ON memories (tenant_id, space_id, pinned DESC, updated_at DESC);
CREATE INDEX memories_tenant_project_idx ON memories (tenant_id, project_id);
CREATE INDEX memories_tenant_user_idx ON memories (tenant_id, user_id);

ALTER TABLE memories ENABLE ROW LEVEL SECURITY;
ALTER TABLE memories FORCE ROW LEVEL SECURITY;
CREATE POLICY memories_tenant_isolation ON memories
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
