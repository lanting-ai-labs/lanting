-- Custom GPT-style HTTP Actions attached to Agent revisions.

ALTER TABLE agents
    ADD COLUMN actions jsonb NOT NULL DEFAULT '[]'::jsonb;

ALTER TABLE agent_versions
    ADD COLUMN actions jsonb NOT NULL DEFAULT '[]'::jsonb;
