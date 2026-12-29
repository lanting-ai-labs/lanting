-- Workspace audit webhook configuration and durable delivery outbox.
--
-- Secrets are sealed with LANTING_MASTER_KEY and never returned after the
-- creation/rotation response. Every audit event written while streaming is
-- enabled gets an outbox row in the same transaction, so delivery retries do
-- not lose events.

CREATE TABLE audit_webhooks (
    tenant_id            uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id             uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    enabled              boolean     NOT NULL DEFAULT false,
    endpoint             text        NOT NULL CHECK (char_length(endpoint) BETWEEN 1 AND 2048),
    secret_ciphertext    bytea       NOT NULL CHECK (octet_length(secret_ciphertext) >= 16),
    secret_nonce         bytea       NOT NULL CHECK (octet_length(secret_nonce) = 12),
    created_by_user_id   uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at           timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now(),
    last_delivery_at     timestamptz,
    last_error           text        CHECK (last_error IS NULL OR char_length(last_error) <= 1000),
    consecutive_failures integer     NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    PRIMARY KEY (tenant_id, space_id)
);

ALTER TABLE audit_webhooks ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit_webhooks FORCE ROW LEVEL SECURITY;
CREATE POLICY audit_webhooks_tenant_isolation ON audit_webhooks
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

CREATE TABLE audit_webhook_deliveries (
    id               uuid        PRIMARY KEY,
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id         uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    audit_event_id   bigint      NOT NULL REFERENCES audit_events (id) ON DELETE CASCADE,
    attempts         integer     NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 8),
    next_attempt_at  timestamptz NOT NULL DEFAULT now(),
    delivered_at     timestamptz,
    failed_at        timestamptz,
    last_http_status integer,
    last_error       text        CHECK (last_error IS NULL OR char_length(last_error) <= 1000),
    created_at       timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, audit_event_id),
    CHECK (delivered_at IS NULL OR failed_at IS NULL)
);

CREATE INDEX audit_webhook_deliveries_tenant_pending_idx
    ON audit_webhook_deliveries
       (tenant_id, delivered_at, failed_at, next_attempt_at, created_at);

ALTER TABLE audit_webhook_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit_webhook_deliveries FORCE ROW LEVEL SECURITY;
CREATE POLICY audit_webhook_deliveries_tenant_isolation ON audit_webhook_deliveries
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
