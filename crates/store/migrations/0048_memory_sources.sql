-- Link automatically extracted memories back to their source conversation.
--
-- Manual memories keep NULL sources. Deleting the source conversation or
-- message clears the link instead of deleting the memory itself.

ALTER TABLE memories
    ADD COLUMN source_session_id uuid REFERENCES sessions (id) ON DELETE SET NULL,
    ADD COLUMN source_message_id uuid REFERENCES messages (id) ON DELETE SET NULL;

CREATE INDEX memories_tenant_source_session_idx
    ON memories (tenant_id, source_session_id);
