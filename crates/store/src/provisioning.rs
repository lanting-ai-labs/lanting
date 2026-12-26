//! Idempotent provisioning of the development scope.
//!
//! `crates/auth` derives a deterministic `Principal` from `LANTING_DEV_TOKEN`:
//! the same token always maps to the same tenant, space, user and role. The
//! schema, however, only creates roles and tables, so the first
//! `POST /sessions` fails on the `sessions.space_id -> spaces.id` foreign key
//! until the tenant, space, user and membership rows exist.
//!
//! [`ensure_dev_scope`] fills that gap at startup. It is safe to call on every
//! boot (and from both the server and the worker at the same time): every
//! insert is `ON CONFLICT DO NOTHING`, so a repeated or concurrent call leaves
//! the existing rows untouched and still returns `Ok(())`.
//!
//! Everything runs inside a single [`TenantTx`] opened for `tenant_id`:
//!
//! * `tenants` only exposes the row whose `id` equals `app.tenant_id`, so the
//!   tenant has to be inserted in its own tenant context;
//! * `spaces` and `memberships` are tenant scoped tables protected by the
//!   usual row level security policies;
//! * `users` is a global identity table without row level security (see the
//!   comment in `migrations/0001_init.sql`). It is still written through
//!   `TenantTx` instead of a raw pool connection: the transaction is the only
//!   handle this crate exposes, and keeping every statement of the
//!   provisioning in one transaction makes it atomic.

use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::tx::TenantTx;

/// Placeholder name of the dev tenant.
const DEV_TENANT_NAME: &str = "Dev Tenant";
/// Placeholder name of the dev space.
const DEV_SPACE_NAME: &str = "Dev Space";
/// Placeholder display name of the dev user.
const DEV_USER_DISPLAY_NAME: &str = "Dev User";

/// Slug of the dev tenant.
///
/// Derived from the tenant id so two dev tokens (which derive different
/// tenant ids) never compete for the globally unique `tenants.slug`.
fn dev_tenant_slug(tenant_id: TenantId) -> String {
    format!("dev-{tenant_id}")
}

/// Placeholder email of the dev user.
///
/// Derived from the user id so it is unique per dev token and unmistakably
/// synthetic: `.invalid` is reserved by RFC 2606 and can never be a real
/// mailbox.
fn dev_user_email(user_id: UserId) -> String {
    format!("dev-{user_id}@dev.invalid")
}

