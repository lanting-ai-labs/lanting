-- Timezone-aware schedules for ChatGPT-style Tasks.

ALTER TABLE scheduled_tasks
    DROP CONSTRAINT IF EXISTS scheduled_tasks_interval_minutes_check;

ALTER TABLE scheduled_tasks
    ALTER COLUMN interval_minutes DROP NOT NULL,
    ALTER COLUMN next_run_at DROP NOT NULL,
    ADD COLUMN schedule_kind text NOT NULL DEFAULT 'interval'
        CHECK (schedule_kind IN ('once', 'interval', 'daily', 'weekdays', 'weekly', 'monthly')),
    ADD COLUMN timezone text NOT NULL DEFAULT 'UTC',
    ADD COLUMN run_time time,
    ADD COLUMN weekdays smallint[] NOT NULL DEFAULT '{}',
    ADD COLUMN day_of_month smallint CHECK (day_of_month IS NULL OR day_of_month BETWEEN 1 AND 31),
    ADD COLUMN run_at timestamptz;

ALTER TABLE scheduled_tasks
    ADD CONSTRAINT scheduled_tasks_interval_minutes_check
        CHECK (interval_minutes IS NULL OR interval_minutes >= 5),
    ADD CONSTRAINT scheduled_tasks_schedule_shape_check CHECK (
        (schedule_kind = 'interval' AND interval_minutes IS NOT NULL)
        OR (schedule_kind = 'once' AND run_at IS NOT NULL)
        OR (schedule_kind = 'daily' AND run_time IS NOT NULL)
        OR (schedule_kind = 'weekdays' AND run_time IS NOT NULL)
        OR (schedule_kind = 'weekly' AND run_time IS NOT NULL AND cardinality(weekdays) > 0)
        OR (schedule_kind = 'monthly' AND run_time IS NOT NULL AND day_of_month IS NOT NULL)
    );
