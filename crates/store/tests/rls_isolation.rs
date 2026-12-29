//! Integration tests that need a PostgreSQL instance.
//!
//! Point `LANTING_TEST_DATABASE_URL` at a throwaway database, for example
//! `postgres://lanting:lanting@localhost:5432/lanting_test`. When the variable is unset
//! every test prints a skip note and returns, so `cargo test` stays green on a
//! machine without a database.
//!
//! `LANTING_TEST_DATABASE_URL` normally connects as a superuser, because the tests
//! apply the migrations and creating tables needs DDL. A superuser bypasses row
//! level security, so the two probes that prove the policies really reject
//! foreign rows can only run as a role that is subject to them. Set
//! `LANTING_TEST_APP_DATABASE_URL` (for example
//! `postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting_test`) to a
//! connection for the application role and the probes run there; without it
//! they fall back to `LANTING_TEST_DATABASE_URL` and skip themselves when that
//! role is a superuser. The credentials above are the local placeholders from
//! `deploy/docker-compose.yml`, not secrets.

use chrono::{Duration, Utc};
use lanting_authz::Role as AuthzRole;
use lanting_store::{
    Store, agent_actions, agent_store, agents, artifact_exports, artifacts, builder_profiles,
    compliance, credentials, events, github_connections, hooks, identities, integrations,
    invitations, locked_chat, memberships, memories, messages, runs, scim_users, service_accounts,
    session_drafts, sessions, spaces, tenants, usage, user_files, users,
};
use lanting_types::{EventSeq, Part, Role, RunEventKind, RunId, SessionId, SpaceId, TenantId};
use serde_json::json;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

const TEST_DATABASE_URL_ENV: &str = "LANTING_TEST_DATABASE_URL";
/// Optional connection for a role that is subject to row level security.
const TEST_APP_DATABASE_URL_ENV: &str = "LANTING_TEST_APP_DATABASE_URL";

/// A store handle plus a raw pool used for the probes that must bypass the
/// repository layer.
struct TestDb {
    store: Store,
    raw: PgPool,
    /// Pool for the role that is subject to row level security, when
    /// `LANTING_TEST_APP_DATABASE_URL` is set.
    app: Option<PgPool>,
    /// Store backed by the role that is subject to row level security.
    app_store: Option<Store>,
}

impl TestDb {
    /// Returns `None` when the test should be skipped.
    async fn connect() -> Option<Self> {
        let url = match std::env::var(TEST_DATABASE_URL_ENV) {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                println!(
                    "skipping: set {TEST_DATABASE_URL_ENV} to run the PostgreSQL integration tests"
                );
                return None;
            }
        };

        let raw = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect to the test database");
        let store = Store::connect(&url).await.expect("build the store pool");

        if let Err(err) = store.migrate().await {
            // A database that is already migrated and only exposes the
            // application role cannot run DDL, which is not a failure.
            let migrated: Option<String> =
                sqlx::query_scalar("SELECT to_regclass('public.sessions')::text")
                    .fetch_one(&raw)
                    .await
                    .unwrap_or(None);
            if migrated.is_none() {
                panic!("could not apply the migrations: {err}");
            }
            println!("note: migrations were not applied by this run: {err}");
        }

        // The application role cannot migrate and does not need to: the
        // administrative connection above already did.
        let (app, app_store) = match std::env::var(TEST_APP_DATABASE_URL_ENV) {
            Ok(url) if !url.trim().is_empty() => {
                let pool = PgPoolOptions::new()
                    .max_connections(2)
                    .connect(&url)
                    .await
                    .expect("connect to the application test database");
                let store = Store::connect(&url)
                    .await
                    .expect("build the application-role store");
                (Some(pool), Some(store))
            }
            _ => (None, None),
        };

        Some(Self {
            store,
            raw,
            app,
            app_store,
        })
    }

    /// The pool the probes that need enforced row level security run on.
    ///
    /// Prefers `LANTING_TEST_APP_DATABASE_URL`, which is expected to connect as
    /// `lanting_app` (no superuser, no BYPASSRLS), and falls back to the
    /// administrative pool otherwise.
    fn probe_pool(&self) -> &PgPool {
        self.app.as_ref().unwrap_or(&self.raw)
    }
}

/// `true` when the role behind `pool` is actually subject to row level
/// security.
async fn rls_enforced(pool: &PgPool) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT NOT (rolsuper OR rolbypassrls)
           FROM pg_roles
          WHERE rolname = current_user",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

/// Identifiers of one seeded tenant.
struct Seeded {
    tenant: TenantId,
    space: SpaceId,
    session: SessionId,
    run: RunId,
}

/// Creates a tenant with one space, session, message, run and two events.
async fn seed_tenant(db: &TestDb) -> Seeded {
    let tenant = TenantId::new(Uuid::new_v4());
    let slug = format!("test-{}", &tenant.to_string()[..8]);

    let mut tx = db.store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &slug, "Test Tenant")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "test space")
        .await
        .expect("create space");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "hello",
            temporary: false,
            group_chat: false,
            created_by_user_id: None,
        },
    )
    .await
    .expect("create session");
    messages::insert(
        &mut tx,
        messages::NewMessage {
            session_id: session.id,
            role: Role::User,
            parts: &[Part::Text {
                text: "hi".to_owned(),
            }],
            run_id: None,
        },
    )
    .await
    .expect("insert message");
    let run = runs::create(
        &mut tx,
        runs::NewRun {
            session_id: session.id,
            parent_run_id: None,
            agent_id: None,
            created_by_user_id: None,
            model: "demo-model",
            budget: None,
        },
    )
    .await
    .expect("create run");
    runs::append_event(
        &mut tx,
        run.id,
        &RunEventKind::RunStarted {
            model: "demo-model".to_owned(),
        },
    )
    .await
    .expect("append run started");
    runs::append_event(
        &mut tx,
        run.id,
        &RunEventKind::MessageDelta {
            text: "hi".to_owned(),
        },
    )
    .await
    .expect("append message delta");
    tx.commit().await.expect("commit");

    Seeded {
        tenant,
        space: space.id,
        session: session.id,
        run: run.id,
    }
}

/// Records one usage row and one BYOK credential in `seeded`'s tenant and
/// returns the id of the credential.
async fn seed_m1_rows(db: &TestDb, seeded: &Seeded) -> Uuid {
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");

    usage::insert(
        &mut tx,
        usage::NewUsage {
            session_id: seeded.session,
            run_id: seeded.run,
            provider: "openai",
            model: "demo-model",
            input_tokens: 10,
            output_tokens: 5,
        },
    )
    .await
    .expect("insert usage record");

    let credential = credentials::insert(
        &mut tx,
        credentials::NewCredential {
            space_id: seeded.space,
            provider: "openai",
            label: "test key",
            ciphertext: b"placeholder-ciphertext",
            nonce: b"placeholder!",
        },
    )
    .await
    .expect("insert credential");

    tx.commit().await.expect("commit");

    credential.id
}

#[tokio::test]
async fn tenant_context_hides_the_rows_of_another_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;

    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");

    // Own rows are visible.
    assert_eq!(
        sessions::get(&mut tx, a.session)
            .await
            .expect("own session")
            .id,
        a.session
    );
    assert_eq!(
        messages::list_by_session(&mut tx, a.session, 50)
            .await
            .expect("own messages")
            .len(),
        1
    );
    assert_eq!(
        events::list_from(&mut tx, a.run, EventSeq::new(0), 100)
            .await
            .expect("own events")
            .len(),
        2
    );

    // Rows of tenant B are invisible.
    assert!(
        sessions::get(&mut tx, b.session)
            .await
            .expect_err("session of another tenant must not be readable")
            .is_not_found()
    );
    assert!(
        runs::get(&mut tx, b.run)
            .await
            .expect_err("run of another tenant must not be readable")
            .is_not_found()
    );
    assert!(
        messages::list_by_session(&mut tx, b.session, 50)
            .await
            .expect("messages of another tenant")
            .is_empty(),
        "messages of tenant B must not leak into tenant A"
    );
    assert!(
        events::list_from(&mut tx, b.run, EventSeq::new(0), 100)
            .await
            .expect("events of another tenant")
            .is_empty(),
        "run events of tenant B must not leak into tenant A"
    );

    // A list call never crosses the tenant boundary either.
    let listed = sessions::list(
        &mut tx,
        sessions::SessionFilter {
            space_id: None,
            project_id: None,
            archived: None,
            limit: 200,
            offset: 0,
        },
    )
    .await
    .expect("list sessions");
    assert!(listed.iter().all(|row| row.tenant_id == a.tenant));
    assert!(!listed.iter().any(|row| row.id == b.session));

    // Writing into another tenant's session is refused as well.
    let err = messages::insert(
        &mut tx,
        messages::NewMessage {
            session_id: b.session,
            role: Role::User,
            parts: &[],
            run_id: None,
        },
    )
    .await
    .expect_err("insert into another tenant's session must fail");
    assert!(err.is_not_found());

    tx.commit().await.expect("commit");
}

