-- Environment-configured SAML 2.0 SSO state.
--
-- Both tables are global because they are resolved before an authenticated
-- tenant context exists. Assertion IDs are retained until their replay window
-- expires; authorization codes are one-time and exchanged for a short-lived
-- Lanting session token by the public callback endpoint.

CREATE TABLE saml_assertions (
    assertion_id text        PRIMARY KEY,
    expires_at   timestamptz NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE saml_auth_requests (
    relay_state  text        PRIMARY KEY,
    request_id   text        NOT NULL UNIQUE,
    redirect_uri text        NOT NULL,
    client_state text        NOT NULL,
    expires_at   timestamptz NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE saml_auth_codes (
    code_hash    text        PRIMARY KEY,
    tenant_id    uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    issuer       text        NOT NULL,
    subject      text        NOT NULL,
    email        text        NOT NULL,
    display_name text        NOT NULL,
    redirect_uri text        NOT NULL,
    client_state text        NOT NULL,
    expires_at   timestamptz NOT NULL,
    consumed_at  timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now()
);
