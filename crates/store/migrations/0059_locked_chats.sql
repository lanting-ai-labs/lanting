-- PIN-protected conversations hidden from history, search and derived views.
--
-- A valid unlock token is installed as `app.locked_chat_unlock_hash` for the
-- authenticated gateway transaction. Restrictive RLS policies propagate the
-- check through sessions and every project-derived row. Worker and public
-- share transactions use `app.project_acl_bypass=on`, while locking revokes
-- public session/artifact links before the row becomes locked.

ALTER TABLE sessions
    ADD COLUMN locked boolean NOT NULL DEFAULT false,
    ADD COLUMN locked_at timestamptz;

CREATE TABLE locked_chat_pins (
    user_id         uuid        PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    pin_hash        text        NOT NULL,
    failed_attempts integer     NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
    locked_until    timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE locked_chat_unlocks (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash text        NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX locked_chat_unlocks_tenant_user_idx
    ON locked_chat_unlocks (tenant_id, user_id, created_at DESC);

CREATE FUNCTION app_locked_chat_access(
    p_locked boolean,
    p_owner_user_id uuid
) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT NOT p_locked
        OR COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR (
            p_owner_user_id = app_current_user_id()
            AND COALESCE(current_setting('app.locked_chat_unlock_hash', true), '') <> ''
            AND EXISTS (
                SELECT 1
                  FROM locked_chat_unlocks AS u
                 WHERE u.tenant_id = current_setting('app.tenant_id')::uuid
                   AND u.user_id = app_current_user_id()
                   AND u.token_hash = current_setting('app.locked_chat_unlock_hash', true)
                   AND u.revoked_at IS NULL
                   AND u.expires_at > now()
            )
        )
$$;

CREATE POLICY sessions_locked_select ON sessions AS RESTRICTIVE
    FOR SELECT USING (
        app_locked_chat_access(locked, created_by_user_id)
    );

CREATE POLICY sessions_locked_update ON sessions AS RESTRICTIVE
    FOR UPDATE
    USING (app_locked_chat_access(locked, created_by_user_id))
    WITH CHECK (true);

CREATE POLICY sessions_locked_delete ON sessions AS RESTRICTIVE
    FOR DELETE USING (
        app_locked_chat_access(locked, created_by_user_id)
    );
