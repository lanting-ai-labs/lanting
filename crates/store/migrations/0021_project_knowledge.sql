-- Project-scoped collections: a collection with project_id is searched only
-- in that project's conversations and project views.

ALTER TABLE collections
    ADD COLUMN project_id uuid REFERENCES projects (id) ON DELETE CASCADE;

DROP INDEX collections_tenant_space_name_key;

CREATE UNIQUE INDEX collections_tenant_space_name_key
    ON collections (tenant_id, space_id, name)
    WHERE project_id IS NULL;
CREATE UNIQUE INDEX collections_tenant_project_name_key
    ON collections (tenant_id, space_id, project_id, name)
    WHERE project_id IS NOT NULL;
CREATE INDEX collections_tenant_project_idx
    ON collections (tenant_id, space_id, project_id, created_at DESC);