#[tokio::test]
async fn recent_message_pages_walk_backwards_with_a_stable_cursor() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let seed_message = messages::list_by_session(&mut tx, seeded.session, 10)
        .await
        .expect("list seed message")[0]
        .id;
    tx.commit().await.expect("commit seed read");

    let mut inserted = Vec::new();
    for index in 1..=4 {
        let mut tx = db
            .store
            .begin_tenant(seeded.tenant)
            .await
            .expect("begin message insert");
        let row = messages::insert(
            &mut tx,
            messages::NewMessage {
                session_id: seeded.session,
                role: if index % 2 == 0 {
                    Role::Assistant
                } else {
                    Role::User
                },
                parts: &[Part::Text {
                    text: format!("page message {index}"),
                }],
                run_id: None,
            },
        )
        .await
        .expect("insert page message");
        tx.commit().await.expect("commit page message");
        inserted.push(row.id);
    }

    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin latest page");
    let latest = messages::list_recent_by_session(&mut tx, seeded.session, 2)
        .await
        .expect("list latest page");
    assert_eq!(
        latest.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![inserted[2], inserted[3]]
    );
    let older = messages::list_recent_before_message(&mut tx, seeded.session, inserted[2], 3)
        .await
        .expect("list older page");
    assert_eq!(
        older.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![seed_message, inserted[0], inserted[1]]
    );
    let first = messages::list_recent_before_message(&mut tx, seeded.session, inserted[0], 2)
        .await
        .expect("list first page");
    assert_eq!(
        first.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![seed_message]
    );
    assert!(
        messages::list_recent_before_message(
            &mut tx,
            seeded.session,
            lanting_types::MessageId::new(Uuid::from_u128(0xffff)),
            2,
        )
        .await
        .expect_err("missing cursor")
        .is_not_found()
    );
    tx.commit().await.expect("commit page reads");
}

#[tokio::test]
async fn queries_without_tenant_context_see_nothing() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    // There has to be something to hide.
    let seeded = seed_tenant(&db).await;

    let pool = db.probe_pool();
    if !rls_enforced(pool).await {
        println!(
            "skipping: the connected role is a superuser or may bypass row level security, \
             so the policies are not applied; set {TEST_APP_DATABASE_URL_ENV} to a connection \
             for a role that is subject to row level security to run this probe"
        );
        return;
    }

    let probe = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sessions")
        .fetch_one(pool)
        .await;

    match probe {
        // `current_setting('app.tenant_id')` raises when it was never set,
        // which is the intended fail closed behaviour.
        Err(err) => println!("no tenant context: query failed as designed: {err}"),
        Ok(count) => assert_eq!(
            count, 0,
            "a query without tenant context must not see the session {} of tenant {}",
            seeded.session, seeded.tenant
        ),
    }
}

#[tokio::test]
async fn with_check_rejects_writes_for_another_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;

    let pool = db.probe_pool();
    if !rls_enforced(pool).await {
        println!(
            "skipping: the connected role is a superuser or may bypass row level security, \
             so the policies are not applied; set {TEST_APP_DATABASE_URL_ENV} to a connection \
             for a role that is subject to row level security to run this probe"
        );
        return;
    }

    let mut tx = pool.begin().await.expect("begin raw transaction");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(a.tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("install tenant context");

    let insert = sqlx::query(
        "INSERT INTO sessions (id, tenant_id, space_id, title) VALUES ($1, $2, $3, 'cross tenant')",
    )
    .bind(Uuid::new_v4())
    .bind(b.tenant.into_inner())
    .bind(b.space.into_inner())
    .execute(&mut *tx)
    .await;

    assert!(
        insert.is_err(),
        "WITH CHECK must reject a row that belongs to tenant {}",
        b.tenant
    );

    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn the_m1_tables_hide_the_rows_of_another_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let credential = seed_m1_rows(&db, &a).await;

    let from = Utc::now() - Duration::hours(1);
    let to = Utc::now() + Duration::hours(1);

    // Tenant A sees its own usage row and credential.
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    assert_eq!(
        usage::count_runs(&mut tx, a.space, from, to)
            .await
            .expect("own usage"),
        1,
        "tenant A must see its own usage record"
    );
    assert_eq!(
        credentials::list_redacted(&mut tx, Some(a.space), 200)
            .await
            .expect("own credentials")
            .len(),
        1,
        "tenant A must see its own credential"
    );
    let secret = credentials::find_live_by_providers(
        &mut tx,
        a.space,
        &["claude".to_owned(), "openai".to_owned()],
    )
    .await
    .expect("find credential by provider alias")
    .expect("credential exists");
    assert_eq!(secret.provider, "openai");
    tx.commit().await.expect("commit tenant a");

    // The same rows are invisible in tenant B, both through the explicit
    // `tenant_id` predicate and through the row level security policy.
    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert_eq!(
        usage::count_runs(&mut tx, a.space, from, to)
            .await
            .expect("usage of tenant A"),
        0,
        "usage records of tenant A must not leak into tenant B"
    );
    assert!(
        credentials::list_redacted(&mut tx, None, 200)
            .await
            .expect("credentials of tenant B")
            .is_empty(),
        "provider credentials of tenant A must not leak into tenant B"
    );
    assert!(
        credentials::get_ciphertext(&mut tx, credential)
            .await
            .expect_err("credential of another tenant must not be readable")
            .is_not_found(),
        "the ciphertext of tenant A's credential must stay invisible in tenant B"
    );
    tx.commit().await.expect("commit tenant b");
}

/// Opens a raw transaction on `pool` with `tenant` installed as the row level
/// security context, so a write can be attempted outside the repository layer.
async fn raw_tx_with_tenant(
    pool: &PgPool,
    tenant: TenantId,
) -> sqlx::Transaction<'_, sqlx::Postgres> {
    let mut tx = pool.begin().await.expect("begin raw transaction");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("install tenant context");
    tx
}

/// Opens a raw application-role transaction with tenant and user context set.
async fn raw_tx_with_user(
    pool: &PgPool,
    tenant: TenantId,
    user_id: lanting_types::UserId,
) -> sqlx::Transaction<'_, sqlx::Postgres> {
    let mut tx = raw_tx_with_tenant(pool, tenant).await;
    sqlx::query(
        "SELECT set_config('app.user_id', $1, true),
                set_config('app.space_role', 'member', true),
                set_config('app.is_space_admin', 'off', true),
                set_config('app.project_acl_bypass', 'off', true),
                set_config('app.locked_chat_unlock_hash', '', true)",
    )
    .bind(user_id.to_string())
    .execute(&mut *tx)
    .await
    .expect("install user context");
    tx
}

/// Asserts that `result` is a `WITH CHECK` violation on `table`.
fn assert_rls_violation<T: std::fmt::Debug>(result: Result<T, sqlx::Error>, table: &str) {
    match result {
        Ok(value) => panic!("WITH CHECK must reject a {table} row of another tenant: {value:?}"),
        Err(err) => assert!(
            err.to_string().contains("row-level security"),
            "expected a row level security violation on {table}, got: {err}"
        ),
    }
}

