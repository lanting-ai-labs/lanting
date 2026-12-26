-- lanting M3 schema: remote computers (the cloud desktop a run executes in).
--
-- Conventions follow 0001, 0002 and 0003:
--   * every tenant scoped table carries `tenant_id uuid NOT NULL`
--   * business tables additionally carry `space_id uuid`
--   * every index leads with `tenant_id`
--   * row level security is enabled AND forced on every tenant scoped table
--
-- A computer is a first class object (see `docs/adr/0010-remote-computer.md`):
-- one row per remote desktop, owned by one user inside one space. The row is
-- the source of truth for the lifecycle state machine
-- (`provisioning -> ready -> idle -> suspended -> destroyed`) and for the
-- volume that survives a delete, so a destroyed computer can be audited and a
-- repeated DELETE stays idempotent instead of losing the row.
--
-- `volume_key` names the persistent workspace volume the container mounts at
-- `/workspace`; deleting a computer stops the container but keeps the volume
-- (and therefore the key), which is what makes "delete keeps the volume" true
-- across a restart. `expires_at` is the lease deadline the reaper
-- (`ComputerManager::reap_expired`) compares against `now`; a NULL value means
-- the computer never expires on its own.

CREATE TABLE computers (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    owner_user_id uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name          text        NOT NULL,
    image         text        NOT NULL,
    state         text        NOT NULL DEFAULT 'provisioning' CHECK (state IN (
                                  'provisioning',
                                  'ready',
                                  'idle',
                                  'suspended',
                                  'destroyed'
                              )),
    cpu_limit     integer     NOT NULL CHECK (cpu_limit > 0),
    memory_mb     integer     NOT NULL CHECK (memory_mb > 0),
    volume_key    text        NOT NULL,
    expires_at    timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------------------
-- Indexes
-- ---------------------------------------------------------------------------

-- Hot path: listing the computers of one space by state (the quota counts the
-- live ones, `GET /computers` filters destroyed rows out) and the reaper scans
-- the live rows of a space.
CREATE INDEX computers_tenant_space_state_idx
    ON computers (tenant_id, space_id, state);

-- Hot path: "my computers" and the ownership check of the terminal route.
CREATE INDEX computers_tenant_owner_idx
    ON computers (tenant_id, owner_user_id);

-- ---------------------------------------------------------------------------
-- Row level security
--
-- Same predicate as 0001 / 0002 / 0003: `app.tenant_id` is installed by
-- `Store::begin_tenant` with `set_config('app.tenant_id', $1, true)` and is
-- transaction local. A missing setting raises on the cast, so a query outside
-- a tenant transaction fails loudly instead of leaking rows.
-- ---------------------------------------------------------------------------

ALTER TABLE computers ENABLE ROW LEVEL SECURITY;
ALTER TABLE computers FORCE ROW LEVEL SECURITY;
CREATE POLICY computers_tenant_isolation ON computers
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
