-- Per-space conversation retention policy.

ALTER TABLE space_settings
    ADD COLUMN retention_days integer
    CHECK (retention_days IS NULL OR retention_days >= 1);