#[tokio::test]
async fn with_check_rejects_cross_tenant_writes_to_the_m1_tables() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;

    let pool = db.probe_pool();
    if !rls_enforced(pool).await {
        println!(
            "skipping: the connected role is a superuser or may bypass row level security, \
             so the policies are not applied; set {TEST_APP_DATABASE_URL_ENV} to a connection \
             for a role that is subject to row level security to run this probe"
        );
        return;
    }

    let mut tx = raw_tx_with_tenant(pool, a.tenant).await;
    let usage_insert = sqlx::query(
        "INSERT INTO usage_records
             (id, tenant_id, space_id, session_id, run_id, provider, model, input_tokens, output_tokens)
         VALUES ($1, $2, $3, $4, $5, 'openai', 'demo-model', 1, 1)",
    )
    .bind(Uuid::new_v4())
    .bind(b.tenant.into_inner())
    .bind(b.space.into_inner())
    .bind(b.session.into_inner())
    .bind(b.run.into_inner())
    .execute(&mut *tx)
    .await;
    assert_rls_violation(usage_insert, "usage_records");
    tx.rollback().await.expect("rollback");

    let mut tx = raw_tx_with_tenant(pool, a.tenant).await;
    let credential_insert = sqlx::query(
        "INSERT INTO provider_credentials
             (id, tenant_id, space_id, provider, label, ciphertext, nonce)
         VALUES ($1, $2, $3, 'openai', 'cross tenant', $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(b.tenant.into_inner())
    .bind(b.space.into_inner())
    .bind(b"placeholder-ciphertext".as_slice())
    .bind(b"placeholder!".as_slice())
    .execute(&mut *tx)
    .await;
    assert_rls_violation(credential_insert, "provider_credentials");
    tx.rollback().await.expect("rollback");
}

#[tokio::test]
async fn quota_claim_skips_an_exhausted_space_and_claims_another_space() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    seed_m1_rows(&db, &seeded).await;

    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let other_space = spaces::create(&mut tx, "other space")
        .await
        .expect("create second space");
    let other_session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: other_space.id,
            project_id: None,
            title: "second space",
            temporary: false,
            group_chat: false,
            created_by_user_id: None,
        },
    )
    .await
    .expect("create second session");
    let other_run = runs::create(
        &mut tx,
        runs::NewRun {
            session_id: other_session.id,
            parent_run_id: None,
            agent_id: None,
            created_by_user_id: None,
            model: "demo-model",
            budget: None,
        },
    )
    .await
    .expect("create second run");
    tx.commit().await.expect("commit");

    let from = Utc::now() - Duration::hours(1);
    let to = Utc::now() + Duration::hours(1);
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin claim transaction");
    let claimed = runs::claim_next_with_quota(&mut tx, from, to, 1)
        .await
        .expect("claim under quota")
        .expect("second space is still eligible");
    assert_eq!(claimed.id, other_run.id);
    assert_eq!(claimed.space_id, other_space.id);
    assert!(
        runs::claim_next_with_quota(&mut tx, from, to, 1)
            .await
            .expect("second claim")
            .is_none(),
        "the exhausted first space must not be claimed"
    );
    let unlimited = runs::claim_next_with_quota(&mut tx, from, to, 0)
        .await
        .expect("unlimited claim")
        .expect("unlimited mode claims the remaining run");
    assert_eq!(unlimited.id, seeded.run);
    tx.commit().await.expect("commit claim");
}

