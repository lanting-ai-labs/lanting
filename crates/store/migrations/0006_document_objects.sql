-- lanting M2: direct object-storage uploads for knowledge documents.

ALTER TABLE documents ADD COLUMN object_key text;

CREATE UNIQUE INDEX documents_tenant_object_key_idx
    ON documents (tenant_id, object_key)
    WHERE object_key IS NOT NULL;
