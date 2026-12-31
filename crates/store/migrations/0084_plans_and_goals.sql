-- Editable plans and durable, checkpointed goals.
--
-- A confirmed plan is an immutable snapshot. Converting it to a goal copies
-- the steps so later goal adjustments never mutate the approved plan.

CREATE TABLE plans (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id         uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    source_run_id      uuid        REFERENCES runs (id) ON DELETE SET NULL,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    title              text        NOT NULL,
    objective          text        NOT NULL DEFAULT '',
    assumptions        jsonb       NOT NULL DEFAULT '[]'::jsonb,
    status             text        NOT NULL DEFAULT 'draft'
                                   CHECK (status IN ('draft', 'confirmed')),
    version            integer     NOT NULL DEFAULT 1 CHECK (version > 0),
    confirmed_at       timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'confirmed') = (confirmed_at IS NOT NULL))
);

CREATE INDEX plans_tenant_session_idx
    ON plans (tenant_id, session_id, updated_at DESC);

CREATE TABLE plan_steps (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    plan_id             uuid        NOT NULL REFERENCES plans (id) ON DELETE CASCADE,
    position            integer     NOT NULL CHECK (position >= 0),
    title               text        NOT NULL,
    detail              text        NOT NULL DEFAULT '',
    completion_criteria text        NOT NULL DEFAULT '',
    checkpoint          boolean     NOT NULL DEFAULT false,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    UNIQUE (plan_id, position)
);

CREATE INDEX plan_steps_tenant_plan_idx
    ON plan_steps (tenant_id, plan_id, position);