#[tokio::test]
async fn identities_memberships_and_invitations_are_tenant_scoped() {
    let Some(db) = TestDb::connect().await else {
        return;
    };
    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;

    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let user = users::upsert_by_email(&mut tx, "member@example.invalid", "Member")
        .await
        .expect("create user");
    identities::upsert(
        &mut tx,
        user.id,
        "https://idp.example.invalid",
        "subject-a",
        Some("member@example.invalid"),
    )
    .await
    .expect("bind identity");
    memberships::upsert(&mut tx, a.space, user.id, lanting_authz::Role::Owner)
        .await
        .expect("create membership");
    scim_users::upsert(
        &mut tx,
        a.space,
        user.id,
        Some("directory-user-a"),
        "member@example.invalid",
        "Member",
        lanting_authz::Role::Owner,
        true,
    )
    .await
    .expect("create SCIM user");
    integrations::update_legal_hold(&mut tx, a.space, true, "tenant a case")
        .await
        .expect("enable legal hold");
    integrations::update_retention_days(&mut tx, a.space, Some(30))
        .await
        .expect("set retention while held");
    let empty_strings: Vec<String> = Vec::new();
    let agent = agents::create(
        &mut tx,
        agents::NewAgent {
            space_id: a.space,
            name: "tenant-a-agent",
            description: "tenant a",
            system_prompt: "",
            model: "mock-model",
            tools: &empty_strings,
            skills: &empty_strings,
            budget: None,
            conversation_starters: &empty_strings,
            knowledge_collection_ids: &[],
            actions: &json!([]),
            created_by_user_id: user.id,
        },
    )
    .await
    .expect("create agent");
    invitations::create(
        &mut tx,
        invitations::NewInvitation {
            space_id: a.space,
            email: "invitee@example.invalid",
            role: lanting_authz::Role::Member,
            token_hash: "tenant-a-token-hash",
            created_by: Some(user.id),
            expires_at: Utc::now() + Duration::days(1),
        },
    )
    .await
    .expect("create invitation");
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a read");
    assert!(
        identities::find_user(&mut tx, "https://idp.example.invalid", "subject-a")
            .await
            .expect("find identity")
            .is_some()
    );
    assert_eq!(
        memberships::list_for_user(&mut tx, user.id)
            .await
            .expect("list memberships")
            .len(),
        1
    );
    assert_eq!(
        invitations::list(&mut tx, a.space)
            .await
            .expect("list invitations")
            .len(),
        1
    );
    assert!(
        scim_users::get(&mut tx, a.space, user.id)
            .await
            .expect("read SCIM user")
            .is_some()
    );
    assert_eq!(
        scim_users::list(&mut tx, a.space)
            .await
            .expect("list SCIM users")
            .len(),
        1
    );
    assert!(
        integrations::is_legal_hold_enabled(&mut tx, a.space)
            .await
            .expect("read legal hold")
    );
    assert!(
        integrations::retention_policies(&mut tx)
            .await
            .expect("list retention policies")
            .is_empty(),
        "legal hold must suppress retention cleanup"
    );
    assert_eq!(
        compliance::search(
            &mut tx,
            a.space,
            &compliance::ComplianceFilter {
                limit: 100,
                ..compliance::ComplianceFilter::default()
            },
        )
        .await
        .expect("search compliance")
        .len(),
        1
    );
    assert_eq!(
        agents::list_versions(&mut tx, a.space, agent.id)
            .await
            .expect("list agent versions")
            .len(),
        1
    );
    tx.commit().await.expect("commit tenant a read");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert!(
        identities::find_user(&mut tx, "https://idp.example.invalid", "subject-a")
            .await
            .expect("find foreign identity")
            .is_none()
    );
    assert!(
        invitations::list(&mut tx, a.space)
            .await
            .expect("list foreign invitations")
            .is_empty()
    );
    assert!(
        scim_users::list(&mut tx, a.space)
            .await
            .expect("list foreign SCIM users")
            .is_empty()
    );
    assert!(
        !integrations::is_legal_hold_enabled(&mut tx, a.space)
            .await
            .expect("read foreign legal hold")
    );
    assert!(
        compliance::search(
            &mut tx,
            a.space,
            &compliance::ComplianceFilter {
                limit: 100,
                ..compliance::ComplianceFilter::default()
            },
        )
        .await
        .expect("search foreign compliance")
        .is_empty()
    );
    assert!(
        agents::get(&mut tx, agent.id).await.is_err(),
        "foreign tenants must not read the agent"
    );
    assert!(
        agents::list(&mut tx, a.space)
            .await
            .expect("list foreign agents")
            .is_empty()
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn mcp_oauth_credentials_are_isolated_per_user_and_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let alice =
        users::upsert_by_email(&mut tx, &format!("alice-{suffix}@example.invalid"), "Alice")
            .await
            .expect("create Alice");
    let bob = users::upsert_by_email(&mut tx, &format!("bob-{suffix}@example.invalid"), "Bob")
        .await
        .expect("create Bob");
    let metadata = json!({"enabled": true, "client_id": "client-1"});
    let server = integrations::create_mcp_server(
        &mut tx,
        integrations::NewMcpServer {
            space_id: a.space,
            name: "oauth",
            transport: "http",
            endpoint: Some("https://mcp.example.invalid/tools"),
            command: None,
            args: json!([]),
            bearer_ciphertext: None,
            bearer_nonce: None,
            oauth: &metadata,
            allowed_tools: &[],
            approval_policy: "ask",
        },
    )
    .await
    .expect("create MCP server");

    let alice_personal_id = Uuid::new_v4();
    let alice_work_id = Uuid::new_v4();
    let bob_connection_id = Uuid::new_v4();
    let alice_personal_oauth = json!({
        "access_token_ciphertext": "alice-cipher",
        "access_token_nonce": "alice-nonce"
    });
    let alice_work_oauth = json!({
        "access_token_ciphertext": "alice-work-cipher",
        "access_token_nonce": "alice-work-nonce"
    });
    let bob_oauth = json!({
        "access_token_ciphertext": "bob-cipher",
        "access_token_nonce": "bob-nonce"
    });

    let alice_personal = integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: alice_personal_id,
            mcp_server_id: server.id,
            user_id: alice.id,
            label: "Personal",
            account_hint: "personal.example.invalid",
            oauth: &alice_personal_oauth,
        },
    )
    .await
    .expect("store Alice personal OAuth");
    assert!(alice_personal.is_default);

    let alice_work = integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: alice_work_id,
            mcp_server_id: server.id,
            user_id: alice.id,
            label: "Work",
            account_hint: "work.example.invalid",
            oauth: &alice_work_oauth,
        },
    )
    .await
    .expect("store Alice work OAuth");
    assert!(!alice_work.is_default);

    integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: bob_connection_id,
            mcp_server_id: server.id,
            user_id: bob.id,
            label: "Bob",
            account_hint: "bob.example.invalid",
            oauth: &bob_oauth,
        },
    )
    .await
    .expect("store Bob OAuth");

    assert_eq!(
        integrations::get_mcp_user_oauth_account(&mut tx, server.id, alice.id, alice_work_id)
            .await
            .expect("load Alice work OAuth")
            .map(|account| (account.label, account.oauth)),
        Some(("Work".to_owned(), alice_work_oauth.clone()))
    );
    assert_eq!(
        integrations::get_default_mcp_user_oauth_account(&mut tx, server.id, alice.id)
            .await
            .expect("load Alice default OAuth")
            .map(|account| account.id),
        Some(alice_personal_id)
    );
    assert_eq!(
        integrations::list_mcp_user_oauth_accounts_for_server(&mut tx, server.id, alice.id)
            .await
            .expect("list Alice OAuth accounts")
            .into_iter()
            .map(|account| account.id)
            .collect::<Vec<_>>(),
        vec![alice_personal_id, alice_work_id]
    );

    integrations::set_default_mcp_user_oauth_account(&mut tx, server.id, alice.id, alice_work_id)
        .await
        .expect("make Alice work account default");
    assert_eq!(
        integrations::get_default_mcp_user_oauth_account(&mut tx, server.id, alice.id)
            .await
            .expect("reload Alice default OAuth")
            .map(|account| account.id),
        Some(alice_work_id)
    );
    assert_eq!(
        integrations::list_mcp_user_oauth_accounts(&mut tx, a.space, alice.id)
            .await
            .expect("list Alice OAuth accounts in space")
            .into_iter()
            .map(|account| (account.id, account.is_default))
            .collect::<Vec<_>>(),
        vec![(alice_work_id, true), (alice_personal_id, false)]
    );

    let deleted =
        integrations::delete_mcp_user_oauth_account(&mut tx, server.id, alice.id, alice_work_id)
            .await
            .expect("disconnect Alice work account");
    assert!(deleted.is_default);
    assert_eq!(
        integrations::get_default_mcp_user_oauth_account(&mut tx, server.id, alice.id)
            .await
            .expect("load promoted Alice OAuth")
            .map(|account| account.id),
        Some(alice_personal_id),
        "deleting the default account promotes the remaining account"
    );
    assert_eq!(
        integrations::get_mcp_user_oauth_account(&mut tx, server.id, alice.id, alice_work_id)
            .await
            .expect("reload deleted Alice work OAuth"),
        None
    );
    assert_eq!(
        integrations::get_default_mcp_user_oauth_account(&mut tx, server.id, bob.id)
            .await
            .expect("reload Bob OAuth")
            .map(|account| account.oauth),
        Some(bob_oauth.clone())
    );
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert_eq!(
        integrations::get_mcp_user_oauth_account(&mut tx, server.id, bob.id, bob_connection_id)
            .await
            .expect("foreign OAuth account lookup"),
        None
    );
    assert_eq!(
        integrations::get_default_mcp_user_oauth_account(&mut tx, server.id, bob.id)
            .await
            .expect("foreign default OAuth lookup"),
        None
    );
    assert!(
        integrations::list_mcp_user_oauth_accounts_for_server(&mut tx, server.id, bob.id)
            .await
            .expect("foreign OAuth account list")
            .is_empty()
    );
    assert!(
        integrations::upsert_mcp_user_oauth_account(
            &mut tx,
            integrations::NewMcpUserOAuthAccount {
                id: Uuid::new_v4(),
                mcp_server_id: server.id,
                user_id: bob.id,
                label: "Foreign",
                account_hint: "",
                oauth: &json!({}),
            },
        )
        .await
        .expect_err("foreign OAuth write")
        .is_not_found(),
        "a tenant must not attach OAuth credentials to another tenant's MCP server"
    );
    assert!(
        integrations::set_default_mcp_user_oauth_account(
            &mut tx,
            server.id,
            bob.id,
            bob_connection_id
        )
        .await
        .expect_err("foreign default write")
        .is_not_found(),
        "a tenant must not change defaults on another tenant's MCP server"
    );
    assert!(
        integrations::delete_mcp_user_oauth_account(&mut tx, server.id, bob.id, bob_connection_id)
            .await
            .expect_err("foreign OAuth delete")
            .is_not_found(),
        "a tenant must not delete another tenant's MCP account"
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn github_connections_are_isolated_per_user_and_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let alice = users::upsert_by_email(&mut tx, &format!("github-alice-{suffix}"), "Alice")
        .await
        .expect("create Alice");
    let bob = users::upsert_by_email(&mut tx, &format!("github-bob-{suffix}"), "Bob")
        .await
        .expect("create Bob");
    let alice_nonce = [0x11; 12];
    let bob_nonce = [0x22; 12];
    github_connections::upsert(
        &mut tx,
        github_connections::NewGitHubConnection {
            space_id: a.space,
            user_id: alice.id,
            login: "alice-github",
            display_name: "Alice on GitHub",
            avatar_url: "https://avatars.example.invalid/alice",
            ciphertext: b"alice-token-ciphertext",
            nonce: &alice_nonce,
        },
    )
    .await
    .expect("store Alice GitHub connection");
    github_connections::upsert(
        &mut tx,
        github_connections::NewGitHubConnection {
            space_id: a.space,
            user_id: bob.id,
            login: "bob-github",
            display_name: "",
            avatar_url: "",
            ciphertext: b"bob-token-ciphertext",
            nonce: &bob_nonce,
        },
    )
    .await
    .expect("store Bob GitHub connection");

    assert_eq!(
        github_connections::get(&mut tx, a.space, alice.id)
            .await
            .expect("load Alice GitHub metadata")
            .map(|row| row.login),
        Some("alice-github".to_owned())
    );
    assert_eq!(
        github_connections::get_secret(&mut tx, a.space, alice.id)
            .await
            .expect("load Alice GitHub secret"),
        Some(github_connections::GitHubConnectionSecret {
            login: "alice-github".to_owned(),
            ciphertext: b"alice-token-ciphertext".to_vec(),
            nonce: alice_nonce.to_vec(),
        })
    );
    github_connections::upsert(
        &mut tx,
        github_connections::NewGitHubConnection {
            space_id: a.space,
            user_id: alice.id,
            login: "alice-updated",
            display_name: "Updated",
            avatar_url: "",
            ciphertext: b"alice-new-ciphertext",
            nonce: &[0x33; 12],
        },
    )
    .await
    .expect("replace Alice GitHub connection");
    assert_eq!(
        github_connections::get_secret(&mut tx, a.space, alice.id)
            .await
            .expect("reload Alice GitHub secret")
            .map(|secret| (secret.login, secret.ciphertext)),
        Some(("alice-updated".to_owned(), b"alice-new-ciphertext".to_vec()))
    );
    assert!(
        github_connections::delete(&mut tx, a.space, alice.id)
            .await
            .expect("disconnect Alice GitHub")
    );
    assert_eq!(
        github_connections::get(&mut tx, a.space, alice.id)
            .await
            .expect("reload deleted Alice GitHub connection"),
        None
    );
    assert_eq!(
        github_connections::get(&mut tx, a.space, bob.id)
            .await
            .expect("reload Bob GitHub connection")
            .map(|row| row.login),
        Some("bob-github".to_owned())
    );
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert_eq!(
        github_connections::get(&mut tx, a.space, bob.id)
            .await
            .expect("foreign GitHub lookup"),
        None
    );
    assert_eq!(
        github_connections::get_secret(&mut tx, a.space, bob.id)
            .await
            .expect("foreign GitHub secret lookup"),
        None
    );
    assert!(
        github_connections::upsert(
            &mut tx,
            github_connections::NewGitHubConnection {
                space_id: a.space,
                user_id: bob.id,
                login: "foreign",
                display_name: "",
                avatar_url: "",
                ciphertext: b"foreign-ciphertext",
                nonce: &[0x44; 12],
            },
        )
        .await
        .expect_err("foreign GitHub write")
        .is_not_found()
    );
    assert!(
        !github_connections::delete(&mut tx, a.space, bob.id)
            .await
            .expect("foreign GitHub delete")
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn managed_hooks_are_isolated_per_space_and_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };
    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let other_space = spaces::create(&mut tx, "Other")
        .await
        .expect("create second space");
    let admin = users::upsert_by_email(
        &mut tx,
        &format!("hooks-{}@example.invalid", Uuid::new_v4()),
        "Hook Admin",
    )
    .await
    .expect("create hook admin");
    let template = json!({"command": "${tool_input.command}"});
    let hook = hooks::create(
        &mut tx,
        hooks::NewAgentHook {
            space_id: a.space,
            name: "shell-policy",
            event: "PreToolUse",
            matcher: "^Bash$",
            handler_type: "mcp_tool",
            server_name: Some("scanner"),
            tool_name: Some("scan_command"),
            command: None,
            input_template: &template,
            timeout_secs: 30,
            enabled: true,
            created_by_user_id: admin.id,
        },
    )
    .await
    .expect("create managed hook");
    assert_eq!(
        hooks::list_enabled_for_event(&mut tx, a.space, "PreToolUse")
            .await
            .expect("list enabled hooks")
            .len(),
        1
    );
    assert!(
        hooks::list(&mut tx, other_space.id)
            .await
            .expect("list other space hooks")
            .is_empty()
    );
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert!(
        hooks::list(&mut tx, a.space)
            .await
            .expect("list foreign hooks")
            .is_empty()
    );
    assert!(
        hooks::get(&mut tx, hook.id)
            .await
            .expect_err("foreign hook lookup")
            .is_not_found()
    );
    assert!(
        hooks::update(
            &mut tx,
            hook.id,
            hooks::UpdateAgentHook {
                name: "foreign",
                event: "PreToolUse",
                matcher: "",
                handler_type: "mcp_tool",
                server_name: Some("scanner"),
                tool_name: Some("scan"),
                command: None,
                input_template: &template,
                timeout_secs: 30,
                enabled: false,
            },
        )
        .await
        .expect_err("foreign hook update")
        .is_not_found()
    );
    assert!(
        hooks::delete(&mut tx, hook.id)
            .await
            .expect_err("foreign hook delete")
            .is_not_found()
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn service_accounts_and_tokens_are_isolated_per_tenant_and_space() {
    let Some(db) = TestDb::connect().await else {
        return;
    };
    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let other_space = spaces::create(&mut tx, "Other")
        .await
        .expect("create second space");
    let owner = users::upsert_by_email(
        &mut tx,
        &format!("service-owner-{}@example.invalid", Uuid::new_v4()),
        "Service Owner",
    )
    .await
    .expect("create owner");
    memberships::upsert(&mut tx, a.space, owner.id, AuthzRole::Owner)
        .await
        .expect("grant owner");
    let account = service_accounts::create(
        &mut tx,
        service_accounts::NewServiceAccount {
            space_id: a.space,
            name: "release-automation",
            role: AuthzRole::Owner,
            created_by_user_id: owner.id,
        },
    )
    .await
    .expect("create service account");
    assert_eq!(
        memberships::owner_count(&mut tx, a.space)
            .await
            .expect("count human owners"),
        1
    );
    assert_eq!(
        memberships::list(&mut tx, a.space)
            .await
            .expect("list visible members")
            .len(),
        1
    );
    assert!(
        service_accounts::list(&mut tx, other_space.id)
            .await
            .expect("list other space service accounts")
            .is_empty()
    );
    let token_hash = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token = service_accounts::create_token(
        &mut tx,
        service_accounts::NewServiceAccountToken {
            space_id: a.space,
            service_account_id: account.id,
            name: "runner",
            token_hash: &token_hash,
            scopes: &["codex".to_owned()],
            expires_at: Utc::now() + Duration::hours(1),
            created_by_user_id: owner.id,
        },
    )
    .await
    .expect("create token");
    tx.commit().await.expect("commit tenant a");

    let principal = db
        .store
        .lookup_service_account_token(&token_hash)
        .await
        .expect("lookup service account token")
        .expect("live service account token");
    assert_eq!(principal.tenant_id, a.tenant);
    assert_eq!(principal.space_id, a.space);
    assert_eq!(principal.service_account_id, account.id);
    assert_eq!(principal.role, AuthzRole::Owner);

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert!(
        service_accounts::list(&mut tx, a.space)
            .await
            .expect("list foreign service accounts")
            .is_empty()
    );
    assert!(
        service_accounts::get(&mut tx, account.id)
            .await
            .expect_err("foreign service account lookup")
            .is_not_found()
    );
    assert!(
        service_accounts::list_tokens(&mut tx, a.space, account.id)
            .await
            .expect_err("foreign service account token list")
            .is_not_found()
    );
    assert!(
        service_accounts::set_enabled(&mut tx, account.id, false)
            .await
            .expect_err("foreign service account disable")
            .is_not_found()
    );
    tx.commit().await.expect("commit tenant b");

    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a disable");
    service_accounts::set_enabled(&mut tx, account.id, false)
        .await
        .expect("disable service account");
    tx.commit().await.expect("commit disable");
    assert!(
        db.store
            .lookup_service_account_token(&token_hash)
            .await
            .expect("lookup disabled token")
            .is_none()
    );
    assert!(token.revoked_at.is_none());
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin token read");
    let tokens = service_accounts::list_tokens(&mut tx, a.space, account.id)
        .await
        .expect("list disabled tokens");
    assert_eq!(tokens.len(), 1);
    assert!(tokens[0].revoked_at.is_some());
    tx.commit().await.expect("commit token read");
}

#[tokio::test]
async fn agent_action_oauth_credentials_are_isolated_per_user_and_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let alice = users::upsert_by_email(
        &mut tx,
        &format!("action-alice-{suffix}@example.invalid"),
        "Alice",
    )
    .await
    .expect("create Alice");
    let bob = users::upsert_by_email(
        &mut tx,
        &format!("action-bob-{suffix}@example.invalid"),
        "Bob",
    )
    .await
    .expect("create Bob");
    let actions = json!([]);
    let agent = agents::create(
        &mut tx,
        agents::NewAgent {
            space_id: a.space,
            name: "oauth-actions",
            description: "",
            system_prompt: "",
            model: "mock-model",
            tools: &[],
            skills: &[],
            budget: None,
            conversation_starters: &[],
            knowledge_collection_ids: &[],
            actions: &actions,
            created_by_user_id: alice.id,
        },
    )
    .await
    .expect("create Agent");

    let alice_oauth = json!({
        "access_token_ciphertext": "alice-cipher",
        "access_token_nonce": "alice-nonce"
    });
    let bob_oauth = json!({
        "access_token_ciphertext": "bob-cipher",
        "access_token_nonce": "bob-nonce"
    });
    agent_actions::set_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id, &alice_oauth)
        .await
        .expect("store Alice Action OAuth");
    agent_actions::set_agent_action_oauth(&mut tx, agent.id, "lookup", bob.id, &bob_oauth)
        .await
        .expect("store Bob Action OAuth");
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id)
            .await
            .expect("load Alice Action OAuth"),
        Some(alice_oauth.clone())
    );
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", bob.id)
            .await
            .expect("load Bob Action OAuth"),
        Some(bob_oauth.clone())
    );
    assert_eq!(
        agent_actions::list_agent_action_oauth(&mut tx, a.space, alice.id)
            .await
            .expect("list Alice Action OAuth")
            .len(),
        1
    );
    assert_eq!(
        agent_actions::list_agent_action_oauth_for_agent(&mut tx, agent.id, bob.id)
            .await
            .expect("list Bob Action OAuth for Agent")
            .get("lookup"),
        Some(&bob_oauth)
    );

    agent_actions::delete_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id)
        .await
        .expect("disconnect Alice");
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id)
            .await
            .expect("reload Alice Action OAuth"),
        None
    );
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", bob.id)
            .await
            .expect("reload Bob Action OAuth"),
        Some(bob_oauth)
    );
    agent_actions::set_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id, &alice_oauth)
        .await
        .expect("restore Alice Action OAuth");
    let before = json!([{
        "name": "lookup",
        "method": "GET",
        "url": "https://api.example.invalid/users",
        "auth_type": "oauth",
        "oauth_authorization_url": "https://auth.example.invalid/authorize",
        "oauth_token_url": "https://auth.example.invalid/token",
        "oauth_client_id": "client-1"
    }]);
    let after = json!([{
        "name": "lookup",
        "method": "GET",
        "url": "https://api.example.invalid/users",
        "auth_type": "oauth",
        "oauth_authorization_url": "https://auth.example.invalid/authorize",
        "oauth_token_url": "https://auth.example.invalid/token",
        "oauth_client_id": "client-2"
    }]);
    agent_actions::reconcile_agent_action_oauth(&mut tx, agent.id, &before, &after)
        .await
        .expect("revoke grants after OAuth binding change");
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id)
            .await
            .expect("reload revoked Alice Action OAuth"),
        None
    );
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", bob.id)
            .await
            .expect("reload revoked Bob Action OAuth"),
        None
    );
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert_eq!(
        agent_actions::get_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id)
            .await
            .expect("foreign Action OAuth lookup"),
        None
    );
    assert!(
        agent_actions::set_agent_action_oauth(&mut tx, agent.id, "lookup", alice.id, &json!({}))
            .await
            .expect_err("foreign Action OAuth write")
            .is_not_found(),
        "a tenant must not attach OAuth credentials to another tenant's Agent"
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn agent_store_listings_are_globally_discoverable_without_exposing_source_rows() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let owner = users::upsert_by_email(
        &mut tx,
        &format!("store-{suffix}@example.invalid"),
        "Store Owner",
    )
    .await
    .expect("create store owner");
    let actions = json!([]);
    let agent = agents::create(
        &mut tx,
        agents::NewAgent {
            space_id: a.space,
            name: "catalog-agent",
            description: "Searchable public metadata",
            system_prompt: "private source instructions",
            model: "mock-model",
            tools: &[],
            skills: &[],
            budget: None,
            conversation_starters: &[],
            knowledge_collection_ids: &[],
            actions: &actions,
            created_by_user_id: owner.id,
        },
    )
    .await
    .expect("create catalog source Agent");
    let profile = builder_profiles::upsert(
        &mut tx,
        owner.id,
        "Ada Labs",
        Some("https://docs.example.com/assistant"),
        Some("docs.example.com"),
    )
    .await
    .expect("save builder profile");
    let token = profile
        .verification_token
        .expect("pending builder verification token");
    let verified = builder_profiles::mark_verified(&mut tx, owner.id, &token)
        .await
        .expect("verify builder domain");
    assert!(verified.verified_at.is_some());
    let tags = vec!["research".to_owned()];
    let listing = agent_store::publish(&mut tx, a.space, agent.id, owner.id, "research", &tags)
        .await
        .expect("publish Agent Store listing");
    assert_eq!(listing.creator_name, "Ada Labs");
    assert_eq!(
        listing.creator_website.as_deref(),
        Some("https://docs.example.com/assistant")
    );
    assert_eq!(listing.creator_domain.as_deref(), Some("docs.example.com"));
    assert!(listing.creator_domain_verified);
    assert!(
        agent_store::set_favorite(&mut tx, owner.id, listing.id, true)
            .await
            .expect("favorite listing")
    );
    assert!(
        agent_store::list_favorite_ids(&mut tx, owner.id)
            .await
            .expect("list tenant a favorites")
            .contains(&listing.id)
    );
    tx.commit().await.expect("commit tenant a");

    let discovered = db
        .store
        .list_agent_listings(agent_store::AgentListingFilter {
            query: "catalog",
            category: Some("research"),
            sort: agent_store::AgentListingSort::Popular,
            limit: 20,
            offset: 0,
            favorite_ids: None,
        })
        .await
        .expect("discover catalog globally");
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].id, listing.id);
    assert_eq!(discovered[0].name, "catalog-agent");
    assert_eq!(discovered[0].creator_name, "Ada Labs");
    assert!(discovered[0].creator_domain_verified);
    assert_eq!(
        db.store
            .get_published_agent_listing(listing.id)
            .await
            .expect("load published listing")
            .expect("published listing")
            .id,
        listing.id
    );

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert!(
        agents::get(&mut tx, agent.id).await.is_err(),
        "catalog discovery must not expose source tenant Agent rows"
    );
    assert!(
        agent_store::installed_listing_ids(&mut tx, b.space)
            .await
            .expect("load tenant b installations")
            .is_empty()
    );
    assert!(
        agent_store::list_favorite_ids(&mut tx, owner.id)
            .await
            .expect("list tenant b favorites")
            .is_empty()
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn personal_file_library_is_private_per_user_and_tenant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let b = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let alice = users::upsert_by_email(
        &mut tx,
        &format!("files-alice-{suffix}@example.invalid"),
        "Alice",
    )
    .await
    .expect("create Alice");
    let bob = users::upsert_by_email(
        &mut tx,
        &format!("files-bob-{suffix}@example.invalid"),
        "Bob",
    )
    .await
    .expect("create Bob");
    let alice_key = format!("{}/library/alice", Uuid::new_v4());
    let bob_key = format!("{}/library/bob", Uuid::new_v4());
    let alice_file = user_files::create(
        &mut tx,
        user_files::NewUserFile {
            space_id: a.space,
            user_id: alice.id,
            name: "alice.txt",
            mime: "text/plain",
            kind: "text",
            byte_size: 5,
            object_key: &alice_key,
        },
    )
    .await
    .expect("create Alice file");
    let bob_file = user_files::create(
        &mut tx,
        user_files::NewUserFile {
            space_id: a.space,
            user_id: bob.id,
            name: "bob.txt",
            mime: "text/plain",
            kind: "text",
            byte_size: 3,
            object_key: &bob_key,
        },
    )
    .await
    .expect("create Bob file");
    assert_eq!(
        user_files::list(&mut tx, a.space, alice.id, None, 50, 0)
            .await
            .expect("list Alice files")
            .iter()
            .map(|file| file.id)
            .collect::<Vec<_>>(),
        vec![alice_file.id]
    );
    let video_key = format!("{}/library/alice-video", Uuid::new_v4());
    let video_file = user_files::create(
        &mut tx,
        user_files::NewUserFile {
            space_id: a.space,
            user_id: alice.id,
            name: "alice.mp4",
            mime: "video/mp4",
            kind: "video",
            byte_size: 4,
            object_key: &video_key,
        },
    )
    .await
    .expect("create Alice video file");
    assert_eq!(
        user_files::list(&mut tx, a.space, alice.id, Some("video"), 50, 0)
            .await
            .expect("list Alice video files")
            .iter()
            .map(|file| file.id)
            .collect::<Vec<_>>(),
        vec![video_file.id]
    );
    assert!(
        user_files::get(&mut tx, a.space, alice.id, bob_file.id)
            .await
            .expect_err("Alice cannot read Bob's file")
            .is_not_found()
    );
    assert_eq!(
        user_files::delete(&mut tx, a.space, alice.id, alice_file.id)
            .await
            .expect("delete Alice file")
            .id,
        alice_file.id
    );
    assert_eq!(
        user_files::get(&mut tx, a.space, bob.id, bob_file.id)
            .await
            .expect("reload Bob file")
            .id,
        bob_file.id
    );
    tx.commit().await.expect("commit tenant a");

    let mut tx = db
        .store
        .begin_tenant(b.tenant)
        .await
        .expect("begin tenant b");
    assert!(
        user_files::get(&mut tx, a.space, bob.id, bob_file.id)
            .await
            .expect_err("foreign tenant cannot read file")
            .is_not_found()
    );
    tx.commit().await.expect("commit tenant b");
}

