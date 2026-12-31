-- Shared project repository references, per-connection code host URLs and
-- client-local project workspace bindings carried by interactive runs.

ALTER TABLE projects
    ADD COLUMN repository_url text;

ALTER TABLE projects
    ADD CONSTRAINT projects_repository_url_length
    CHECK (
        repository_url IS NULL
        OR char_length(repository_url) BETWEEN 1 AND 2048
    );

ALTER TABLE github_connections
    ADD COLUMN base_url text NOT NULL DEFAULT 'https://api.github.com';

ALTER TABLE github_connections
    ADD CONSTRAINT github_connections_base_url_length
    CHECK (char_length(base_url) BETWEEN 1 AND 2048);

ALTER TABLE gitlab_connections
    ADD COLUMN base_url text NOT NULL DEFAULT 'https://gitlab.com/api/v4';

ALTER TABLE gitlab_connections
    ADD CONSTRAINT gitlab_connections_base_url_length
    CHECK (char_length(base_url) BETWEEN 1 AND 2048);
