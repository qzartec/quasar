//! Per-connection authorization for an explicit-only URBDRC listener.
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// An inventory row tied to one observed attachment and one control channel lifetime.
#[derive(Clone)]
pub struct UsbSelection<K> {
    key: K,
    attachment: Arc<()>,
}

impl<K> UsbSelection<K> {
    pub fn key(&self) -> &K {
        &self.key
    }
}

/// One authorization. Pass this through device open, announcement and I/O paths.
#[derive(Clone)]
pub struct UsbClaim<K> {
    key: K,
    permit: Arc<ClaimPermit>,
}

#[derive(Debug)]
pub(crate) struct ClaimPermit {
    active: AtomicBool,
    open_started: AtomicBool,
}

impl ClaimPermit {
    pub(crate) fn is_current(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub(crate) fn revoke(&self) {
        self.active.store(false, Ordering::Release);
    }
}

impl<K> UsbClaim<K> {
    pub fn key(&self) -> &K {
        &self.key
    }

    pub fn is_current(&self) -> bool {
        self.permit.is_current()
    }

    pub(crate) fn permit(&self) -> Arc<ClaimPermit> {
        Arc::clone(&self.permit)
    }

    /// Opens only the granted key. If it was revoked during open, drops the result locally.
    pub fn open_if_current<T>(&self, open: impl FnOnce(&K) -> Option<T>) -> Option<T> {
        if !self.is_current()
            || self.permit.open_started.swap(true, Ordering::AcqRel)
            || !self.is_current()
        {
            return None;
        }
        let device = open(&self.key)?;
        self.is_current().then_some(device)
    }
}

struct Entry {
    attachment: Arc<()>,
    claim: Option<Arc<ClaimPermit>>,
}

/// A fresh state is deliberately unable to authorize any USB device.
pub struct RuntimeUsbGrants<K> {
    logged_in: bool,
    control_ready: bool,
    disconnected: bool,
    devices: HashMap<K, Entry>,
}

impl<K> Default for RuntimeUsbGrants<K> {
    fn default() -> Self {
        Self {
            logged_in: false,
            control_ready: false,
            disconnected: false,
            devices: HashMap::new(),
        }
    }
}

impl<K: Clone + Eq + Hash> RuntimeUsbGrants<K> {
    /// Called by the session loop after actual login completion.
    pub fn login_completed(&mut self) {
        self.logged_in = true;
    }

    /// Called by the channel manager after the control capability exchange.
    pub fn control_ready(&mut self) {
        self.control_ready = true;
    }

    /// Records a presently attached, policy-eligible OS device. This never grants it.
    pub fn attached(&mut self, key: K) -> Option<UsbSelection<K>> {
        if self.disconnected {
            return None;
        }
        let entry = self.devices.entry(key.clone()).or_insert_with(|| Entry {
            attachment: Arc::new(()),
            claim: None,
        });
        Some(UsbSelection {
            key,
            attachment: Arc::clone(&entry.attachment),
        })
    }

    pub fn is_ready(&self) -> bool {
        self.logged_in && self.control_ready && !self.disconnected
    }

    /// Called only for a user's affirmative choice of the specified inventory row.
    pub fn grant(&mut self, selection: &UsbSelection<K>) -> Option<UsbClaim<K>> {
        if !self.is_ready() {
            return None;
        }
        let current = self.devices.get_mut(&selection.key)?;
        if !Arc::ptr_eq(&current.attachment, &selection.attachment) || current.claim.is_some() {
            return None;
        }
        let permit = Arc::new(ClaimPermit {
            active: AtomicBool::new(true),
            open_started: AtomicBool::new(false),
        });
        current.claim = Some(Arc::clone(&permit));
        Some(UsbClaim {
            key: selection.key.clone(),
            permit,
        })
    }

    /// Releases one failed open or announcement without touching a newer grant.
    pub(crate) fn release(&mut self, claim: &UsbClaim<K>) {
        if self
            .devices
            .get(claim.key())
            .and_then(|entry| entry.claim.as_ref())
            .is_some_and(|current| Arc::ptr_eq(current, &claim.permit))
        {
            self.revoke_device(claim.key());
        }
    }

    pub(crate) fn revoke_selected(&mut self, selection: &UsbSelection<K>) -> bool {
        if !self.devices.get(selection.key()).is_some_and(|entry| {
            Arc::ptr_eq(&entry.attachment, &selection.attachment) && entry.claim.is_some()
        }) {
            return false;
        }
        self.revoke_device(selection.key());
        true
    }

    /// Device removal or explicit unshare. A subsequent attachment needs a new choice.
    pub fn revoke_device(&mut self, key: &K) {
        if let Some(entry) = self.devices.remove(key)
            && let Some(claim) = entry.claim
        {
            claim.revoke();
        }
    }

