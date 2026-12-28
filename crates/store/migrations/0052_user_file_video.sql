-- Allow video files in the personal library so they can be reused across
-- conversations with the same bounded video-understanding pipeline as direct
-- uploads.

ALTER TABLE user_files DROP CONSTRAINT IF EXISTS user_files_kind_check;
ALTER TABLE user_files
    ADD CONSTRAINT user_files_kind_check
    CHECK (kind IN ('text', 'image', 'document', 'audio', 'video'));
