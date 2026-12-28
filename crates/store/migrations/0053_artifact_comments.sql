-- Collaborative comments on canvas artifacts.
--
-- Comments are tenant/space scoped and inherit the artifact's private-project
-- ACL. Mentioning @ChatGPT in a comment lets the gateway start a normal run in
-- the artifact's session; the agent reads and updates the artifact through the
-- existing `artifact` tool.

CREATE TABLE artifact_comments (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    artifact_id         uuid        NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    user_id             uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    body                text        NOT NULL,
    resolved_at         timestamptz,
    resolved_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX artifact_comments_tenant_artifact_idx
    ON artifact_comments (tenant_id, artifact_id, created_at);

ALTER TABLE artifact_comments ENABLE ROW LEVEL SECURITY;
ALTER TABLE artifact_comments FORCE ROW LEVEL SECURITY;
CREATE POLICY artifact_comments_tenant_isolation ON artifact_comments
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY artifact_comments_read_acl ON artifact_comments AS RESTRICTIVE
    FOR SELECT USING (app_artifact_read_access(artifact_id));
CREATE POLICY artifact_comments_insert_acl ON artifact_comments AS RESTRICTIVE
    FOR INSERT WITH CHECK (app_artifact_write_access(artifact_id));
CREATE POLICY artifact_comments_update_acl ON artifact_comments AS RESTRICTIVE
    FOR UPDATE
    USING (app_artifact_write_access(artifact_id))
    WITH CHECK (app_artifact_write_access(artifact_id));
CREATE POLICY artifact_comments_delete_acl ON artifact_comments AS RESTRICTIVE
    FOR DELETE USING (app_artifact_write_access(artifact_id));
