-- Short-lived bearer tickets for downloading personal files.
--
-- Like artifact export tickets, this table is global because the download URL
-- is opened outside the app and cannot carry an Authorization header. Only the
-- SHA-256 digest is stored; tickets expire and are removed by the worker.

CREATE TABLE file_export_tokens (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    file_id            uuid        NOT NULL REFERENCES user_files (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    expires_at         timestamptz NOT NULL,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX file_export_tokens_tenant_file_created_idx
    ON file_export_tokens (tenant_id, file_id, created_at DESC);
