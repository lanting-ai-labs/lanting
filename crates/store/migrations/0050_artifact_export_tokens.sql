-- Short-lived bearer tickets for downloading Canvas artifacts.
--
-- The table is global like the other token-resolution tables because the
-- download URL is opened outside the app and cannot carry an Authorization
-- header. Only the SHA-256 digest is stored; tickets expire after at most ten
-- minutes and are removed by the worker.

CREATE TABLE artifact_export_tokens (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    artifact_id        uuid        NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    export_format      text        NOT NULL CHECK (export_format IN ('original', 'json')),
    expires_at         timestamptz NOT NULL,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX artifact_export_tokens_tenant_artifact_idx
    ON artifact_export_tokens (tenant_id, artifact_id, created_at DESC);
