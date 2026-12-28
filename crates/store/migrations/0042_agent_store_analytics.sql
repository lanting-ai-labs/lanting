-- Agent Store creator analytics and per-user favorites.

CREATE TABLE agent_listing_metrics (
    listing_id uuid   NOT NULL REFERENCES agent_listings (id) ON DELETE CASCADE,
    day        date   NOT NULL,
    installs   bigint NOT NULL DEFAULT 0 CHECK (installs >= 0),
    runs       bigint NOT NULL DEFAULT 0 CHECK (runs >= 0),
    PRIMARY KEY (listing_id, day)
);

CREATE TABLE agent_store_favorites (
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    listing_id uuid        NOT NULL REFERENCES agent_listings (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id, listing_id)
);

CREATE INDEX agent_store_favorites_tenant_user_created_idx
    ON agent_store_favorites (tenant_id, user_id, created_at DESC);

ALTER TABLE agent_store_favorites ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_store_favorites FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_store_favorites_tenant_isolation ON agent_store_favorites
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
