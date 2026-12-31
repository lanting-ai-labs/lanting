-- Workspace-aware Agent profiles.
--
-- Agents can now carry an explicit role, bind a subset of the space MCP
-- servers, and stay private to their creator until shared with the team.
-- Public Agent Store snapshots also include the role and MCP display names.

ALTER TABLE agents
    ADD COLUMN role text NOT NULL DEFAULT '',
    ADD COLUMN mcp_server_ids uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN visibility text NOT NULL DEFAULT 'team'
        CHECK (visibility IN ('private', 'team')),
    ADD COLUMN created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL;

UPDATE agents AS agent
   SET created_by_user_id = first_version.created_by_user_id
  FROM (
      SELECT DISTINCT ON (tenant_id, agent_id)
             tenant_id,
             agent_id,
             created_by_user_id
        FROM agent_versions
       ORDER BY tenant_id, agent_id, version ASC
  ) AS first_version
 WHERE agent.tenant_id = first_version.tenant_id
   AND agent.id = first_version.agent_id
   AND agent.created_by_user_id IS NULL;

CREATE INDEX agents_tenant_space_visibility_idx
    ON agents (tenant_id, space_id, visibility, created_at DESC);

ALTER TABLE agent_versions
    ADD COLUMN role text NOT NULL DEFAULT '',
    ADD COLUMN mcp_server_ids uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN visibility text NOT NULL DEFAULT 'team'
        CHECK (visibility IN ('private', 'team'));

ALTER TABLE agent_listings
    ADD COLUMN role text NOT NULL DEFAULT '',
    ADD COLUMN mcp_servers text[] NOT NULL DEFAULT '{}';
