-- lanting user profile preferences: global per user, like the users table.

ALTER TABLE users
    ADD COLUMN preferences jsonb NOT NULL DEFAULT '{}'::jsonb;
