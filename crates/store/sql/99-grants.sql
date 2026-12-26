-- Privileges of the application role, applied AFTER the schema exists.
--
-- Why this file exists in addition to sql/bootstrap_roles.sql:
--
--   * `GRANT ... ON ALL TABLES IN SCHEMA public` only grants on the tables
--     that exist at the moment the statement runs. It is a silent no-op when
--     no table has been created yet.
--   * The container entrypoint runs /docker-entrypoint-initdb.d in file name
--     order. Under the C locale that means `00-bootstrap_roles.sql` (which
--     creates the roles) runs before `0001_init.sql` (which creates the
--     tables), so the grants in the bootstrap script cover nothing. (The
--     official postgres image sets LANG=en_US.utf8, where `-` is ignored and
--     the migration sorts first instead; both orders are fine for the role
--     model, and this file is last in either of them.)
--   * `ALTER DEFAULT PRIVILEGES FOR ROLE lanting_owner` does not help either: the
--     migrations are applied by the cluster superuser (`POSTGRES_USER`), not by
--     `lanting_owner`, and default privileges are keyed on the role that creates
--     the object.
--
-- Running this file after the migrations — `99-` sorts after `0001_init.sql` —
-- is what actually gives `lanting_app` DML rights. `lanting_app` stays a plain
-- consumer: no ownership, no DDL, no BYPASSRLS, so every statement it issues is
-- filtered by the policies in migrations/0001_init.sql.
--
-- Keep the sequence grant identical to what the runtime needs: `bigserial`
-- columns (`run_events.id`) require USAGE on the backing sequence.

GRANT USAGE ON SCHEMA public TO lanting_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO lanting_app;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO lanting_app;
