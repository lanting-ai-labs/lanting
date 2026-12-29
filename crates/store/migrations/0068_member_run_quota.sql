-- Optional per-member daily run quota.
--
-- NULL keeps member usage unlimited; a positive value caps each user's runs
-- per UTC day inside the space independently of the space-wide quota.

ALTER TABLE space_settings
    ADD COLUMN member_run_quota_per_day integer
        CHECK (
            member_run_quota_per_day IS NULL
            OR member_run_quota_per_day BETWEEN 1 AND 1000000
        );
