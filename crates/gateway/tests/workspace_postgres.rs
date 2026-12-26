//! PostgreSQL-backed tests for the OIDC team and invitation lifecycle.

use lanting_auth::{AuthenticatedIdentity, PrincipalResolver};
use lanting_authz::Role;
use lanting_gateway::{Backend, PgBackend, PgPrincipalResolver};
use lanting_store::{Store, identities, memberships, spaces, tenants, users};
use lanting_types::{TenantId, UserId};
use uuid::Uuid;

const TEST_DATABASE_URL_ENV: &str = "LANTING_TEST_DATABASE_URL";

#[tokio::test]
async fn oidc_membership_and_invitation_flow_uses_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let owner_email = format!("owner-{}@example.invalid", Uuid::new_v4());
    let invitee_email = format!("invitee-{}@example.invalid", Uuid::new_v4());
    let issuer = "https://idp.example.invalid";
    let owner_subject = format!("owner-{}", Uuid::new_v4());
    let invitee_subject = format!("invitee-{}", Uuid::new_v4());

    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("workspace-{}", tenant), "Workspace Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let owner = users::upsert_by_email(&mut tx, &owner_email, "Owner")
        .await
        .expect("create owner");
    identities::upsert(
        &mut tx,
        owner.id,
        issuer,
        &owner_subject,
        Some(&owner_email),
    )
    .await
    .expect("bind owner");
    memberships::upsert(&mut tx, space.id, owner.id, Role::Owner)
        .await
        .expect("create owner membership");
    tx.commit().await.expect("commit tenant");

    let owner_identity = AuthenticatedIdentity {
        tenant_id: tenant,
        user_id: UserId::new(Uuid::new_v4()),
        issuer: issuer.to_owned(),
        subject: owner_subject,
        email: Some(owner_email),
        display_name: Some("Owner".to_owned()),
        is_dev: false,
    };
    let resolver = PgPrincipalResolver::new(store.clone());
    let principal = resolver
        .resolve(&owner_identity, None)
        .await
        .expect("resolve owner membership");
    assert_eq!(principal.user_id, owner.id);
    assert_eq!(principal.space_id, space.id);
    assert_eq!(principal.role, Role::Owner);

    let backend = PgBackend::new(store);
    let me = backend.me(&owner_identity).await.expect("load me");
    assert_eq!(me.user_id, owner.id);
    assert_eq!(me.memberships.len(), 1);

    let conflict = backend
        .update_member_role(tenant, space.id, owner.id, Role::Member)
        .await
        .expect_err("the last owner cannot be demoted");
    assert!(conflict.is_conflict());

    let created = backend
        .create_invitation(tenant, space.id, owner.id, &invitee_email, Role::Member)
        .await
        .expect("create invitation");
    let invitee_identity = AuthenticatedIdentity {
        tenant_id: tenant,
        user_id: UserId::new(Uuid::new_v4()),
        issuer: issuer.to_owned(),
        subject: invitee_subject,
        email: Some(invitee_email),
        display_name: Some("Invitee".to_owned()),
        is_dev: false,
    };
    let accepted = backend
        .accept_invitation(&invitee_identity, &created.token)
        .await
        .expect("accept invitation");
    assert_eq!(accepted.memberships.len(), 1);
    assert_eq!(accepted.memberships[0].role, Role::Member);

    let reused = backend
        .accept_invitation(&invitee_identity, &created.token)
        .await
        .expect_err("an invitation is single use");
    assert!(reused.is_conflict());
}
