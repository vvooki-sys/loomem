//! Cooperative revocation boundary for Hosted durable writes.
//!
//! Public Loomem never installs this task-local phase. Hosted aborts work only
//! before persistence begins; an accepted durable section finishes its version
//! links before revocation is acknowledged. Multi-step background writes
//! (dream consolidation) open one short apply section per subject through
//! `loomem_core::apply_guard`; revocation waits for a section in progress and
//! stops the job at its next checkpoint.
// The public binary compiles this module with the feature enabled, but only
// the Hosted library target (and its tests in the binary) drive the phases.
#![allow(dead_code)]
use anyhow::{bail, Result};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Pending,
    Applying,
    Durable,
    Revoked,
}

struct State {
    phase: Phase,
    revoke_requested: bool,
}

impl State {
    fn revoked(&self) -> bool {
        self.phase == Phase::Revoked || self.revoke_requested
    }
}

type ApplyHold = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// Logged when revocation finds an apply section or a durable write open
/// (one line per job it must wait for); tests sequence on it.
pub(crate) const REVOKE_DEFERRED_MARKER: &str = "LOOMEM_HOSTED_REVOKE_DEFERRED";

pub(crate) struct WritePhase {
    state: Mutex<State>,
    /// Evaluation-only: awaited once inside the first apply section so a test
    /// can revoke while the section is open.
    apply_hold: tokio::sync::Mutex<Option<ApplyHold>>,
    /// Evaluation-only: awaited once right after entering the durable phase
    /// so a test can revoke while a durable write is in progress.
    durable_hold: tokio::sync::Mutex<Option<ApplyHold>>,
}

impl WritePhase {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                phase: Phase::Pending,
                revoke_requested: false,
            }),
            apply_hold: tokio::sync::Mutex::new(None),
            durable_hold: tokio::sync::Mutex::new(None),
        }
    }

    /// A job that is durable from its first instruction: revocation never
    /// aborts it and waits for it to finish. For blocking maintenance work
    /// (encryption backfill, index rekey) that has no cooperative checkpoint.
    pub(crate) fn durable() -> Self {
        let phase = Self::new();
        if let Ok(mut state) = phase.state.lock() {
            state.phase = Phase::Durable;
        }
        phase
    }

    pub(crate) fn with_durable_hold(self, hold: ApplyHold) -> Self {
        Self {
            durable_hold: tokio::sync::Mutex::new(Some(hold)),
            ..self
        }
    }

    pub(crate) fn with_apply_hold(self, hold: ApplyHold) -> Self {
        Self {
            apply_hold: tokio::sync::Mutex::new(Some(hold)),
            ..self
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| anyhow::anyhow!("Hosted write phase lock poisoned"))
    }

    fn enter_durable(&self) -> Result<()> {
        let mut state = self.lock()?;
        if state.revoked() {
            bail!("scope revoked before durable write")
        }
        state.phase = Phase::Durable;
        Ok(())
    }

    /// Returns true when the task is still safe to abort. An open apply
    /// section or a durable write must finish first; the task then stops at
    /// its next checkpoint. Poison conservatively drains the task rather than
    /// risking a partial durable write.
    pub(crate) fn revoke(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        match state.phase {
            Phase::Durable => {
                tracing::info!(
                    "revocation deferred until the durable write finishes ({REVOKE_DEFERRED_MARKER})"
                );
                false
            }
            Phase::Applying => {
                state.revoke_requested = true;
                tracing::info!(
                    "revocation deferred until the open apply section finishes ({REVOKE_DEFERRED_MARKER})"
                );
                false
            }
            Phase::Pending | Phase::Revoked => {
                state.phase = Phase::Revoked;
                true
            }
        }
    }

    fn begin_apply(&self) -> Result<()> {
        let mut state = self.lock()?;
        if state.revoked() {
            bail!("scope revoked before apply section")
        }
        if state.phase == Phase::Pending {
            state.phase = Phase::Applying;
        }
        Ok(())
    }

    fn end_apply(&self) {
        if let Ok(mut state) = self.state.lock() {
            if state.phase == Phase::Applying {
                state.phase = if state.revoke_requested {
                    Phase::Revoked
                } else {
                    Phase::Pending
                };
            }
        }
    }

    fn checkpoint(&self) -> Result<()> {
        if self.lock()?.revoked() {
            bail!("scope revoked; stopping before the next apply section")
        }
        Ok(())
    }
}

impl loomem_core::apply_guard::ApplyGuard for WritePhase {
    fn begin(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.begin_apply()?;
            let hold = self.apply_hold.lock().await.take();
            if let Some(hold) = hold {
                hold.await?;
            }
            Ok(())
        })
    }

    fn end(&self) {
        self.end_apply();
    }

    fn checkpoint(&self) -> Result<()> {
        WritePhase::checkpoint(self)
    }
}

tokio::task_local! {
    static WRITE_PHASE: Arc<WritePhase>;
}

/// Installs `phase` as both the durable-write phase and the apply guard.
pub(crate) async fn track<F: std::future::Future>(phase: Arc<WritePhase>, future: F) -> F::Output {
    let guard: Arc<dyn loomem_core::apply_guard::ApplyGuard> = phase.clone();
    WRITE_PHASE
        .scope(phase, loomem_core::apply_guard::with_guard(guard, future))
        .await
}

/// `enter_durable` for the persist handler, with its error type.
pub(crate) async fn enter_durable_write() -> std::result::Result<(), crate::handlers::AppError> {
    enter_durable()
        .await
        .map_err(crate::handlers::AppError::Internal)
}

/// Marks the tracked job durable; outside a tracked job this is a no-op.
pub(crate) async fn enter_durable() -> Result<()> {
    let Ok(phase) = WRITE_PHASE.try_with(Arc::clone) else {
        return Ok(());
    };
    phase.enter_durable()?;
    let hold = phase.durable_hold.lock().await.take();
    if let Some(hold) = hold {
        hold.await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
