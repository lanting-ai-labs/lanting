-- Per-user, per-session composer drafts.
--
-- Drafts are private input state rather than conversation content: two users
-- in a group chat or shared project never see each other's unfinished text.
-- Project ACLs still apply to the owning session, so a draft cannot become a
-- side channel for a private project the caller cannot access.

CREATE TABLE session_drafts (
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    text       text        NOT NULL CHECK (char_length(text) <= 65536),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (session_id, user_id)
);

CREATE INDEX session_drafts_tenant_session_idx
    ON session_drafts (tenant_id, session_id, user_id);
CREATE INDEX session_drafts_tenant_space_user_idx
    ON session_drafts (tenant_id, space_id, user_id, updated_at DESC);

ALTER TABLE session_drafts ENABLE ROW LEVEL SECURITY;
ALTER TABLE session_drafts FORCE ROW LEVEL SECURITY;
CREATE POLICY session_drafts_tenant_isolation ON session_drafts
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

CREATE POLICY session_drafts_project_acl ON session_drafts AS RESTRICTIVE
    FOR ALL
    USING (
        app_session_read_access(session_id)
        AND (
            COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
            OR user_id = app_current_user_id()
        )
    )
    WITH CHECK (
        app_session_write_access(session_id)
        AND (
            COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
            OR user_id = app_current_user_id()
        )
    );
