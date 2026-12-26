-- lanting M3 schema: durable human approvals for dangerous tool calls.

CREATE TABLE tool_approvals (
    id           uuid        PRIMARY KEY,
    tenant_id    uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id     uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    run_id       uuid        NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
    tool_call_id text        NOT NULL,
    tool_name    text        NOT NULL,
    args         jsonb       NOT NULL DEFAULT '{}'::jsonb,
    status       text        NOT NULL DEFAULT 'pending' CHECK (status IN (
                                 'pending',
                                 'approved',
                                 'denied'
                             )),
    decided_by   uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    decided_at   timestamptz
);

CREATE UNIQUE INDEX tool_approvals_tenant_run_call_key
    ON tool_approvals (tenant_id, run_id, tool_call_id);
CREATE INDEX tool_approvals_tenant_run_status_idx
    ON tool_approvals (tenant_id, run_id, status);

ALTER TABLE tool_approvals ENABLE ROW LEVEL SECURITY;
ALTER TABLE tool_approvals FORCE ROW LEVEL SECURITY;
CREATE POLICY tool_approvals_tenant_isolation ON tool_approvals
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
