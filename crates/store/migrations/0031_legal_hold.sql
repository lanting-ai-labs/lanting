-- Space-level legal hold for enterprise compliance and eDiscovery.

ALTER TABLE space_settings
    ADD COLUMN legal_hold_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN legal_hold_reason text NOT NULL DEFAULT '',
    ADD COLUMN legal_hold_updated_at timestamptz,
    ADD CONSTRAINT space_settings_legal_hold_reason_length
        CHECK (char_length(legal_hold_reason) <= 1000);
