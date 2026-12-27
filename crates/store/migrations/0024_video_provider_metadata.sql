-- Upstream provider identifiers for generated media, so video clips can be
-- remixed later without re-uploading the bytes.

ALTER TABLE generated_media ADD COLUMN provider text;
ALTER TABLE generated_media ADD COLUMN provider_id text;
ALTER TABLE generated_media ADD COLUMN model text;

CREATE INDEX generated_media_provider_lookup_idx
    ON generated_media (tenant_id, space_id, session_id, kind, created_at DESC);
