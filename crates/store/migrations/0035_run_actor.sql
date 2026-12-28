-- Record the user on whose behalf a run executes.
--
-- Group conversations can contain turns started by different members, so the
-- session creator alone is not enough for user-scoped integrations. Existing
-- runs keep NULL here and the executor falls back to their session creator.

ALTER TABLE runs
    ADD COLUMN created_by_user_id uuid REFERENCES users (id) ON DELETE SET NULL;

CREATE INDEX runs_tenant_created_by_idx
    ON runs (tenant_id, created_by_user_id, created_at DESC);
