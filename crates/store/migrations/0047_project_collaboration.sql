-- Private Projects and collaborator access.
--
-- Project visibility is enforced with restrictive RLS policies so a private
-- project's sessions, messages, runs, files, memories and artifacts cannot be
-- read through another endpoint. System transactions (workers, public share
-- resolution and migrations) set `app.project_acl_bypass`; authenticated
-- gateway requests set `app.user_id` and `app.space_role`.

ALTER TABLE projects
    ADD COLUMN visibility text NOT NULL DEFAULT 'space'
        CHECK (visibility IN ('space', 'private')),
    ADD COLUMN created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL;

CREATE TABLE project_members (
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    project_id uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role       text        NOT NULL CHECK (role IN ('editor', 'viewer')),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, user_id)
);

CREATE INDEX project_members_tenant_project_idx
    ON project_members (tenant_id, project_id, created_at);
CREATE INDEX project_members_tenant_user_idx
    ON project_members (tenant_id, user_id, project_id);

ALTER TABLE project_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE project_members FORCE ROW LEVEL SECURITY;
CREATE POLICY project_members_tenant_isolation ON project_members
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

-- The helpers are SECURITY INVOKER: every query they issue remains subject to
-- tenant RLS. They intentionally read project metadata passed by the caller so
-- the `projects` policy does not recursively query `projects`.
CREATE FUNCTION app_current_user_id() RETURNS uuid
LANGUAGE sql STABLE AS $$
    SELECT NULLIF(current_setting('app.user_id', true), '')::uuid
$$;

CREATE FUNCTION app_project_read_access(
    p_id uuid,
    p_visibility text,
    p_created_by_user_id uuid
) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR COALESCE(current_setting('app.is_space_admin', true) = 'on', false)
        OR p_created_by_user_id = app_current_user_id()
        OR p_visibility = 'space'
        OR EXISTS (
            SELECT 1
              FROM project_members AS pm
             WHERE pm.project_id = p_id
               AND pm.user_id = app_current_user_id()
        )
$$;

CREATE FUNCTION app_project_write_access(
    p_id uuid,
    p_visibility text,
    p_created_by_user_id uuid
) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR COALESCE(current_setting('app.is_space_admin', true) = 'on', false)
        OR (
            COALESCE(current_setting('app.space_role', true), '') <> 'viewer'
            AND (
                p_created_by_user_id = app_current_user_id()
                OR p_visibility = 'space'
                OR EXISTS (
                    SELECT 1
                      FROM project_members AS pm
                     WHERE pm.project_id = p_id
                       AND pm.user_id = app_current_user_id()
                       AND pm.role = 'editor'
                )
            )
        )
$$;

CREATE FUNCTION app_project_manage_access(
    p_created_by_user_id uuid
) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR COALESCE(current_setting('app.is_space_admin', true) = 'on', false)
        OR (
            COALESCE(current_setting('app.space_role', true), '') <> 'viewer'
            AND p_created_by_user_id = app_current_user_id()
        )
$$;

CREATE FUNCTION app_session_read_access(s_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM sessions AS s WHERE s.id = s_id)
$$;

