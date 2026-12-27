-- In-conversation branches: editing or regenerating creates a hidden branch
-- session whose parent is the visible root conversation.

ALTER TABLE sessions
    ADD COLUMN parent_session_id uuid REFERENCES sessions (id) ON DELETE CASCADE;
ALTER TABLE sessions
    ADD COLUMN branch_point_message_id uuid REFERENCES messages (id) ON DELETE SET NULL;
ALTER TABLE sessions
    ADD COLUMN branch_point_index integer;

CREATE INDEX sessions_parent_idx
    ON sessions (tenant_id, parent_session_id, created_at);
