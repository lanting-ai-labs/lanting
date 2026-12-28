-- Public builder profile and Agent Store domain verification.
--
-- Builder profiles are global per user account, like `users`. Published
-- listings snapshot the public fields so catalog reads never need to cross
-- tenant boundaries.

CREATE TABLE builder_profiles (
    user_id            uuid        PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    display_name       text        NOT NULL,
    website_url        text,
    domain             text,
    verification_token text,
    verified_at        timestamptz,
    updated_at         timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE agent_listings
    ADD COLUMN creator_website text,
    ADD COLUMN creator_domain text,
    ADD COLUMN creator_domain_verified boolean NOT NULL DEFAULT false;