#[tokio::test]
async fn user_scoped_memories_are_private_to_their_owner() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let a = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(a.tenant)
        .await
        .expect("begin tenant a");
    let suffix = Uuid::new_v4();
    let alice =
        users::upsert_by_email(&mut tx, &format!("alice-{suffix}@example.invalid"), "Alice")
            .await
            .expect("create Alice");
    let bob = users::upsert_by_email(&mut tx, &format!("bob-{suffix}@example.invalid"), "Bob")
        .await
        .expect("create Bob");
    let alice_memory = memories::create(
        &mut tx,
        memories::NewMemory {
            space_id: a.space,
            project_id: None,
            user_id: Some(alice.id),
            scope: lanting_store::MemoryScope::User,
            content: "Alice prefers concise answers".to_owned(),
            pinned: false,
            source_session_id: None,
            source_message_id: None,
        },
    )
    .await
    .expect("create Alice memory");
    let bob_memory = memories::create(
        &mut tx,
        memories::NewMemory {
            space_id: a.space,
            project_id: None,
            user_id: Some(bob.id),
            scope: lanting_store::MemoryScope::User,
            content: "Bob prefers detailed answers".to_owned(),
            pinned: false,
            source_session_id: None,
            source_message_id: None,
        },
    )
    .await
    .expect("create Bob memory");
    memories::create(
        &mut tx,
        memories::NewMemory {
            space_id: a.space,
            project_id: None,
            user_id: None,
            scope: lanting_store::MemoryScope::Space,
            content: "Shared workspace preference".to_owned(),
            pinned: false,
            source_session_id: None,
            source_message_id: None,
        },
    )
    .await
    .expect("create shared memory");

    let alice_visible = memories::list_for_user(&mut tx, a.space, alice.id)
        .await
        .expect("list Alice memories");
    assert_eq!(alice_visible.len(), 2);
    assert!(
        alice_visible
            .iter()
            .any(|memory| memory.id == alice_memory.id)
    );
    assert!(
        !alice_visible
            .iter()
            .any(|memory| memory.id == bob_memory.id)
    );
    let alice_recalled = memories::recall(&mut tx, a.space, Some(alice.id), 10)
        .await
        .expect("recall Alice memories");
    assert!(alice_recalled.contains(&"Alice prefers concise answers".to_owned()));
    assert!(!alice_recalled.contains(&"Bob prefers detailed answers".to_owned()));
    let shared_only = memories::recall(&mut tx, a.space, None, 10)
        .await
        .expect("recall service memories");
    assert_eq!(shared_only, vec!["Shared workspace preference".to_owned()]);
    let extracted = memories::create_extracted(
        &mut tx,
        a.space,
        Some(alice.id),
        None,
        None,
        "Alice works in Rust",
        None,
    )
    .await
    .expect("save automatic memory")
    .expect("automatic memory is new");
    assert_eq!(extracted.scope, lanting_store::MemoryScope::User);
    assert_eq!(extracted.user_id, Some(alice.id));
    assert_eq!(
        memories::create_extracted(
            &mut tx,
            a.space,
            Some(alice.id),
            None,
            None,
            "Alice works in Rust",
            None,
        )
        .await
        .expect("deduplicate automatic memory"),
        None
    );

    assert!(
        memories::update(
            &mut tx,
            a.space,
            alice.id,
            bob_memory.id,
            Some("tampered"),
            None
        )
        .await
        .expect_err("Alice must not update Bob's memory")
        .is_not_found()
    );
    assert!(
        memories::delete(&mut tx, a.space, alice.id, bob_memory.id)
            .await
            .expect_err("Alice must not delete Bob's memory")
            .is_not_found()
    );
    assert_eq!(
        memories::update(
            &mut tx,
            a.space,
            bob.id,
            bob_memory.id,
            Some("Bob prefers examples"),
            None
        )
        .await
        .expect("Bob updates own memory")
        .content,
        "Bob prefers examples"
    );
    tx.commit().await.expect("commit tenant a");
}

