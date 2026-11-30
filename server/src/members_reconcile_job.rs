//! Chronon job that adds users who signed up after boot to the `members` group.
//!
//! Lepton has no post-signup hook, so the host re-runs the idempotent
//! [`crate::members_group_boot::ensure_members_group_and_grant`] pass every
//! minute. The job is a Chronon default job, so it starts as System from the
//! host Valence factory and never elevates inside a request. A new user gets
//! `FilesRead` within one interval of signing up, with no restart.

use crate::members_group_boot::ensure_members_group_and_grant;

#[chronon_coordinator_macros::script(
    name = "members_group_reconcile",
    default_job(job = "members-group-reconcile", cron = "0 * * * * *")
)]
/// Chronon script entry: one members backfill pass.
pub async fn members_group_reconcile_chronon(
    ctx: Box<dyn chronon_core::ScriptContext>,
) -> anyhow::Result<()> {
    let valence = chronon_valence_identity::valence_from_context(&*ctx)?;
    let stats = ensure_members_group_and_grant(&valence).await?;
    if stats.added > 0 || stats.failed > 0 {
        log::info!(
            target: "members_reconcile",
            "members reconcile: {} added, {} failed of {} user(s)",
            stats.added,
            stats.failed,
            stats.users_seen
        );
    }
    Ok(())
}
