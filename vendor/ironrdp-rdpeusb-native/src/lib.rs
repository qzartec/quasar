#![cfg_attr(doc, doc = include_str!("../README.md"))]

use crate::runtime_grants::ClaimPermit;
use std::sync::{Arc, Weak};

use ironrdp_rdpeusb::client::UrbdrcListener;
use ironrdp_rdpeusb::io::{CompletionData, RequestId};
use nusb::MaybeFuture as _;

mod device;
mod filter;
mod manager;
pub mod runtime_grants;
mod urb;

#[cfg(windows)]
mod tsusb;

pub use device::OpenError;
pub use filter::{
    DEFAULT_LOCAL_CLASSES, UsbDeviceIdentity, UsbDeviceMatch, UsbFilterParseError,
    UsbRedirectionConfig,
};
pub use manager::{Announcement, RuntimeUsbControl};
#[cfg(windows)]
mod runtime_nusb;
#[cfg(windows)]
pub use runtime_nusb::RuntimeUsbDevice;

/// Work the RDP session loop must perform on behalf of the USB backend.
///
/// The backend runs USB I/O on its own threads. It reports through these events, which the session
/// loop applies to the DRDYNVC client it owns.
///
/// An event can still be queued after what produced it is gone: the device channel was closed, or the
/// connection was replaced by a reconnection that may reuse the same channel IDs.
/// [`Self::into_current`] filters those out.
///
/// The producers are the device manager, owned by the URBDRC listener, and each device backend, owned
/// by its device channel processor: both live in the DRDYNVC client of the session loop that applies
/// the events. Background threads only hold weak references to them, so a producer is dropped on that
/// same loop, before or after an event is applied, never while one is being applied.
#[derive(Debug)]
pub struct UrbdrcEvent {
    /// Alive as long as the device backend or device manager that produced the event.
    origin: Weak<()>,
    grant: Option<Arc<ClaimPermit>>,
    kind: UrbdrcEventKind,
}

impl UrbdrcEvent {
    /// Returns current work. Drops a completion if its explicit grant has been revoked, or an
    /// event if its originating device channel or connection has ended.
    pub fn into_current(self) -> Option<UrbdrcEventKind> {
        // `upgrade` decides atomically, unlike `strong_count`, which may be stale under concurrency.
        let _current = self.origin.upgrade()?;
        if self.grant.as_ref().is_some_and(|grant| !grant.is_current()) {
            return None;
        }
        Some(self.kind)
    }
}

/// The work carried by an [`UrbdrcEvent`].
#[derive(Debug)]
pub enum UrbdrcEventKind {
    /// A pending request finished.
    ///
    /// Pass it to the [`UrbdrcDeviceClient`] of `channel_id` and send the resulting message. Requests
    /// the server cancelled complete this way too, with `USBD_STATUS_CANCELED` when they were stopped.
    /// A completion for a request that is no longer pending there must be dropped.
    ///
    /// [`UrbdrcDeviceClient`]: ironrdp_rdpeusb::client::UrbdrcDeviceClient
    Completion {
        channel_id: u32,
        request_id: RequestId,
        completion: CompletionData,
    },
    /// A device was plugged in: send `ADD_VIRTUAL_CHANNEL` on the control channel.
    ///
    /// See [`UrbdrcControlClient::add_virtual_channel`].
    ///
    /// [`UrbdrcControlClient::add_virtual_channel`]: ironrdp_rdpeusb::client::UrbdrcControlClient::add_virtual_channel
    ///
    /// Call [`Announcement::sent`] once the message is sent. Dropping the announcement instead
    /// releases the device, which the backend opened and claimed ahead of the announcement.
    AddVirtualChannel {
        control_channel_id: u32,
        announcement: Announcement,
    },
    /// A redirected device went away: close its device DVC.
    CloseChannel { channel_id: u32 },
}

/// Receiver of [`UrbdrcEvent`]s, called from backend threads.
///
/// It must not block; forwarding the event to the session loop through a channel is the expected
/// implementation.
pub type UrbdrcEventSink = Arc<dyn Fn(UrbdrcEvent) + Send + Sync>;

/// Sends events on behalf of one producer, stamped with its liveness token.
#[derive(Clone)]
pub(crate) struct EventOrigin {
    token: Weak<()>,
    grant: Option<Arc<ClaimPermit>>,
    sink: UrbdrcEventSink,
}