#[tokio::test]
async fn session_drafts_are_private_to_the_authoring_user() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let suffix = Uuid::new_v4();
    let alice =
        users::upsert_by_email(&mut tx, &format!("alice-{suffix}@example.invalid"), "Alice")
            .await
            .expect("create Alice");
    let bob = users::upsert_by_email(&mut tx, &format!("bob-{suffix}@example.invalid"), "Bob")
        .await
        .expect("create Bob");
    tx.commit().await.expect("commit users");

    let mut tx = db
        .store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice");
    let saved = session_drafts::save(
        &mut tx,
        seeded.space,
        seeded.session,
        alice.id,
        "Alice's unfinished message",
    )
    .await
    .expect("save Alice draft")
    .expect("non-empty draft");
    assert_eq!(saved.text, "Alice's unfinished message");
    tx.commit().await.expect("commit Alice draft");

    let mut tx = db
        .store
        .begin_user(seeded.tenant, bob.id, AuthzRole::Member)
        .await
        .expect("begin Bob");
    assert!(
        session_drafts::get(&mut tx, seeded.space, seeded.session, bob.id)
            .await
            .expect("read Bob draft")
            .is_none(),
        "Bob must not see Alice's private draft"
    );
    session_drafts::save(
        &mut tx,
        seeded.space,
        seeded.session,
        bob.id,
        "Bob's unfinished message",
    )
    .await
    .expect("save Bob draft");
    tx.commit().await.expect("commit Bob draft");

    let mut tx = db
        .store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice again");
    let alice_drafts = session_drafts::list_for_space_user(&mut tx, seeded.space, alice.id)
        .await
        .expect("list Alice drafts");
    assert_eq!(alice_drafts.len(), 1);
    assert_eq!(alice_drafts[0].text, "Alice's unfinished message");
    assert!(
        session_drafts::save(&mut tx, seeded.space, seeded.session, alice.id, "")
            .await
            .expect("clear Alice draft")
            .is_none()
    );
    tx.commit().await.expect("commit clear");
}

