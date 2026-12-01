//! Boot-time `members` group: grants `FilesRead` and backfills existing users.
//!
//! Meson's My Files fails closed without `FilesRead`, and the manifest carries
//! no default grant. Boot ensures the well-known `members` group, grants it
//! `FilesRead`, and adds every Lepton user already in the database. Idempotent;
//! runs only in the boot job (System actor), never in a request handler. Users
//! who sign up later join on the next pass of the `members-group-reconcile`
//! Chronon job.

use chrono::Utc;
use gauge::generated::{
    Permission, PermissionGroup, PermissionGroupPrincipal, PermissionUserPrincipal,
};
use lepton_host_adapter::generated::User;
use std::collections::HashSet;

use valence::{Model, RecordId, StringPredicate, Valence};

/// Well-known id of the host `members` group.
pub const MEMBERS_GROUP_ID: &str = "members";
const MEMBERS_GROUP_NAME: &str = "Members";
const FILES_READ_PERMISSION: &str = "FilesRead";

/// Counts from a members boot pass (logged by the host; never user ids).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MembersBootStats {
    /// Lepton users found.
    pub users_seen: usize,
    /// Users newly added to the group.
    pub added: usize,
    /// Users that failed to resolve or relate.
    pub failed: usize,
    /// `true` when the `FilesRead` permission row was missing so no grant was written.
    pub grant_skipped: bool,
}

async fn ensure_group(system: &Valence) -> anyhow::Result<PermissionGroup> {
    if let Some(group) = PermissionGroup::get(
        MEMBERS_GROUP_ID,
        system,
        valence::use_!("In **host boot and the members reconcile job**, we **load Permission Group** so the `members` group is only created when it is missing. The result is used by that logic, not displayed on a page."),
    )
    .await?
    {
        return Ok(group);
    }
    let now = Utc::now();
    let group = PermissionGroup::new(
        MEMBERS_GROUP_NAME.to_string(),
        Some("Every signed-up user; holds the default product grants".to_string()),
        now,
        now,
    )?;
    Ok(PermissionGroup::upsert(
        MEMBERS_GROUP_ID,
        group,
        system,
        valence::use_!("When **host boot and the members reconcile job** seeds the `members` group, we **save Permission Group** so Gauge can resolve default grants such as My Files on later requests. Gauge and permission services use this data for that workflow, not as a general export of personal fields."),
    )
    .await?)
}

async fn ensure_group_principal(
    system: &Valence,
    group: &PermissionGroup,
) -> anyhow::Result<PermissionGroupPrincipal> {
    let principal_id = format!("permission_group:{MEMBERS_GROUP_ID}");
    if let Some(existing) = PermissionGroupPrincipal::get(
        &principal_id,
        system,
        valence::use_!("In **host boot and the members reconcile job**, we **load Permission Group Principal** so the `members` grant reuses the existing principal. The result is used by that logic, not displayed on a page."),
    )
    .await?
    {
        return Ok(existing);
    }
    let group_ref = group
        .id()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("members group id missing after persist"))?;
    let principal = PermissionGroupPrincipal::new(group_ref, MEMBERS_GROUP_ID.to_string())?;
    Ok(PermissionGroupPrincipal::upsert(
        &principal_id,
        principal,
        system,
        valence::use_!("When **host boot and the members reconcile job** grants a permission to the `members` group, we **save Permission Group Principal** so Gauge can match group members against the grant. Gauge uses this data for that workflow, not as a general export of personal fields."),
    )
    .await?)
}

/// Relate `FilesRead` to the group principal. Returns `false` when the
/// permission row does not exist yet.
async fn grant_files_read(
    system: &Valence,
    principal: &PermissionGroupPrincipal,
) -> anyhow::Result<bool> {
    let Some(permission) = Permission::query(
        system,
        valence::use_!("In **host boot and the members reconcile job**, we **list Permission** to find `FilesRead` before granting it to the `members` group. The result is used by that logic, not displayed on a page."),
    )
    .where_name(StringPredicate::Equals(FILES_READ_PERMISSION.to_string()))
    .limit(1)
    .first()
    .await?
    else {
        return Ok(false);
    };
    let principal_ref = principal
        .id()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("members principal id missing after persist"))?;
    let allowed = permission
        .get_allowed_principals_record_ids(
            system,
            valence::use_!("In **host boot and the members reconcile job**, we **follow the allowed-principal edges** of `FilesRead` so the `members` grant is written once. The result is used by that logic, not displayed on a page."),
        )
        .await?;
    if allowed.contains(&principal_ref) {
        return Ok(true);
    }
    permission
        .relate_to_allowed_principal_record(
            &principal_ref,
            system,
            valence::use_!("When **host boot and the members reconcile job** grants `FilesRead` to the `members` group, we **write the allowed-principal edge** so group members may use My Files. Operators see the grant on the permission detail."),
        )
        .await?;
    Ok(true)
}

