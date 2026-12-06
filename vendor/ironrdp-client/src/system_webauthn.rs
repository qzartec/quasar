//! Windows WebAuthn redirection through the system DVC plugin.

use std::sync::{Arc, Mutex, Weak};

use ironrdp_core::impl_as_any;
use ironrdp_dvc::{DvcChannelListener, DvcClientProcessor, DvcMessage, DvcProcessor, DynamicChannelId};
use ironrdp_pdu::{PduResult, pdu_other_err};
use ironrdp_svc::SvcMessage;

type OpeningChannel = Arc<Mutex<Option<Weak<()>>>>;

pub struct SystemWebAuthnReply {
    lease: Weak<()>,
    channel: u32,
    messages: Vec<SvcMessage>,
}

impl core::fmt::Debug for SystemWebAuthnReply {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SystemWebAuthnReply").field("channel", &self.channel).finish_non_exhaustive()
    }
}

impl SystemWebAuthnReply {
    #[cfg(all(test, feature = "rdpdr", feature = "location"))]
    pub(crate) fn test_reply(channel: u32, owner: &Arc<()>, messages: Vec<SvcMessage>) -> Self {
        Self { lease: Arc::downgrade(owner), channel, messages }
    }

    pub(crate) fn into_messages(self) -> Option<(u32, Vec<SvcMessage>)> {
        (self.lease.strong_count() != 0).then_some((self.channel, self.messages))
    }
}

/// An outbound reply can only be delivered while the DVC that issued it is live.
pub(crate) fn listener(
    parent_hwnd: Option<isize>,
    remote_app: bool,
    on_write: impl Fn(SystemWebAuthnReply) -> PduResult<()> + Send + Sync + 'static,
) -> PduResult<Option<GuardedListener>> {
    let dll = ironrdp_dvc_com_plugin::webauthn_dll_path()
        .map_err(|_| pdu_other_err!("could not locate the Windows WebAuthn plugin"))?;
    let opening_channel = OpeningChannel::default();
    let factory_slot = opening_channel.clone();
    let on_write = Arc::new(on_write);
    let on_write_factory = move || {
        let lease = factory_slot.lock().expect("channel slot not poisoned").clone().unwrap_or_default();
        let on_write = on_write.clone();
        let callback = move |channel, messages| {
            if lease.strong_count() == 0 {
                return Err(pdu_other_err!("WebAuthn channel closed"));
            }
            on_write(SystemWebAuthnReply { lease: lease.clone(), channel, messages })
        };
        Box::new(callback) as Box<dyn Fn(u32, Vec<SvcMessage>) -> PduResult<()> + Send>
    };
    let native = match parent_hwnd {
        Some(hwnd) => ironrdp_dvc_com_plugin::load_dvc_plugin_listeners_with_window(
            &dll, hwnd, remote_app, on_write_factory,
        ),
        None => ironrdp_dvc_com_plugin::load_dvc_plugin_listeners(&dll, on_write_factory),
    }?;

    Ok(native.into_iter().find(|item| item.channel_name() == ironrdp_rdpewa::CHANNEL_NAME).map(|native| {
        GuardedListener { native: Box::new(native), opening_channel }
    }))
}

pub(crate) struct GuardedListener {
    native: Box<dyn DvcChannelListener>,
    opening_channel: OpeningChannel,
}

impl DvcChannelListener for GuardedListener {
    fn channel_name(&self) -> &str {
        self.native.channel_name()
    }

    fn create(&mut self, channel_id: DynamicChannelId) -> Option<Box<dyn DvcClientProcessor>> {
        Some(Box::new(GuardedChannel {
            native: self.native.create(channel_id)?,
            opening_channel: self.opening_channel.clone(),
            lease: None,
        }))
    }
}

struct GuardedChannel {
    native: Box<dyn DvcClientProcessor>,
    opening_channel: OpeningChannel,
    lease: Option<Arc<()>>,
}

impl_as_any!(GuardedChannel);

impl DvcProcessor for GuardedChannel {
    fn channel_name(&self) -> &str {
        self.native.channel_name()
    }

    fn start(&mut self, channel_id: u32) -> PduResult<Vec<DvcMessage>> {
        self.lease = None;
        let lease = Arc::new(());
        // DvcComChannel invokes its write callback factory synchronously from start.
        *self.opening_channel.lock().expect("channel slot not poisoned") = Some(Arc::downgrade(&lease));
        let result = self.native.start(channel_id);
        *self.opening_channel.lock().expect("channel slot not poisoned") = None;
        if result.is_ok() {
            self.lease = Some(lease);
        }
        result
    }

    fn process(&mut self, channel_id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        self.native.process(channel_id, payload)
    }

    fn close(&mut self, channel_id: u32) {
        self.lease = None;
        self.native.close(channel_id);
    }
}

impl DvcClientProcessor for GuardedChannel {}

impl Drop for GuardedChannel {
    fn drop(&mut self) {
        self.lease = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SyntheticChannel {
        opening: OpeningChannel,
        captured: Arc<Mutex<Vec<Weak<()>>>>,
    }

    impl_as_any!(SyntheticChannel);

    impl DvcProcessor for SyntheticChannel {
        fn channel_name(&self) -> &str { ironrdp_rdpewa::CHANNEL_NAME }

        fn start(&mut self, _: u32) -> PduResult<Vec<DvcMessage>> {
            self.captured.lock().unwrap().push(self.opening.lock().unwrap().clone().unwrap());
            Ok(Vec::new())
        }

        fn process(&mut self, _: u32, _: &[u8]) -> PduResult<Vec<DvcMessage>> { Ok(Vec::new()) }
        fn close(&mut self, _: u32) {}
    }
    impl DvcClientProcessor for SyntheticChannel {}

    #[test]
    fn reopening_the_same_channel_does_not_revalidate_old_webauthn_replies() {
        let opening = OpeningChannel::default();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut channel = GuardedChannel {
            native: Box::new(SyntheticChannel { opening: opening.clone(), captured: captured.clone() }),
            opening_channel: opening.clone(),
            lease: None,
        };
        channel.start(9).unwrap();
        assert!(opening.lock().unwrap().is_none());
        let queued = SystemWebAuthnReply {
            lease: captured.lock().unwrap()[0].clone(),
            channel: 9,
            messages: vec![SvcMessage::from(b"synthetic-private-payload".to_vec())],
        };
        assert!(!format!("{queued:?}").contains("synthetic-private-payload"));
        channel.close(9);
        channel.start(9).unwrap();
        assert!(queued.into_messages().is_none());
        assert!(captured.lock().unwrap()[0].upgrade().is_none());
        assert!(captured.lock().unwrap()[1].upgrade().is_some());
        drop(channel);
        assert!(captured.lock().unwrap()[1].upgrade().is_none());
    }
}
