-- ChatGPT parity primitives: temporary chats, read-only share links and
-- per-message feedback.

ALTER TABLE sessions
    ADD COLUMN temporary boolean NOT NULL DEFAULT false;
ALTER TABLE sessions
    ADD COLUMN created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL;

-- Share rows are global like pat_tokens because a public link is resolved by
-- its unguessable token before any tenant is known. Management queries always
-- carry tenant_id, and only a SHA-256 token hash is stored.
CREATE TABLE session_shares (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id          uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    created_by_user_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash          text        NOT NULL UNIQUE,
    expires_at          timestamptz,
    revoked_at          timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX session_shares_tenant_session_idx
    ON session_shares (tenant_id, session_id, created_at DESC);

-- Feedback is private to the user who submitted it.
CREATE TABLE message_feedback (
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    message_id  uuid        NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    rating      smallint    NOT NULL CHECK (rating IN (-1, 1)),
    reason      text        NOT NULL DEFAULT '',
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, message_id, user_id)
);

CREATE INDEX message_feedback_tenant_space_idx
    ON message_feedback (tenant_id, space_id, updated_at DESC);

ALTER TABLE message_feedback ENABLE ROW LEVEL SECURITY;
ALTER TABLE message_feedback FORCE ROW LEVEL SECURITY;
CREATE POLICY message_feedback_tenant_isolation ON message_feedback
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
