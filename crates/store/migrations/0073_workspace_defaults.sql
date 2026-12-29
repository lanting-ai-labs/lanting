-- Workspace-wide model defaults and instructions.
--
-- The default model is the fallback after a run, Agent, and project override.
-- Workspace instructions are injected into every run in the workspace.

ALTER TABLE space_settings
    ADD COLUMN default_model text,
    ADD COLUMN workspace_instructions text NOT NULL DEFAULT '',
    ADD CONSTRAINT space_settings_default_model_length
        CHECK (default_model IS NULL OR char_length(default_model) BETWEEN 1 AND 200),
    ADD CONSTRAINT space_settings_workspace_instructions_length
        CHECK (char_length(workspace_instructions) <= 8000);
