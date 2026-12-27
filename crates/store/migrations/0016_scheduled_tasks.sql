-- User-created scheduled prompts. The worker claims due rows atomically and
-- queues a normal run, so execution uses the same provider, tools, quota and
-- audit path as interactive chat.

CREATE TABLE scheduled_tasks (
    id               uuid        PRIMARY KEY,
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id         uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    project_id       uuid        REFERENCES projects (id) ON DELETE SET NULL,
    session_id       uuid        REFERENCES sessions (id) ON DELETE SET NULL,
    user_id          uuid        REFERENCES users (id) ON DELETE SET NULL,
    name             text        NOT NULL,
    prompt           text        NOT NULL,
    model            text,
    interval_minutes integer     NOT NULL CHECK (interval_minutes >= 5),
    enabled          boolean     NOT NULL DEFAULT true,
    last_run_at      timestamptz,
    next_run_at      timestamptz NOT NULL DEFAULT now(),
    last_run_id      uuid        REFERENCES runs (id) ON DELETE SET NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX scheduled_tasks_due_idx
    ON scheduled_tasks (tenant_id, next_run_at)
    WHERE enabled;
CREATE INDEX scheduled_tasks_tenant_space_idx
    ON scheduled_tasks (tenant_id, space_id, created_at DESC);

ALTER TABLE scheduled_tasks ENABLE ROW LEVEL SECURITY;
ALTER TABLE scheduled_tasks FORCE ROW LEVEL SECURITY;
CREATE POLICY scheduled_tasks_tenant_isolation ON scheduled_tasks
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