#[tokio::test]
async fn session_draft_rls_hides_other_users_drafts() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let suffix = Uuid::new_v4();
    let alice =
        users::upsert_by_email(&mut tx, &format!("alice-{suffix}@example.invalid"), "Alice")
            .await
            .expect("create Alice");
    let bob = users::upsert_by_email(&mut tx, &format!("bob-{suffix}@example.invalid"), "Bob")
        .await
        .expect("create Bob");
    memberships::upsert(&mut tx, seeded.space, alice.id, AuthzRole::Member)
        .await
        .expect("add Alice");
    memberships::upsert(&mut tx, seeded.space, bob.id, AuthzRole::Member)
        .await
        .expect("add Bob");
    tx.commit().await.expect("commit users");

    let pool = db.probe_pool();
    if !rls_enforced(pool).await {
        println!("skipping: the probe role can bypass row level security");
        return;
    }

    let mut tx = raw_tx_with_user(pool, seeded.tenant, alice.id).await;
    sqlx::query(
        "INSERT INTO session_drafts
             (tenant_id, space_id, session_id, user_id, text)
         VALUES ($1, $2, $3, $4, 'Alice private draft')",
    )
    .bind(seeded.tenant.into_inner())
    .bind(seeded.space.into_inner())
    .bind(seeded.session.into_inner())
    .bind(alice.id.into_inner())
    .execute(&mut *tx)
    .await
    .expect("Alice inserts her own draft");
    tx.commit().await.expect("commit Alice draft");

    let mut tx = raw_tx_with_user(pool, seeded.tenant, bob.id).await;
    let visible =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM session_drafts WHERE session_id = $1")
            .bind(seeded.session.into_inner())
            .fetch_one(&mut *tx)
            .await
            .expect("count drafts visible to Bob");
    assert_eq!(visible, 0, "RLS must hide Alice's private draft from Bob");
    tx.commit().await.expect("commit Bob read");

    let mut tx = raw_tx_with_user(pool, seeded.tenant, alice.id).await;
    let text = sqlx::query_scalar::<_, String>(
        "SELECT text FROM session_drafts WHERE session_id = $1 AND user_id = $2",
    )
    .bind(seeded.session.into_inner())
    .bind(alice.id.into_inner())
    .fetch_one(&mut *tx)
    .await
    .expect("Alice reads her own draft");
    assert_eq!(text, "Alice private draft");
    tx.commit().await.expect("commit Alice read");
}