CREATE TABLE goals (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id          uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    source_plan_id      uuid        REFERENCES plans (id) ON DELETE SET NULL,
    created_by_user_id  uuid        REFERENCES users (id) ON DELETE SET NULL,
    acting_user_id      uuid        REFERENCES users (id) ON DELETE SET NULL,
    agent_id            uuid        REFERENCES agents (id) ON DELETE SET NULL,
    title               text        NOT NULL,
    objective           text        NOT NULL DEFAULT '',
    completion_criteria text        NOT NULL DEFAULT '',
    status              text        NOT NULL
                                    CHECK (status IN (
                                        'proposed',
                                        'active',
                                        'paused',
                                        'waiting_user',
                                        'awaiting_completion',
                                        'completed',
                                        'cancelled'
                                    )),
    pause_reason        text,
    model               text        NOT NULL DEFAULT '',
    budget              jsonb       NOT NULL DEFAULT '{}'::jsonb,
    started_at          timestamptz,
    finished_at         timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX goals_tenant_session_idx
    ON goals (tenant_id, session_id, updated_at DESC);

-- A conversation may archive many finished goals, but only one goal can be
-- proposed or in flight at a time.
CREATE UNIQUE INDEX goals_one_open_per_session_idx
    ON goals (tenant_id, session_id)
    WHERE status IN ('proposed', 'active', 'paused', 'waiting_user', 'awaiting_completion');

CREATE TABLE goal_steps (
    id                  uuid        PRIMARY KEY,
    tenant_id           uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id            uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    goal_id             uuid        NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    position            integer     NOT NULL CHECK (position >= 0),
    title               text        NOT NULL,
    detail              text        NOT NULL DEFAULT '',
    completion_criteria text        NOT NULL DEFAULT '',
    checkpoint          boolean     NOT NULL DEFAULT false,
    status              text        NOT NULL DEFAULT 'pending'
                                    CHECK (status IN (
                                        'pending',
                                        'in_progress',
                                        'completed',
                                        'blocked',
                                        'skipped'
                                    )),
    evidence            jsonb       NOT NULL DEFAULT '[]'::jsonb,
    started_at          timestamptz,
    completed_at        timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    UNIQUE (goal_id, position)
);

CREATE INDEX goal_steps_tenant_goal_idx
    ON goal_steps (tenant_id, goal_id, position);

CREATE TABLE goal_events (
    id                 bigserial   PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    goal_id            uuid        NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    actor_user_id      uuid        REFERENCES users (id) ON DELETE SET NULL,
    kind               text        NOT NULL,
    payload            jsonb       NOT NULL DEFAULT '{}'::jsonb,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX goal_events_tenant_goal_idx
    ON goal_events (tenant_id, goal_id, created_at, id);

ALTER TABLE runs
    ADD COLUMN goal_id uuid REFERENCES goals (id) ON DELETE SET NULL,
    ADD COLUMN goal_step_id uuid REFERENCES goal_steps (id) ON DELETE SET NULL;

CREATE INDEX runs_tenant_goal_idx
    ON runs (tenant_id, goal_id, created_at DESC)
    WHERE goal_id IS NOT NULL;

-- At most one live run may advance a goal. The worker marks the current run
-- terminal before enqueuing its successor, so this also makes continuation
-- idempotent under duplicate completion callbacks.
CREATE UNIQUE INDEX runs_one_active_per_goal_idx
    ON runs (tenant_id, goal_id)
    WHERE goal_id IS NOT NULL
      AND status IN ('queued', 'streaming', 'tool_call', 'waiting_approval');

ALTER TABLE plans ENABLE ROW LEVEL SECURITY;
ALTER TABLE plans FORCE ROW LEVEL SECURITY;
CREATE POLICY plans_tenant_isolation ON plans
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY plans_session_read ON plans AS RESTRICTIVE
    FOR SELECT USING (app_session_read_access(session_id));
CREATE POLICY plans_session_write ON plans AS RESTRICTIVE
    FOR INSERT WITH CHECK (app_session_write_access(session_id));
CREATE POLICY plans_session_update ON plans AS RESTRICTIVE
    FOR UPDATE
    USING (app_session_write_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY plans_session_delete ON plans AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

ALTER TABLE plan_steps ENABLE ROW LEVEL SECURITY;
ALTER TABLE plan_steps FORCE ROW LEVEL SECURITY;
CREATE POLICY plan_steps_tenant_isolation ON plan_steps
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY plan_steps_session_acl ON plan_steps AS RESTRICTIVE
    USING (
        EXISTS (
            SELECT 1 FROM plans AS p
             WHERE p.tenant_id = plan_steps.tenant_id
               AND p.id = plan_steps.plan_id
               AND app_session_read_access(p.session_id)
        )
    )
    WITH CHECK (
        EXISTS (
            SELECT 1 FROM plans AS p
             WHERE p.tenant_id = plan_steps.tenant_id
               AND p.id = plan_steps.plan_id
               AND app_session_write_access(p.session_id)
        )
    );

ALTER TABLE goals ENABLE ROW LEVEL SECURITY;
ALTER TABLE goals FORCE ROW LEVEL SECURITY;
CREATE POLICY goals_tenant_isolation ON goals
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY goals_session_read ON goals AS RESTRICTIVE
    FOR SELECT USING (app_session_read_access(session_id));
CREATE POLICY goals_session_write ON goals AS RESTRICTIVE
    FOR INSERT WITH CHECK (app_session_write_access(session_id));
CREATE POLICY goals_session_update ON goals AS RESTRICTIVE
    FOR UPDATE
    USING (app_session_write_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY goals_session_delete ON goals AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

ALTER TABLE goal_steps ENABLE ROW LEVEL SECURITY;
ALTER TABLE goal_steps FORCE ROW LEVEL SECURITY;
CREATE POLICY goal_steps_tenant_isolation ON goal_steps
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY goal_steps_session_acl ON goal_steps AS RESTRICTIVE
    USING (
        EXISTS (
            SELECT 1 FROM goals AS g
             WHERE g.tenant_id = goal_steps.tenant_id
               AND g.id = goal_steps.goal_id
               AND app_session_read_access(g.session_id)
        )
    )
    WITH CHECK (
        EXISTS (
            SELECT 1 FROM goals AS g
             WHERE g.tenant_id = goal_steps.tenant_id
               AND g.id = goal_steps.goal_id
               AND app_session_write_access(g.session_id)
        )
    );

ALTER TABLE goal_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE goal_events FORCE ROW LEVEL SECURITY;
CREATE POLICY goal_events_tenant_isolation ON goal_events
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
CREATE POLICY goal_events_session_acl ON goal_events AS RESTRICTIVE
    USING (
        EXISTS (
            SELECT 1 FROM goals AS g
             WHERE g.tenant_id = goal_events.tenant_id
               AND g.id = goal_events.goal_id
               AND app_session_read_access(g.session_id)
        )
    )
    WITH CHECK (
        EXISTS (
            SELECT 1 FROM goals AS g
             WHERE g.tenant_id = goal_events.tenant_id
               AND g.id = goal_events.goal_id
               AND app_session_write_access(g.session_id)
        )
    );