impl EventOrigin {
    /// Events sent through the returned origin are current while `token` is alive.
    pub(crate) fn new(token: &Arc<()>, sink: UrbdrcEventSink) -> Self {
        Self {
            token: Arc::downgrade(token),
            grant: None,
            sink,
        }
    }

    pub(crate) fn with_grant(mut self, grant: Arc<ClaimPermit>) -> Self {
        self.grant = Some(grant);
        self
    }

    pub(crate) fn is_current(&self) -> bool {
        self.token.upgrade().is_some() && self.grant.as_ref().is_none_or(|grant| grant.is_current())
    }

    pub(crate) fn revoke_grant(&self) {
        if let Some(grant) = &self.grant {
            grant.revoke();
        }
    }

    pub(crate) fn sink(&self) -> &UrbdrcEventSink {
        &self.sink
    }

    pub(crate) fn send(&self, kind: UrbdrcEventKind) {
        let grant = match kind {
            UrbdrcEventKind::Completion { .. } => {
                if !self.is_current() {
                    return;
                }
                self.grant.clone()
            }
            _ => None, // Revoking a grant must not suppress its channel-close event.
        };
        (self.sink)(UrbdrcEvent {
            origin: Weak::clone(&self.token),
            grant,
            kind,
        });
    }
}

/// Build the URBDRC DVC listener that redirects the local USB devices selected by `config`.
pub fn urbdrc_listener(config: UsbRedirectionConfig, sink: UrbdrcEventSink) -> UrbdrcListener {
    let manager = manager::NusbDeviceManager::new(config, sink);
    let on_capability_exchanged = manager.on_capability_exchanged();

    UrbdrcListener::new(Box::new(on_capability_exchanged), Box::new(manager))
}

/// Sets up an explicit-only Windows listener. No device is opened by capability negotiation.
#[cfg(windows)]
pub fn runtime_urbdrc_listener(sink: UrbdrcEventSink) -> (UrbdrcListener, RuntimeUsbControl) {
    let (manager, control) = manager::NusbDeviceManager::explicit_only(sink);
    let ready = manager.on_capability_exchanged();
    let closed = manager.on_control_closed();
    (
        UrbdrcListener::new(Box::new(ready), Box::new(manager)).with_control_closed(closed),
        control,
    )
}

/// A USB device attached to this machine.
#[derive(Debug, Clone)]
pub struct LocalUsbDevice {
    pub identity: UsbDeviceIdentity,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    /// Function driver bound to the device, on Windows.
    ///
    /// Only `WinUSB` devices, or composite (`usbccgp`) devices whose interfaces all use WinUSB, can be
    /// redirected on Windows.
    pub driver: Option<String>,
}

/// List the USB devices attached to this machine.
///
/// This helps users write `id:` and `addr:` rules, and shows on Windows which driver owns each device.
pub fn local_devices() -> std::io::Result<Vec<LocalUsbDevice>> {
    let devices = nusb::list_devices().wait()?;

    Ok(devices
        .map(|info| LocalUsbDevice {
            identity: device::identity(&info),
            manufacturer: info.manufacturer_string().map(str::to_owned),
            product: info.product_string().map(str::to_owned),
            #[cfg(windows)]
            driver: info.driver().map(str::to_owned),
            #[cfg(not(windows))]
            driver: None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn events_outlive_their_producer_as_stale() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink: UrbdrcEventSink = {
            let received = Arc::clone(&received);
            Arc::new(move |event| received.lock().expect("not poisoned").push(event))
        };

        let token = Arc::new(());
        let origin = EventOrigin::new(&token, sink);
        origin.send(UrbdrcEventKind::CloseChannel { channel_id: 7 });
        origin.send(UrbdrcEventKind::CloseChannel { channel_id: 8 });

        let mut events = received
            .lock()
            .expect("not poisoned")
            .drain(..)
            .collect::<Vec<_>>()
            .into_iter();
        let current = events.next().expect("first event").into_current();
        assert!(matches!(
            current,
            Some(UrbdrcEventKind::CloseChannel { channel_id: 7 })
        ));

        // A reconnection drops the previous connection's producers before their queued events are applied.
        drop(token);
        assert!(
            events
                .next()
                .expect("second event")
                .into_current()
                .is_none()
        );
    }
}
