-- Workspace trusted-network allowlist.
--
-- An empty list leaves the workspace reachable from any network. Non-empty
-- values are normalized CIDR strings enforced after authentication and before
-- any handler runs.

ALTER TABLE space_settings
    ADD COLUMN allowed_ip_cidrs text[] NOT NULL DEFAULT '{}'
        CHECK (cardinality(allowed_ip_cidrs) <= 64);
