-- Webhook-triggered tasks and revocable webhook URLs.
--
-- A webhook task has no schedule; it runs only when its bearer URL is called
-- or when the owner chooses "run now". `task_webhooks` is global like the
-- other share tables because the token is resolved before a tenant is known.
-- Only the SHA-256 digest is stored, and every management query still carries
-- tenant_id.

ALTER TABLE scheduled_tasks
    DROP CONSTRAINT IF EXISTS scheduled_tasks_schedule_kind_check;
ALTER TABLE scheduled_tasks
    ADD CONSTRAINT scheduled_tasks_schedule_kind_check
    CHECK (schedule_kind IN ('once', 'interval', 'daily', 'weekdays', 'weekly', 'monthly', 'webhook'));

ALTER TABLE scheduled_tasks
    DROP CONSTRAINT IF EXISTS scheduled_tasks_schedule_shape_check;
ALTER TABLE scheduled_tasks
    ADD CONSTRAINT scheduled_tasks_schedule_shape_check CHECK (
        (schedule_kind = 'webhook'
            AND interval_minutes IS NULL
            AND run_time IS NULL
            AND cardinality(weekdays) = 0
            AND day_of_month IS NULL
            AND run_at IS NULL)
        OR (schedule_kind = 'interval' AND interval_minutes IS NOT NULL)
        OR (schedule_kind = 'once' AND run_at IS NOT NULL)
        OR (schedule_kind = 'daily' AND run_time IS NOT NULL)
        OR (schedule_kind = 'weekdays' AND run_time IS NOT NULL)
        OR (schedule_kind = 'weekly' AND run_time IS NOT NULL AND cardinality(weekdays) > 0)
        OR (schedule_kind = 'monthly' AND run_time IS NOT NULL AND day_of_month IS NOT NULL)
    );

CREATE TABLE task_webhooks (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    task_id            uuid        NOT NULL REFERENCES scheduled_tasks (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    created_at         timestamptz NOT NULL DEFAULT now(),
    revoked_at         timestamptz,
    last_triggered_at  timestamptz
);

CREATE UNIQUE INDEX task_webhooks_one_active_idx
    ON task_webhooks (tenant_id, task_id)
    WHERE revoked_at IS NULL;

CREATE INDEX task_webhooks_tenant_space_idx
    ON task_webhooks (tenant_id, space_id, task_id);
