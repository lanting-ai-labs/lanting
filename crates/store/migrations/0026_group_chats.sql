-- Shared group conversations: explicit participants and message authorship.

ALTER TABLE sessions
    ADD COLUMN group_chat boolean NOT NULL DEFAULT false;

ALTER TABLE messages
    ADD COLUMN created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL;

CREATE INDEX messages_tenant_author_idx
    ON messages (tenant_id, created_by_user_id);

CREATE TABLE session_participants (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role       text        NOT NULL DEFAULT 'member' CHECK (role IN ('owner', 'member')),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX session_participants_session_user_key
    ON session_participants (tenant_id, session_id, user_id);
CREATE INDEX session_participants_user_idx
    ON session_participants (tenant_id, user_id, session_id);

ALTER TABLE session_participants ENABLE ROW LEVEL SECURITY;
ALTER TABLE session_participants FORCE ROW LEVEL SECURITY;
CREATE POLICY session_participants_tenant_isolation ON session_participants
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
