-- Role model for the lanting platform. Run this once as a superuser, before
-- applying the migrations.
--
-- Why the runtime must NOT connect as a superuser or as the table owner:
--
--   * A superuser and any role carrying the BYPASSRLS attribute ignore row
--     level security completely. Every policy in migrations/0001_init.sql
--     becomes a no-op, so one forgotten `WHERE tenant_id = ...` turns into a
--     cross tenant data leak with no safety net.
--
--   * The table owner is subject to row level security only because the
--     migration sets FORCE ROW LEVEL SECURITY, and even then it can simply run
--     `ALTER TABLE ... DISABLE ROW LEVEL SECURITY` or `DROP POLICY`. Owning the
--     tables means owning the isolation model, so the runtime must not own
--     them.
--
--   * Migrations need DDL rights, which the runtime must not have. They are
--     therefore split out into `lanting_owner`, a NOLOGIN role: the migration job
--     connects with a privileged account and does `SET ROLE lanting_owner`.
--
-- Result: `lanting_app` (LOGIN, NOSUPERUSER, NOBYPASSRLS, does not own anything)
-- only holds DML privileges, and every statement it issues is filtered by the
-- policies keyed on `app.tenant_id`.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'lanting_owner') THEN
        CREATE ROLE lanting_owner NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'lanting_app') THEN
        CREATE ROLE lanting_app LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS;
    END IF;
END
$$;

-- Local development only: a placeholder credential so the docker-compose
-- stack (and CI) can actually connect as the application role. It is not a
-- secret and must never be reused outside a throwaway local database; shared
-- and production deployments provision the credential out of band.
ALTER ROLE lanting_app LOGIN PASSWORD 'lanting_app_dev_changeme';

-- The migration owner owns everything created by migrations/0001_init.sql.
GRANT USAGE, CREATE ON SCHEMA public TO lanting_owner;

-- The application role may only read and write rows, never change the schema.
--
-- NOTE: `GRANT ... ON ALL TABLES` is a no-op when it runs before the tables
-- exist, which is what happens in the container entrypoint: this file is
-- executed as `00-bootstrap_roles.sql`, ahead of `0001_init.sql` under the C
-- locale. The grants that take effect in that order are the ones in
-- `sql/99-grants.sql`, which runs last. They are kept here as well so the role
-- model stays documented in one place, and so the statement is already in
-- effect when this script is applied to a database that was migrated
-- beforehand.
GRANT USAGE ON SCHEMA public TO lanting_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO lanting_app;
GRANT USAGE, SELECT, UPDATE ON ALL SEQUENCES IN SCHEMA public TO lanting_app;

-- Same grants for everything the migrations create later as lanting_owner.
ALTER DEFAULT PRIVILEGES FOR ROLE lanting_owner IN SCHEMA public
    GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO lanting_app;
ALTER DEFAULT PRIVILEGES FOR ROLE lanting_owner IN SCHEMA public
    GRANT USAGE, SELECT, UPDATE ON SEQUENCES TO lanting_app;
