-- Workspace-level Agent Store access and publishing controls.
--
-- Browsing controls catalog discovery, installation and favorites.
-- Publishing controls creation/update of public listings; disabling it also
-- unpublishes listings owned by the workspace.

ALTER TABLE space_settings
    ADD COLUMN agent_store_browsing_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN agent_store_publishing_enabled boolean NOT NULL DEFAULT true;
