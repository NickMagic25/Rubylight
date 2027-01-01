//! A single remembered troubleshooting approval. The bot keeps the credential.
//! Lock the consent guard before this state, including during revocation.
use super::{AssistToken, Service, lock};
use crate::state;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use subtle::ConstantTimeEq;

#[derive(Serialize, Deserialize)]
struct Approval {
    digest: [u8; 32],
    approved_ms: u64,
    duration_ms: u64,
}

impl Approval {
    fn remaining(&self, now: u64) -> Option<Option<u64>> {
        let elapsed = now.checked_sub(self.approved_ms)?;
        if self.duration_ms == 0 {
            return Some(None);
        }
        self.duration_ms
            .checked_sub(elapsed)
            .filter(|n| *n > 0)
            .map(Some)
    }
}

#[derive(Default)]
pub(super) struct Restore {
    path: Option<PathBuf>,
    saved: Option<Approval>,
    pending: Option<(String, [u8; 32])>,
}

impl Restore {
    pub(super) fn saved(&self, now: u64) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|s| s.remaining(now).is_some())
    }

    pub(super) fn offered(&self, id: &str) -> bool {
        self.path.is_some() && self.pending.as_ref().is_some_and(|(asked, _)| asked == id)
    }

    pub(super) fn request(
        &mut self,
        id: String,
        key: Option<&AssistToken>,
        now: u64,
    ) -> Option<Option<u64>> {
        self.pending = None;
        self.path.as_ref()?;
        let key = key.filter(|k| k.well_formed())?;
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(key).ok()?).into();
        self.pending = Some((id, digest));
        let saved = self.saved.as_ref()?;
        if bool::from(saved.digest.ct_eq(&digest)) {
            return saved.remaining(now);
        }
        None
    }

    fn forget(&mut self) -> Result<(), String> {
        self.saved = None;
        if let Some(path) = &self.path {
            state::remove_if_there(path).map_err(|_| "Could not remove the saved MCP approval. Check the settings folder permissions.")?;
        }
        Ok(())
    }
}

impl Service {
    /// Called when the bridge starts and when either troubleshooting switch changes.
    pub fn configure_restore(&self, path: PathBuf, enabled: bool) -> Result<(), String> {
        let guard = lock(&self.guard);
        let mut restore = lock(&self.restore);
        if !enabled || !guard.enabled() {
            *restore = Restore::default();
            return state::remove_if_there(&path)
                .map_err(|_| "Could not remove the saved MCP approval.".into());
        }
        if restore.path.is_none() {
            restore.path = Some(path.clone());
            restore.saved = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            if !restore.saved(self.host.now_unix_ms()) {
                restore.forget()?;
            }
        }
        Ok(())
    }

    /// Only persist when the click confirms the same choice shown in the prompt.
    pub fn approve(&self, id: &str, minutes: u32, remember: bool) -> Result<bool, String> {
        let mut guard = lock(&self.guard);
        let mut restore = lock(&self.restore);
        let now = self.now();
        if guard.snapshot(now).pending.is_none_or(|p| p.id != id) {
            return Ok(false);
        }
        if remember != restore.offered(id) {
            return Err("The approval changed. Review the request again.".into());
        }
        let duration_ms = u64::from(minutes) * 60_000;
        if let (true, Some(path), Some((_, digest))) = (remember, &restore.path, &restore.pending) {
            let saved = Approval {
                digest: *digest,
                approved_ms: self.host.now_unix_ms(),
                duration_ms,
            };
            state::write_json(path, &saved).map_err(
                |_| "Could not save the MCP approval. Check the settings folder permissions.",
            )?;
            restore.saved = Some(saved);
        } else {
            restore.forget()?;
        }
        restore.pending = None;
        Ok(guard.allow_for(id, now, (minutes != 0).then_some(duration_ms)))
    }

    /// Also forget an offline bot, even if it has not reconnected since startup.
    pub fn end(&self) -> Result<bool, String> {
        let ended = {
            let mut guard = lock(&self.guard);
            let mut restore = lock(&self.restore);
            let ended = guard.end(self.now()) || restore.saved.is_some();
            restore.forget()?;
            ended
        };
        self.close_stale(self.now());
        Ok(ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_never_renews_a_timed_approval() {
        let approval = Approval {
            digest: [0; 32],
            approved_ms: 100,
            duration_ms: 60_000,
        };
        assert_eq!(approval.remaining(99), None);
        assert_eq!(approval.remaining(60_099), Some(Some(1)));
        assert_eq!(approval.remaining(60_100), None);
    }
}
