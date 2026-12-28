-- Add presentation slides as a first-class canvas artifact kind.

ALTER TABLE artifacts DROP CONSTRAINT IF EXISTS artifacts_kind_check;
ALTER TABLE artifacts
    ADD CONSTRAINT artifacts_kind_check
    CHECK (kind IN ('document', 'code', 'presentation'));