/// Makes sure the dev tenant, user, space and membership exist.
///
/// The call is idempotent: rows that already exist are left alone and the
/// function still returns `Ok(())`. A missing row is created with placeholder
/// values derived from the ids, so no secret or real identity is ever stored.
///
/// `role` is the membership role (`owner`, `admin`, `member` or `viewer`); an
/// existing membership keeps the role it already has.
pub async fn ensure_dev_scope(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> Result<()> {
    let mut tx = store.begin_tenant(tenant_id).await?;

    // Order matters: `spaces` references `tenants`, and `memberships`
    // references all three.
    ensure_tenant(&mut tx).await?;
    ensure_user(&mut tx, user_id).await?;
    ensure_space(&mut tx, space_id).await?;
    ensure_membership(&mut tx, space_id, user_id, role).await?;

    tx.commit().await?;

    Ok(())
}

/// Creates the tenant of `tx` unless it already exists.
async fn ensure_tenant(tx: &mut TenantTx<'_>) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let slug = dev_tenant_slug(tenant_id);

    let inserted = sqlx::query(
        "INSERT INTO tenants (id, slug, name)
         VALUES ($1, $2, $3)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(tenant_id.into_inner())
    .bind(&slug)
    .bind(DEV_TENANT_NAME)
    .execute(tx.conn())
    .await?
    .rows_affected();

    if inserted == 0 {
        // `tenants` only exposes the row whose id equals `app.tenant_id`, so
        // an existing row for this id must be visible; if it is not, the
        // conflict came from somewhere else (e.g. the slug) and the scope
        // cannot be provisioned.
        let visible: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
            .bind(tenant_id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

        if visible.is_none() {
            return Err(StoreError::Conflict(format!(
                "tenant {tenant_id} could not be provisioned"
            )));
        }
    }

    Ok(())
}

/// Creates the dev user unless it already exists.
///
/// `users` has no row level security (it is a global identity table), so the
/// insert carries no tenant predicate. It still runs on the tenant
/// transaction's connection: see the module documentation.
async fn ensure_user(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<()> {
    let email = dev_user_email(user_id);

    sqlx::query(
        "INSERT INTO users (id, email, display_name)
         VALUES ($1, $2, $3)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(user_id.into_inner())
    .bind(&email)
    .bind(DEV_USER_DISPLAY_NAME)
    .execute(tx.conn())
    .await?;

    Ok(())
}

/// Creates the space in the tenant of `tx` unless it already exists there.
async fn ensure_space(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<()> {
    let tenant_id = tx.tenant_id();

    let inserted = sqlx::query(
        "INSERT INTO spaces (id, tenant_id, name)
         VALUES ($1, $2, $3)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(space_id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(DEV_SPACE_NAME)
    .execute(tx.conn())
    .await?
    .rows_affected();

    if inserted == 0 {
        // `spaces.id` is a global primary key: a conflict may mean the space
        // already exists in *this* tenant (the idempotent case) or that the
        // id belongs to another tenant and is hidden by row level security.
        // Only the former is a success.
        let visible: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM spaces WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.into_inner())
                .bind(space_id.into_inner())
                .fetch_optional(tx.conn())
                .await?;

        if visible.is_none() {
            return Err(StoreError::Conflict(format!(
                "space {space_id} already exists outside tenant {tenant_id}"
            )));
        }
    }

    Ok(())
}

/// Creates the membership unless it already exists.
async fn ensure_membership(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> Result<()> {
    let tenant_id = tx.tenant_id();

    sqlx::query(
        "INSERT INTO memberships (tenant_id, space_id, user_id, role)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (tenant_id, space_id, user_id) DO NOTHING",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(role.as_db())
    .execute(tx.conn())
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenant_id(n: u128) -> TenantId {
        TenantId::new(Uuid::from_u128(n))
    }

    fn user_id(n: u128) -> UserId {
        UserId::new(Uuid::from_u128(n))
    }

    #[test]
    fn tenant_slug_is_deterministic_and_unique_per_tenant() {
        let first = dev_tenant_slug(tenant_id(1));
        let second = dev_tenant_slug(tenant_id(2));

        assert_eq!(first, dev_tenant_slug(tenant_id(1)));
        assert_ne!(first, second);
        assert!(first.starts_with("dev-"));
        assert!(first.contains(&tenant_id(1).to_string()));
    }

    #[test]
    fn user_email_is_deterministic_and_uses_the_reserved_invalid_tld() {
        let first = dev_user_email(user_id(1));
        let second = dev_user_email(user_id(2));

        assert_eq!(first, dev_user_email(user_id(1)));
        assert_ne!(first, second);
        assert!(first.starts_with("dev-"));
        assert!(first.ends_with("@dev.invalid"));
        assert!(first.contains(&user_id(1).to_string()));
    }

    #[test]
    fn membership_roles_match_the_database_check_constraint() {
        // `memberships.role` is constrained to these four values; the store
        // writes `Role::as_db`, so the mapping must never drift.
        let values: Vec<&str> = Role::ALL.into_iter().map(Role::as_db).collect();
        assert_eq!(values, vec!["owner", "admin", "member", "viewer"]);
    }

    #[tokio::test]
    async fn ensure_dev_scope_is_idempotent() {
        let url = match std::env::var("LANTING_TEST_DATABASE_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                println!(
                    "skipping: set LANTING_TEST_DATABASE_URL to run the PostgreSQL provisioning test"
                );
                return;
            }
        };

        let store = Store::connect(&url)
            .await
            .expect("connect to the test database");
        if let Err(err) = store.migrate().await {
            // A database that is already migrated and only exposes the
            // application role cannot run DDL, which is not a failure for the
            // repositories, but this test needs the schema to be in place.
            println!("skipping: could not apply the migrations: {err}");
            return;
        }

        // Random ids keep the test independent of rows a previous run left
        // behind; the call itself is idempotent for the ids it is given.
        let tenant = TenantId::new(Uuid::new_v4());
        let space = SpaceId::new(Uuid::new_v4());
        let user = UserId::new(Uuid::new_v4());

        ensure_dev_scope(&store, tenant, space, user, Role::Owner)
            .await
            .expect("first provisioning succeeds");
        // A second call must be a no-op, not a duplicate key error.
        ensure_dev_scope(&store, tenant, space, user, Role::Owner)
            .await
            .expect("second provisioning is idempotent");

        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        let tenant_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM tenants WHERE id = $1")
            .bind(tenant.into_inner())
            .fetch_one(tx.conn())
            .await
            .expect("count tenants");
        let space_rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM spaces WHERE tenant_id = $1 AND id = $2")
                .bind(tenant.into_inner())
                .bind(space.into_inner())
                .fetch_one(tx.conn())
                .await
                .expect("count spaces");
        let membership_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM memberships
              WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
        )
        .bind(tenant.into_inner())
        .bind(space.into_inner())
        .bind(user.into_inner())
        .fetch_one(tx.conn())
        .await
        .expect("count memberships");
        let role: String = sqlx::query_scalar(
            "SELECT role FROM memberships
              WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
        )
        .bind(tenant.into_inner())
        .bind(space.into_inner())
        .bind(user.into_inner())
        .fetch_one(tx.conn())
        .await
        .expect("load membership role");
        let user_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE id = $1")
            .bind(user.into_inner())
            .fetch_one(tx.conn())
            .await
            .expect("count users");
        tx.commit().await.expect("commit");

        assert_eq!(tenant_rows, 1);
        assert_eq!(space_rows, 1);
        assert_eq!(membership_rows, 1);
        assert_eq!(role, "owner");
        assert_eq!(user_rows, 1);
    }
}