CREATE FUNCTION app_session_write_access(s_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR (
            COALESCE(current_setting('app.space_role', true), '') <> 'viewer'
            AND EXISTS (
                SELECT 1
                  FROM sessions AS s
                 WHERE s.id = s_id
                   AND (
                       s.project_id IS NULL
                       OR EXISTS (
                           SELECT 1
                             FROM projects AS p
                            WHERE p.id = s.project_id
                              AND app_project_write_access(
                                  p.id, p.visibility, p.created_by_user_id
                              )
                       )
                   )
            )
        )
$$;

CREATE FUNCTION app_collection_read_access(c_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM collections AS c WHERE c.id = c_id)
$$;

CREATE FUNCTION app_collection_write_access(c_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR (
            COALESCE(current_setting('app.space_role', true), '') <> 'viewer'
            AND EXISTS (
                SELECT 1
                  FROM collections AS c
                 WHERE c.id = c_id
                   AND (
                       c.project_id IS NULL
                       OR EXISTS (
                           SELECT 1
                             FROM projects AS p
                            WHERE p.id = c.project_id
                              AND app_project_write_access(
                                  p.id, p.visibility, p.created_by_user_id
                              )
                       )
                   )
            )
        )
$$;

CREATE FUNCTION app_document_read_access(d_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM documents AS d WHERE d.id = d_id)
$$;

CREATE FUNCTION app_document_write_access(d_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR EXISTS (
            SELECT 1
              FROM documents AS d
             WHERE d.id = d_id
               AND (
                   d.collection_id IS NULL
                   OR app_collection_write_access(d.collection_id)
               )
        )
$$;

CREATE FUNCTION app_message_read_access(m_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM messages AS m WHERE m.id = m_id)
$$;

CREATE FUNCTION app_message_write_access(m_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR EXISTS (
            SELECT 1
              FROM messages AS m
             WHERE m.id = m_id
               AND app_session_write_access(m.session_id)
        )
$$;

CREATE FUNCTION app_run_read_access(r_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM runs AS r WHERE r.id = r_id)
$$;

CREATE FUNCTION app_run_write_access(r_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR EXISTS (
            SELECT 1
              FROM runs AS r
             WHERE r.id = r_id
               AND app_session_write_access(r.session_id)
        )
$$;

CREATE FUNCTION app_artifact_read_access(a_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT 1 FROM artifacts AS a WHERE a.id = a_id)
$$;

CREATE FUNCTION app_artifact_write_access(a_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR EXISTS (
            SELECT 1
              FROM artifacts AS a
             WHERE a.id = a_id
               AND app_session_write_access(a.session_id)
        )
$$;

-- Projects and direct project_id tables.
CREATE POLICY projects_acl_select ON projects AS RESTRICTIVE
    FOR SELECT USING (
        app_project_read_access(id, visibility, created_by_user_id)
    );
CREATE POLICY projects_acl_insert ON projects AS RESTRICTIVE
    FOR INSERT WITH CHECK (
        COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR created_by_user_id = app_current_user_id()
    );
CREATE POLICY projects_acl_update ON projects AS RESTRICTIVE
    FOR UPDATE
    USING (app_project_write_access(id, visibility, created_by_user_id))
    WITH CHECK (app_project_write_access(id, visibility, created_by_user_id));
CREATE POLICY projects_acl_delete ON projects AS RESTRICTIVE
    FOR DELETE USING (app_project_manage_access(created_by_user_id));

CREATE POLICY sessions_project_acl ON sessions AS RESTRICTIVE
    FOR ALL
    USING (
        project_id IS NULL
        OR EXISTS (SELECT 1 FROM projects AS p WHERE p.id = sessions.project_id)
    )
    WITH CHECK (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = sessions.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );
CREATE POLICY sessions_project_acl_delete ON sessions AS RESTRICTIVE
    FOR DELETE USING (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = sessions.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );

CREATE POLICY collections_project_acl ON collections AS RESTRICTIVE
    FOR ALL
    USING (
        project_id IS NULL
        OR EXISTS (SELECT 1 FROM projects AS p WHERE p.id = collections.project_id)
    )
    WITH CHECK (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = collections.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );
CREATE POLICY collections_project_acl_delete ON collections AS RESTRICTIVE
    FOR DELETE USING (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = collections.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );

CREATE POLICY memories_project_acl ON memories AS RESTRICTIVE
    FOR ALL
    USING (
        project_id IS NULL
        OR EXISTS (SELECT 1 FROM projects AS p WHERE p.id = memories.project_id)
    )
    WITH CHECK (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = memories.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );
CREATE POLICY memories_project_acl_delete ON memories AS RESTRICTIVE
    FOR DELETE USING (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = memories.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );

CREATE POLICY scheduled_tasks_project_acl ON scheduled_tasks AS RESTRICTIVE
    FOR ALL
    USING (
        project_id IS NULL
        OR EXISTS (SELECT 1 FROM projects AS p WHERE p.id = scheduled_tasks.project_id)
    )
    WITH CHECK (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = scheduled_tasks.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );
CREATE POLICY scheduled_tasks_project_acl_delete ON scheduled_tasks AS RESTRICTIVE
    FOR DELETE USING (
        project_id IS NULL
        OR EXISTS (
            SELECT 1
              FROM projects AS p
             WHERE p.id = scheduled_tasks.project_id
               AND app_project_write_access(
                   p.id, p.visibility, p.created_by_user_id
               )
        )
    );

-- Project-derived rows inherit access from their parent.
CREATE POLICY documents_project_acl ON documents AS RESTRICTIVE
    FOR ALL
    USING (
        collection_id IS NULL OR app_collection_read_access(collection_id)
    )
    WITH CHECK (
        collection_id IS NULL OR app_collection_write_access(collection_id)
    );
CREATE POLICY documents_project_acl_delete ON documents AS RESTRICTIVE
    FOR DELETE USING (
        collection_id IS NULL OR app_collection_write_access(collection_id)
    );

CREATE POLICY chunks_project_acl ON chunks AS RESTRICTIVE
    FOR ALL
    USING (app_document_read_access(document_id))
    WITH CHECK (app_document_write_access(document_id));
CREATE POLICY chunks_project_acl_delete ON chunks AS RESTRICTIVE
    FOR DELETE USING (app_document_write_access(document_id));

CREATE POLICY messages_project_acl ON messages AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY messages_project_acl_delete ON messages AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY runs_project_acl ON runs AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY runs_project_acl_delete ON runs AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY run_steps_project_acl ON run_steps AS RESTRICTIVE
    FOR ALL
    USING (app_run_read_access(run_id))
    WITH CHECK (app_run_write_access(run_id));
CREATE POLICY run_steps_project_acl_delete ON run_steps AS RESTRICTIVE
    FOR DELETE USING (app_run_write_access(run_id));

CREATE POLICY run_events_project_acl ON run_events AS RESTRICTIVE
    FOR ALL
    USING (app_run_read_access(run_id))
    WITH CHECK (app_run_write_access(run_id));
CREATE POLICY run_events_project_acl_delete ON run_events AS RESTRICTIVE
    FOR DELETE USING (app_run_write_access(run_id));

CREATE POLICY usage_records_project_acl ON usage_records AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY usage_records_project_acl_delete ON usage_records AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY session_participants_project_acl ON session_participants AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY session_participants_project_acl_delete ON session_participants AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY session_summaries_project_acl ON session_summaries AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY session_summaries_project_acl_delete ON session_summaries AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY message_feedback_project_acl ON message_feedback AS RESTRICTIVE
    FOR ALL
    USING (app_message_read_access(message_id))
    WITH CHECK (app_message_write_access(message_id));
CREATE POLICY message_feedback_project_acl_delete ON message_feedback AS RESTRICTIVE
    FOR DELETE USING (app_message_write_access(message_id));

CREATE POLICY artifacts_project_acl ON artifacts AS RESTRICTIVE
    FOR ALL
    USING (app_session_read_access(session_id))
    WITH CHECK (app_session_write_access(session_id));
CREATE POLICY artifacts_project_acl_delete ON artifacts AS RESTRICTIVE
    FOR DELETE USING (app_session_write_access(session_id));

CREATE POLICY artifact_versions_project_acl ON artifact_versions AS RESTRICTIVE
    FOR ALL
    USING (app_artifact_read_access(artifact_id))
    WITH CHECK (app_artifact_write_access(artifact_id));
CREATE POLICY artifact_versions_project_acl_delete ON artifact_versions AS RESTRICTIVE
    FOR DELETE USING (app_artifact_write_access(artifact_id));
