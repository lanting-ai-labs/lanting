-- Declarative manifests for custom workspace plugins. The client uses the
-- manifest's commands to integrate user-defined plugins into the composer.
ALTER TABLE workspace_plugins
    ADD COLUMN manifest jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD CONSTRAINT workspace_plugins_manifest_object
        CHECK (jsonb_typeof(manifest) = 'object');