    pub fn control_closed(&mut self) {
        self.control_ready = false;
        self.revoke_all();
    }

    /// Permanently revokes a connection. A reconnect gets a fresh grant state.
    pub fn disconnect(&mut self) {
        self.disconnected = true;
        self.control_closed();
    }
}

impl<K> RuntimeUsbGrants<K> {
    fn revoke_all(&mut self) {
        for (_, entry) in self.devices.drain() {
            if let Some(claim) = entry.claim {
                claim.revoke();
            }
        }
    }
}

impl<K> Drop for RuntimeUsbGrants<K> {
    fn drop(&mut self) {
        self.revoke_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_exact_selection_is_opened_after_login_and_control_exchange() {
        let mut grants = RuntimeUsbGrants::default();
        // Same model IDs are irrelevant. The chosen key is the actual attachment ID.
        let first = grants.attached(71).unwrap();
        let second = grants.attached(72).unwrap();
        assert!(grants.grant(&first).is_none());
        grants.login_completed();
        assert!(grants.grant(&first).is_none());
        grants.control_ready();

        let claim = grants.grant(&first).unwrap();
        assert_eq!(claim.open_if_current(|key| Some(*key)), Some(71));
        assert!(claim.clone().open_if_current(|key| Some(*key)).is_none());
        assert!(grants.grant(&first).is_none());
        assert_eq!(second.key(), &72);
        assert!(grants.devices.get(second.key()).unwrap().claim.is_none());
        assert!(grants.attached(73).is_some());
        assert!(grants.devices.get(&73).unwrap().claim.is_none());
    }

    #[test]
    fn unplug_and_channel_reopen_reject_stale_permission() {
        let mut grants = RuntimeUsbGrants::default();
        grants.control_ready();
        let original = grants.attached(71).unwrap();
        assert!(grants.grant(&original).is_none());
        grants.login_completed();
        let claim = grants.grant(&original).unwrap();
        grants.revoke_device(&71);
        assert!(
            claim
                .open_if_current(|_| -> Option<()> { panic!("stale grant opened USB") })
                .is_none()
        );
        let plugged_again = grants.attached(71).unwrap();
        assert!(grants.grant(&original).is_none());

        let new_claim = grants.grant(&plugged_again).unwrap();
        grants.control_closed();
        assert!(!new_claim.is_current());
        grants.control_ready();
        let attached_after_channel_reopen = grants.attached(71).unwrap();
        assert!(grants.grant(&plugged_again).is_none());
        assert!(grants.grant(&attached_after_channel_reopen).is_some());
    }

    #[test]
    fn closing_during_fake_open_releases_the_device_without_announcing() {
        struct Opened(Arc<AtomicBool>);

        impl Drop for Opened {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let mut grants = RuntimeUsbGrants::default();
        grants.control_ready();
        grants.login_completed();
        let selection = grants.attached(71).unwrap();
        let claim = grants.grant(&selection).unwrap();
        let closed = Arc::new(AtomicBool::new(false));

        let result = claim.open_if_current(|key| {
            assert_eq!(*key, 71);
            grants.disconnect();
            Some(Opened(Arc::clone(&closed)))
        });
        assert!(result.is_none());
        assert!(closed.load(Ordering::Acquire));
        assert!(grants.grant(&selection).is_none());
        assert!(grants.attached(71).is_none());
    }

    #[test]
    fn explicit_revoke_applies_only_to_the_exact_attachment() {
        let mut grants = RuntimeUsbGrants::default();
        grants.control_ready();
        grants.login_completed();
        let old = grants.attached(71).unwrap();
        let old_claim = grants.grant(&old).unwrap();
        let other = grants.attached(72).unwrap();
        let other_claim = grants.grant(&other).unwrap();
        assert!(grants.revoke_selected(&old));
        assert!(!old_claim.is_current());
        assert!(other_claim.is_current());
        let fresh = grants.attached(71).unwrap();
        let fresh_claim = grants.grant(&fresh).unwrap();
        assert!(!grants.revoke_selected(&old));
        assert!(fresh_claim.is_current());
    }

    #[test]
    fn connection_drop_revokes_all_copies_and_new_session_needs_its_own_selection() {
        let mut grants = RuntimeUsbGrants::default();
        grants.control_ready();
        grants.login_completed();
        let selection = grants.attached(71).unwrap();
        let queued = grants.grant(&selection).unwrap();
        let in_flight = queued.clone();
        drop(grants);

        assert!(!queued.is_current());
        assert!(!in_flight.is_current());
        let mut next = RuntimeUsbGrants::default();
        next.control_ready();
        next.login_completed();
        let current = next.attached(71).unwrap();
        assert!(next.grant(&selection).is_none());
        assert!(next.grant(&current).is_some());
    }
}
