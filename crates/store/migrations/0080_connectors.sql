-- Connectors are webhook-triggered tasks bound to an optional Agent.
-- Reusing scheduled_tasks keeps the existing task webhook, sharing and worker
-- execution paths in one place while letting the UI separate connectors from
-- ordinary scheduled prompts.

ALTER TABLE scheduled_tasks
    ADD COLUMN agent_id uuid REFERENCES agents (id) ON DELETE SET NULL,
    ADD COLUMN source_kind text NOT NULL DEFAULT 'task'
        CHECK (source_kind IN ('task', 'connector'));

CREATE INDEX scheduled_tasks_connector_idx
    ON scheduled_tasks (tenant_id, space_id, source_kind, created_at DESC);