#[tokio::test]
async fn artifact_export_tickets_resolve_before_expiry_and_are_purged_after() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let suffix = Uuid::new_v4();
    let alice = users::upsert_by_email(
        &mut tx,
        &format!("export-{suffix}@example.invalid"),
        "Alice",
    )
    .await
    .expect("create Alice");
    memberships::upsert(&mut tx, seeded.space, alice.id, AuthzRole::Member)
        .await
        .expect("add Alice");
    let artifact = artifacts::create(
        &mut tx,
        artifacts::NewArtifact {
            space_id: seeded.space,
            session_id: seeded.session,
            run_id: None,
            message_id: None,
            user_id: Some(alice.id),
            title: "Export test",
            kind: "code",
            language: "rust",
            content: "fn main() {}",
        },
    )
    .await
    .expect("create artifact");
    tx.commit().await.expect("commit seed");

    let active_hash = "a".repeat(64);
    let mut tx = db
        .store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice");
    artifact_exports::create(
        &mut tx,
        artifact_exports::NewArtifactExport {
            space_id: seeded.space,
            artifact_id: artifact.id,
            created_by_user_id: Some(alice.id),
            token_hash: &active_hash,
            format: "original",
            expires_at: Utc::now() + Duration::minutes(5),
        },
    )
    .await
    .expect("mint active ticket");
    tx.commit().await.expect("commit active ticket");

    let resolved = db
        .store
        .lookup_artifact_export(&active_hash)
        .await
        .expect("lookup ticket")
        .expect("active ticket resolves");
    assert_eq!(resolved.artifact_id, artifact.id);
    assert_eq!(resolved.format, "original");

    let expired_hash = "b".repeat(64);
    let mut tx = db
        .store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice again");
    artifact_exports::create(
        &mut tx,
        artifact_exports::NewArtifactExport {
            space_id: seeded.space,
            artifact_id: artifact.id,
            created_by_user_id: Some(alice.id),
            token_hash: &expired_hash,
            format: "json",
            expires_at: Utc::now() - Duration::minutes(1),
        },
    )
    .await
    .expect("mint expired ticket");
    tx.commit().await.expect("commit expired ticket");

    assert!(
        db.store
            .lookup_artifact_export(&expired_hash)
            .await
            .expect("lookup expired ticket")
            .is_none(),
        "expired download tickets must not resolve"
    );
    assert!(
        db.store
            .purge_expired_artifact_exports()
            .await
            .expect("purge expired tickets")
            >= 1
    );
}

#[tokio::test]
async fn generated_session_titles_never_overwrite_existing_titles() {
    let Some(db) = TestDb::connect().await else {
        return;
    };

    let seeded = seed_tenant(&db).await;
    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: seeded.space,
            project_id: None,
            title: "   ",
            temporary: false,
            group_chat: false,
            created_by_user_id: None,
        },
    )
    .await
    .expect("create untitled session");
    let updated = sessions::set_title_if_empty(&mut tx, session.id, "Rust async runtime")
        .await
        .expect("generate title")
        .expect("empty title was updated");
    assert_eq!(updated.title, "Rust async runtime");
    assert_eq!(
        sessions::set_title_if_empty(&mut tx, session.id, "Replacement")
            .await
            .expect("second title update"),
        None
    );
    assert_eq!(
        sessions::get(&mut tx, session.id)
            .await
            .expect("reload session")
            .title,
        "Rust async runtime"
    );
    tx.commit().await.expect("commit tenant");
}

#[tokio::test]
async fn locked_sessions_are_hidden_from_users_without_an_unlock_grant() {
    let Some(db) = TestDb::connect().await else {
        return;
    };
    if !rls_enforced(db.probe_pool()).await {
        println!("skipping: locked-session assertions require a role subject to RLS");
        return;
    }
    let rls_store = db.app_store.as_ref().unwrap_or(&db.store);
    let seeded = seed_tenant(&db).await;
    let suffix = Uuid::new_v4();

    let mut tx = db
        .store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin tenant");
    let alice = users::upsert_by_email(&mut tx, &format!("locked-{suffix}"), "Alice")
        .await
        .expect("create Alice");
    memberships::upsert(&mut tx, seeded.space, alice.id, AuthzRole::Member)
        .await
        .expect("add Alice");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: seeded.space,
            project_id: None,
            title: "Private plan",
            temporary: false,
            group_chat: false,
            created_by_user_id: Some(alice.id),
        },
    )
    .await
    .expect("create locked session");
    messages::insert(
        &mut tx,
        messages::NewMessage {
            session_id: session.id,
            role: Role::User,
            parts: &[Part::Text {
                text: "private note".to_owned(),
            }],
            run_id: None,
        },
    )
    .await
    .expect("insert locked message");
    let artifact = artifacts::create(
        &mut tx,
        artifacts::NewArtifact {
            space_id: seeded.space,
            session_id: session.id,
            run_id: None,
            message_id: None,
            user_id: Some(alice.id),
            title: "Secret canvas",
            kind: "document",
            language: "markdown",
            content: "hidden",
        },
    )
    .await
    .expect("create locked artifact");
    session_drafts::save(&mut tx, seeded.space, session.id, alice.id, "hidden draft")
        .await
        .expect("save locked draft");
    let pin_hash = locked_chat::hash_pin("1234").expect("hash pin");
    locked_chat::set_pin(&mut tx, alice.id, &pin_hash)
        .await
        .expect("set pin");
    tx.commit().await.expect("commit seed");

    let mut tx = rls_store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice");
    let locked = sessions::set_family_locked(&mut tx, seeded.space, alice.id, session.id, true)
        .await
        .expect("lock session");
    assert!(locked.locked);
    tx.commit().await.expect("commit lock");

    let unlock_hash = "c".repeat(64);
    let mut tx = rls_store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice unlock setup");
    locked_chat::create_unlock(
        &mut tx,
        seeded.tenant,
        alice.id,
        &unlock_hash,
        Utc::now() + Duration::minutes(15),
    )
    .await
    .expect("create unlock");
    tx.commit().await.expect("commit unlock");

    let mut tx = rls_store
        .begin_user(seeded.tenant, alice.id, AuthzRole::Member)
        .await
        .expect("begin Alice without unlock");
    assert!(sessions::get(&mut tx, session.id).await.is_err());
    assert!(
        messages::list_recent_by_session(&mut tx, session.id, 50)
            .await
            .expect("list hidden messages")
            .is_empty()
    );
    assert!(artifacts::get(&mut tx, artifact.id).await.is_err());
    assert!(
        session_drafts::get(&mut tx, seeded.space, session.id, alice.id)
            .await
            .is_err()
    );
    tx.commit().await.expect("commit hidden read");

    let mut tx = rls_store
        .begin_user_with_unlock(
            seeded.tenant,
            alice.id,
            AuthzRole::Member,
            Some(&unlock_hash),
        )
        .await
        .expect("begin Alice with unlock");
    assert_eq!(
        sessions::get(&mut tx, session.id)
            .await
            .expect("read unlocked session")
            .title,
        "Private plan"
    );
    assert_eq!(
        messages::list_recent_by_session(&mut tx, session.id, 50)
            .await
            .expect("read unlocked messages")
            .len(),
        1
    );
    assert_eq!(
        artifacts::get(&mut tx, artifact.id)
            .await
            .expect("read unlocked artifact")
            .content,
        "hidden"
    );
    assert_eq!(
        session_drafts::get(&mut tx, seeded.space, session.id, alice.id)
            .await
            .expect("read unlocked draft")
            .expect("draft")
            .text,
        "hidden draft"
    );
    tx.commit().await.expect("commit unlocked read");

    let mut tx = rls_store
        .begin_tenant(seeded.tenant)
        .await
        .expect("begin worker");
    assert_eq!(
        sessions::get(&mut tx, session.id)
            .await
            .expect("worker reads locked session")
            .title,
        "Private plan"
    );
    locked_chat::revoke_all_unlocks(&mut tx, alice.id)
        .await
        .expect("revoke unlock");
    tx.commit().await.expect("commit worker read");

    let mut tx = rls_store
        .begin_user_with_unlock(
            seeded.tenant,
            alice.id,
            AuthzRole::Member,
            Some(&unlock_hash),
        )
        .await
        .expect("begin revoked unlock");
    assert!(sessions::get(&mut tx, session.id).await.is_err());
    tx.commit().await.expect("commit revoked read");
}