async fn ensure_user_principal(
    system: &Valence,
    user: &User,
) -> anyhow::Result<PermissionUserPrincipal> {
    let user_ref = user
        .id()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("user id missing"))?;
    let user_id = valence::extract_id_from_record(&user_ref)?;
    let principal_id = format!("user:{user_id}");
    if let Some(existing) = PermissionUserPrincipal::get(
        &principal_id,
        system,
        valence::use_!("In **host boot and the members reconcile job**, we **load Permission User Principal** so each user is added to the `members` group through one principal. The result is used by that logic, not displayed on a page."),
    )
    .await?
    {
        return Ok(existing);
    }
    let principal = PermissionUserPrincipal::new(user_ref, user_id)?;
    Ok(PermissionUserPrincipal::upsert(
        &principal_id,
        principal,
        system,
        valence::use_!("When **host boot and the members reconcile job** adds a user to the `members` group, we **save Permission User Principal** so Gauge can match the user against group grants. Gauge uses this data for that workflow, not as a general export of personal fields."),
    )
    .await?)
}

async fn add_user(
    system: &Valence,
    group: &PermissionGroup,
    members: &mut HashSet<RecordId>,
    user: &User,
) -> anyhow::Result<bool> {
    let principal = ensure_user_principal(system, user).await?;
    let principal_ref = principal
        .id()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("user principal id missing after persist"))?;
    if members.contains(&principal_ref) {
        return Ok(false);
    }
    group
        .relate_to_member_record(
            &principal_ref,
            system,
            valence::use_!("When **host boot and the members reconcile job** backfills the `members` group, we **write the member edge** so the user inherits the group's grants. Operators see the member on the group detail."),
        )
        .await?;
    members.insert(principal_ref);
    Ok(true)
}

/// Ensure the `members` group, grant it `FilesRead`, and add every existing user.
///
/// `system` must be the boot Valence handle (System actor), after the
/// permission manifest sync so the `FilesRead` row exists. A missing row is
/// reported in [`MembersBootStats::grant_skipped`], not an error. Per-user
/// failures are counted and do not stop the pass.
///
/// # Errors
///
/// Returns when the group, its principal, the grant, the user listing, or the member
/// listing fails.
pub async fn ensure_members_group_and_grant(system: &Valence) -> anyhow::Result<MembersBootStats> {
    let group = ensure_group(system).await?;
    let principal = ensure_group_principal(system, &group).await?;
    let mut stats = MembersBootStats {
        grant_skipped: !grant_files_read(system, &principal).await?,
        ..MembersBootStats::default()
    };
    if stats.grant_skipped {
        log::warn!("[server] members_group_boot: FilesRead permission not found; grant skipped");
    }
    let users = User::query(
        system,
        valence::use_!("In **host boot and the members reconcile job**, we **list User** to add every existing user to the `members` group. Only the record ids are used, by that logic; nothing is displayed."),
    )
    .await?;
    stats.users_seen = users.len();
    // Load the member ids once; `add_user` keeps the set current as it adds.
    let mut members: HashSet<RecordId> = group
        .get_members_record_ids(
            system,
            valence::use_!("In **host boot and the members reconcile job**, we **follow the member edges** of the `members` group so existing users are not added twice. The result is used by that logic, not displayed on a page."),
        )
        .await?
        .into_iter()
        .collect();
    for user in &users {
        match add_user(system, &group, &mut members, user).await {
            Ok(true) => stats.added += 1,
            Ok(false) => {}
            Err(e) => {
                stats.failed += 1;
                // The error text comes from this module and Valence; neither puts the user id in it.
                log::warn!("[server] members_group_boot: add member failed: {e}");
            }
        }
    }
    log::info!(
        "[server] members_group_boot: users_seen={} added={} failed={} grant_skipped={}",
        stats.users_seen,
        stats.added,
        stats.failed,
        stats.grant_skipped
    );
    Ok(stats)
}

#[cfg(all(test, feature = "server-embedded"))]
mod tests {
    use std::sync::Arc;

