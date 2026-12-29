-- Allow the repository's owner-scoped lock operation to update a row that
-- immediately becomes invisible to subsequent SELECTs.
--
-- The mutation flag is transaction-local and only grants access to rows owned
-- by the current authenticated user. Normal reads still require an unlock
-- token once the session is locked.

CREATE OR REPLACE FUNCTION app_locked_chat_access(
    p_locked boolean,
    p_owner_user_id uuid
) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT NOT p_locked
        OR COALESCE(current_setting('app.project_acl_bypass', true) = 'on', false)
        OR (
            COALESCE(current_setting('app.locked_chat_mutation', true) = 'on', false)
            AND p_owner_user_id = app_current_user_id()
        )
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
