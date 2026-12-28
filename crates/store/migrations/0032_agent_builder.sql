-- GPT/Agent Builder metadata and immutable version history.

ALTER TABLE agents
    ADD COLUMN description text NOT NULL DEFAULT '',
    ADD COLUMN conversation_starters text[] NOT NULL DEFAULT '{}',
    ADD COLUMN knowledge_collection_ids uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN version integer NOT NULL DEFAULT 1 CHECK (version > 0);

CREATE TABLE agent_versions (
    tenant_id                uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id                 uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id                 uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    version                  integer     NOT NULL CHECK (version > 0),
    name                     text        NOT NULL,
    description              text        NOT NULL DEFAULT '',
    system_prompt            text        NOT NULL DEFAULT '',
    model                    text        NOT NULL,
    tools                    text[]      NOT NULL DEFAULT '{}',
    skills                   text[]      NOT NULL DEFAULT '{}',
    budget                   jsonb       NOT NULL DEFAULT '{}'::jsonb,
    conversation_starters    text[]      NOT NULL DEFAULT '{}',
    knowledge_collection_ids uuid[]      NOT NULL DEFAULT '{}',
    created_by_user_id       uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at               timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, agent_id, version)
);

CREATE INDEX agent_versions_tenant_space_created_idx
    ON agent_versions (tenant_id, space_id, created_at DESC);

INSERT INTO agent_versions
    (tenant_id, space_id, agent_id, version, name, description, system_prompt,
     model, tools, skills, budget, conversation_starters, knowledge_collection_ids,
     created_at)
SELECT tenant_id, space_id, id, version, name, description, system_prompt,
       model, tools, skills, budget, conversation_starters, knowledge_collection_ids,
       updated_at
  FROM agents;

ALTER TABLE agent_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_versions FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_versions_tenant_isolation ON agent_versions
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
