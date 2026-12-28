-- Public GPT Store-style catalog metadata for published Agents.
--
-- `agent_listings` is global because the catalog is discovered across tenant
-- boundaries. It stores only public metadata; installation resolves the full
-- Agent definition inside its source tenant, where RLS still applies.

CREATE TABLE agent_listings (
    id                   uuid        PRIMARY KEY,
    tenant_id            uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id             uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id             uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    created_by_user_id   uuid        REFERENCES users (id) ON DELETE SET NULL,
    creator_name         text        NOT NULL DEFAULT '',
    name                 text        NOT NULL,
    description          text        NOT NULL DEFAULT '',
    version              integer     NOT NULL CHECK (version > 0),
    model                text        NOT NULL,
    tools                text[]      NOT NULL DEFAULT '{}',
    skills               text[]      NOT NULL DEFAULT '{}',
    conversation_starters text[]     NOT NULL DEFAULT '{}',
    action_names         text[]      NOT NULL DEFAULT '{}',
    category             text        NOT NULL DEFAULT 'other'
        CHECK (category IN (
            'productivity', 'writing', 'research', 'programming', 'education',
            'lifestyle', 'data', 'sales', 'other'
        )),
    tags                 text[]      NOT NULL DEFAULT '{}'
        CHECK (cardinality(tags) <= 8),
    published            boolean     NOT NULL DEFAULT true,
    install_count        bigint      NOT NULL DEFAULT 0 CHECK (install_count >= 0),
    run_count            bigint      NOT NULL DEFAULT 0 CHECK (run_count >= 0),
    published_at         timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, agent_id)
);

CREATE INDEX agent_listings_discovery_idx
    ON agent_listings (published, category, install_count DESC, published_at DESC);

ALTER TABLE agents
    ADD COLUMN catalog_listing_id uuid REFERENCES agent_listings (id) ON DELETE SET NULL;

CREATE INDEX agents_tenant_catalog_listing_idx
    ON agents (tenant_id, catalog_listing_id);
