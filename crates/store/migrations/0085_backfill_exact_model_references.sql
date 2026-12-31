-- Bind existing database-stored provider model names to concrete workspace
-- credentials. Environment variables are deliberately not consulted: a model
-- that only worked through a deployment key remains unconfigured until an
-- administrator selects a model in the settings UI.

CREATE TEMP TABLE model_reference_candidates AS
SELECT 'space_settings'::text AS kind, tenant_id, space_id, space_id AS row_id,
       default_model AS model
  FROM space_settings
 WHERE default_model IS NOT NULL
UNION ALL
SELECT 'projects', tenant_id, space_id, id, default_model
  FROM projects
 WHERE default_model IS NOT NULL
UNION ALL
SELECT 'agents', tenant_id, space_id, id, model
  FROM agents
 WHERE model IS NOT NULL
UNION ALL
SELECT 'scheduled_tasks', tenant_id, space_id, id, model
  FROM scheduled_tasks
 WHERE model IS NOT NULL;

CREATE TEMP TABLE model_reference_resolved AS
WITH normalized AS (
    SELECT candidate.*,
           CASE
               WHEN model LIKE 'openai:%' THEN 'openai'
               WHEN model LIKE 'anthropic:%' OR model LIKE 'claude:%' THEN 'anthropic'
               WHEN model LIKE 'gemini:%' OR model LIKE 'google:%' THEN 'gemini'
               WHEN model LIKE 'openai-compat:%'
                 OR model LIKE 'openai_compat:%'
                 OR model LIKE 'openai-compatible:%' THEN 'openai-compat'
               WHEN model ~* '^(gpt-|o1|o3|o4|chatgpt-|text-embedding-)' THEN 'openai'
               WHEN model ~* '^claude' THEN 'anthropic'
               WHEN model ~* '^gemini' THEN 'gemini'
               ELSE NULL
           END AS provider,
           regexp_replace(
               model,
               '^(openai|anthropic|claude|gemini|google|openai-compat|openai_compat|openai-compatible):',
               ''
           ) AS upstream_model
      FROM model_reference_candidates AS candidate
     WHERE model NOT LIKE 'config:%'
       AND model NOT LIKE 'credential:%'
)
SELECT normalized.kind,
       normalized.row_id,
       credential.id AS credential_id,
       normalized.upstream_model
  FROM normalized
  JOIN LATERAL (
      SELECT id
        FROM provider_credentials
       WHERE tenant_id = normalized.tenant_id
         AND space_id = normalized.space_id
         AND provider = normalized.provider
         AND revoked_at IS NULL
       ORDER BY created_at DESC, id DESC
       LIMIT 1
  ) AS credential ON true
 WHERE normalized.provider IS NOT NULL
   AND normalized.upstream_model <> '';

UPDATE space_settings AS settings
   SET default_model = 'credential:' || resolved.credential_id || ':' || resolved.upstream_model
  FROM model_reference_resolved AS resolved
 WHERE resolved.kind = 'space_settings'
   AND resolved.row_id = settings.space_id;

UPDATE projects AS project
   SET default_model = 'credential:' || resolved.credential_id || ':' || resolved.upstream_model
  FROM model_reference_resolved AS resolved
 WHERE resolved.kind = 'projects'
   AND resolved.row_id = project.id;

UPDATE agents AS agent
   SET model = 'credential:' || resolved.credential_id || ':' || resolved.upstream_model
  FROM model_reference_resolved AS resolved
 WHERE resolved.kind = 'agents'
   AND resolved.row_id = agent.id;

UPDATE scheduled_tasks AS task
   SET model = 'credential:' || resolved.credential_id || ':' || resolved.upstream_model
  FROM model_reference_resolved AS resolved
 WHERE resolved.kind = 'scheduled_tasks'
   AND resolved.row_id = task.id;

DROP TABLE model_reference_resolved;
DROP TABLE model_reference_candidates;
