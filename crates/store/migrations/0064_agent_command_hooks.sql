-- Command handlers for trusted workspace lifecycle hooks.
--
-- Command hooks execute inside the attached cloud computer workspace and
-- receive the event JSON on stdin. MCP hooks keep server_name/tool_name;
-- command hooks carry a shell command and leave those fields empty.

ALTER TABLE agent_hooks
    ADD COLUMN handler_type text NOT NULL DEFAULT 'mcp_tool'
        CHECK (handler_type IN ('mcp_tool', 'command')),
    ADD COLUMN command text,
    ALTER COLUMN server_name DROP NOT NULL,
    ALTER COLUMN tool_name DROP NOT NULL;

ALTER TABLE agent_hooks
    ADD CONSTRAINT agent_hooks_handler_fields_check CHECK (
        (
            handler_type = 'command'
            AND command IS NOT NULL
            AND char_length(btrim(command)) BETWEEN 1 AND 4000
            AND server_name IS NULL
            AND tool_name IS NULL
        )
        OR (
            handler_type = 'mcp_tool'
            AND command IS NULL
            AND server_name IS NOT NULL
            AND tool_name IS NOT NULL
        )
    );
