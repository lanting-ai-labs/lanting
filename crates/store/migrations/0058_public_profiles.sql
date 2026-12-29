-- Public account profiles and their selected published Sites.
--
-- Profiles are global like `users` and `builder_profiles`: public links are
-- resolved by slug before a tenant is known. Only explicitly public profile
-- metadata and references to already-published Sites are stored here.

CREATE TABLE public_profiles (
    user_id    uuid        PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    slug       text        NOT NULL UNIQUE,
    bio        text        NOT NULL DEFAULT '',
    is_public  boolean     NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE public_profile_sites (
    user_id    uuid        NOT NULL REFERENCES public_profiles (user_id) ON DELETE CASCADE,
    site_id    uuid        NOT NULL REFERENCES sites (id) ON DELETE CASCADE,
    position   integer     NOT NULL DEFAULT 0 CHECK (position >= 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, site_id)
);
