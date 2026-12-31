-- Model endpoints and workspace function defaults are configuration data.
--
-- Provider credentials used to rely on deployment environment variables for
-- their base URL. They now carry the endpoint explicitly. Workspace settings
-- reference exact model selectors for chat, embeddings and speech.

ALTER TABLE provider_credentials
    ADD COLUMN base_url text NOT NULL DEFAULT '';

UPDATE provider_credentials
   SET base_url = CASE provider
       WHEN 'openai' THEN 'https://api.openai.com/v1'
       WHEN 'anthropic' THEN 'https://api.anthropic.com'
       WHEN 'gemini' THEN 'https://generativelanguage.googleapis.com'
       ELSE ''
   END;

ALTER TABLE provider_credentials
    ADD CONSTRAINT provider_credentials_base_url_length
    CHECK (char_length(base_url) <= 2048);

ALTER TABLE space_settings
    ADD COLUMN embedding_model text,
    ADD COLUMN speech_model text,
    ADD COLUMN transcription_model text,
    ADD CONSTRAINT space_settings_embedding_model_length
        CHECK (embedding_model IS NULL OR char_length(embedding_model) BETWEEN 1 AND 512),
    ADD CONSTRAINT space_settings_speech_model_length
        CHECK (speech_model IS NULL OR char_length(speech_model) BETWEEN 1 AND 512),
    ADD CONSTRAINT space_settings_transcription_model_length
        CHECK (transcription_model IS NULL OR char_length(transcription_model) BETWEEN 1 AND 512);
