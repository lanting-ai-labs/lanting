-- Optional per-space daily run quota.
--
-- NULL inherits the deployment-wide LANTING_QUOTA_MAX_RUNS_PER_DAY value.

ALTER TABLE space_settings
    ADD COLUMN run_quota_per_day integer
        CHECK (run_quota_per_day IS NULL OR run_quota_per_day BETWEEN 1 AND 1000000);
