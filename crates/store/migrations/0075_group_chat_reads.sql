-- Group-chat read cursors.
--
-- Each participant has one monotonic read position per group session. The
-- message foreign key cascades so deleting a message cannot leave a dangling
-- cursor.

CREATE TABLE session_read_cursors (
    id                   uuid        PRIMARY KEY,
    tenant_id            uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id             uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id           uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    user_id              uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    last_read_message_id uuid        NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    read_at              timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX session_read_cursors_session_user_key
    ON session_read_cursors (tenant_id, session_id, user_id);
CREATE INDEX session_read_cursors_tenant_session_read_idx
    ON session_read_cursors (tenant_id, session_id, read_at DESC);

ALTER TABLE session_read_cursors ENABLE ROW LEVEL SECURITY;
ALTER TABLE session_read_cursors FORCE ROW LEVEL SECURITY;
CREATE POLICY session_read_cursors_tenant_isolation ON session_read_cursors
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

CREATE POLICY session_read_cursors_project_acl ON session_read_cursors AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY session_read_cursors_project_acl_delete ON session_read_cursors AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));