    use super::*;
    use lepton_host_adapter::generated::{UserStatus, UserUserType};
    use valence::{
        register_backend_logical_names_slices, router_key, Actor, DatabaseBackend, DatabaseRouter,
        RegisterBackendLogicalNamesOptions, SqliteBackend, SQLITE_ENGINE_ID,
    };

    async fn boot_valence() -> Valence {
        // Same default as `main`: the SQLite backend lacks the unified ownership fetch.
        // SAFETY: read once before the first ownership get; every test sets the same value.
        unsafe { std::env::set_var("VALENCE_OWNERSHIP_UNIFIED_FETCH", "0") };
        let backend: Arc<dyn DatabaseBackend> =
            Arc::new(SqliteBackend::connect(":memory:").await.expect("sqlite"));
        let mut router = DatabaseRouter::new();
        register_backend_logical_names_slices(
            &mut router,
            Arc::clone(&backend),
            crate::valence_bootstrap::router_groups(),
            RegisterBackendLogicalNamesOptions::default(),
        );
        gauge::embedded_surreal::register_storage(&mut router, backend);
        let valence = Valence::builder()
            .database_router(Arc::new(router))
            .default_backend_key(router_key("default", SQLITE_ENGINE_ID))
            .with_actor(Actor::initialize_system_context())
            .build()
            .expect("valence");
        valence
            .sync_typed_tables_from_registry()
            .await
            .expect("sync");
        valence
    }

    async fn seed_user(v: &Valence) -> String {
        let now = Utc::now();
        let user = User::new(
            Some(UserUserType::Person),
            None,
            Some(UserStatus::Active),
            None,
            None,
            None,
            None,
            None,
            now,
            now,
        )
        .expect("user");
        let created = User::create(user, v, valence::use_!("**Test:** Fixture **User** save for `members_group_boot` tests. CI and developers running the suite only."))
            .await
            .expect("create user");
        valence::extract_id_from_record(created.id().expect("id")).expect("id")
    }

    #[tokio::test]
    async fn boot_grants_files_read_and_adds_users_idempotently_happy() {
        let v = boot_valence().await;
        crate::permission_manifest_sync::sync_permission_manifests_for_valence(&v)
            .await
            .expect("manifest sync");
        let user_id = seed_user(&v).await;

        let first = ensure_members_group_and_grant(&v).await.expect("first");
        assert_eq!((first.users_seen, first.added, first.failed), (1, 1, 0));
        assert!(!first.grant_skipped);

        let second = ensure_members_group_and_grant(&v).await.expect("second");
        assert_eq!((second.users_seen, second.added, second.failed), (1, 0, 0));

        let as_user = v.with_actor(Actor::User { user_id });
        assert!(gauge::service::actor_can(&as_user, "FilesRead")
            .await
            .expect("actor_can"));
    }

    #[tokio::test]
    async fn user_outside_members_is_denied_sad() {
        let v = boot_valence().await;
        crate::permission_manifest_sync::sync_permission_manifests_for_valence(&v)
            .await
            .expect("manifest sync");
        ensure_members_group_and_grant(&v).await.expect("boot");
        let late_user = seed_user(&v).await;
        let as_user = v.with_actor(Actor::User { user_id: late_user });
        assert!(!gauge::service::actor_can(&as_user, "FilesRead")
            .await
            .expect("actor_can"));
    }

    #[tokio::test]
    async fn late_user_joins_on_next_reconcile_pass_happy() {
        let v = boot_valence().await;
        crate::permission_manifest_sync::sync_permission_manifests_for_valence(&v)
            .await
            .expect("manifest sync");
        ensure_members_group_and_grant(&v).await.expect("boot");
        let late_user = seed_user(&v).await;
        let as_user = v.with_actor(Actor::User { user_id: late_user });
        assert!(!gauge::service::actor_can(&as_user, "FilesRead")
            .await
            .expect("actor_can"));

        let pass = ensure_members_group_and_grant(&v).await.expect("reconcile");
        assert_eq!((pass.users_seen, pass.added, pass.failed), (1, 1, 0));

        assert!(gauge::service::actor_can(&as_user, "FilesRead")
            .await
            .expect("actor_can"));
    }

    #[tokio::test]
    async fn missing_permission_row_skips_grant_sad() {
        let v = boot_valence().await;
        let stats = ensure_members_group_and_grant(&v).await.expect("boot");
        assert!(stats.grant_skipped);
    }
}
