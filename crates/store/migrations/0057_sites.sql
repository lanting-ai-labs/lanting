-- Published Sites backed by Canvas artifacts.
--
-- The table is global because a public site is resolved by its slug before a
-- tenant is known. Management queries still filter by tenant_id and join
-- artifacts so project ACL policies apply.

CREATE TABLE sites (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    artifact_id        uuid        NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    slug               text        NOT NULL UNIQUE,
    title              text        NOT NULL,
    description        text        NOT NULL DEFAULT '',
    kind               text        NOT NULL,
    language           text        NOT NULL,
    artifact_version   integer     NOT NULL,
    content            text        NOT NULL,
    published_at       timestamptz NOT NULL DEFAULT now(),
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX sites_tenant_artifact_idx
    ON sites (tenant_id, artifact_id);

CREATE INDEX sites_tenant_space_idx
    ON sites (tenant_id, space_id, updated_at DESC);
