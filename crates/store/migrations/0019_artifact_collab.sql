-- Version history for canvas artifacts and collaborative editing.

CREATE TABLE artifact_versions (
    artifact_id         uuid        NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    version             integer     NOT NULL CHECK (version > 0),
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    title               text        NOT NULL,
    language            text        NOT NULL,
    content             text        NOT NULL,
    created_by_user_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (artifact_id, version)
);

CREATE INDEX artifact_versions_tenant_idx
    ON artifact_versions (tenant_id, space_id, artifact_id, version DESC);

-- Backfill the current state of existing artifacts as their latest version
-- before row level security is enforced.
INSERT INTO artifact_versions
    (artifact_id, version, tenant_id, space_id, title, language, content,
     created_by_user_id, created_at)
SELECT id, version, tenant_id, space_id, title, language, content, user_id, updated_at
  FROM artifacts;

ALTER TABLE artifact_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE artifact_versions FORCE ROW LEVEL SECURITY;
CREATE POLICY artifact_versions_tenant_isolation ON artifact_versions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
