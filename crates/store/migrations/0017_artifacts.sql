-- Persistent editable artifacts / canvas documents created by users or agents.

CREATE TABLE artifacts (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id  uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    run_id      uuid        REFERENCES runs (id) ON DELETE SET NULL,
    message_id  uuid        REFERENCES messages (id) ON DELETE SET NULL,
    user_id     uuid        REFERENCES users (id) ON DELETE SET NULL,
    title       text        NOT NULL,
    kind        text        NOT NULL CHECK (kind IN ('document', 'code')),
    language    text        NOT NULL DEFAULT '',
    content     text        NOT NULL,
    version     integer     NOT NULL DEFAULT 1 CHECK (version > 0),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX artifacts_tenant_session_idx
    ON artifacts (tenant_id, session_id, updated_at DESC);
CREATE INDEX artifacts_tenant_space_idx
    ON artifacts (tenant_id, space_id, updated_at DESC);

ALTER TABLE artifacts ENABLE ROW LEVEL SECURITY;
ALTER TABLE artifacts FORCE ROW LEVEL SECURITY;
CREATE POLICY artifacts_tenant_isolation ON artifacts
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
