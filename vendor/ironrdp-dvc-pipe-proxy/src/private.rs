use ironrdp_pdu::{PduResult, pdu_other_err};
use ironrdp_svc::SvcMessage;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

use crate::DvcNamedPipeProxy;

/// The connection owner supplies the actual profile ID and a fresh connection ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectDvcScope {
    pub profile: u128,
    pub connection: u128,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DvcCarrier {
    Direct,
    Other,
}

pub struct DirectDvcGrant {
    scope: DirectDvcScope,
    channel: String,
}

impl DirectDvcGrant {
    /// Call only after explicit one-shot consent on this direct connection.
    /// Protocol names are preserved exactly. Built-in names are reserved.
    pub fn issue(scope: DirectDvcScope, carrier: DvcCarrier, channel: &str) -> PduResult<Self> {
        let valid = (1..=255).contains(&channel.len())
            && channel.trim() == channel
            && channel.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ')
            && !reserved_name(channel);
        if carrier != DvcCarrier::Direct || scope.profile == 0 || scope.connection == 0 || !valid {
            return Err(pdu_other_err!(
                "DVC grant requires a direct session and an unreserved explicit vendor channel"
            ));
        }
        Ok(Self {
            scope,
            channel: channel.to_owned(),
        })
    }

    /// Register only in the selected direct session's own DRDYNVC collection.
    pub fn attach<F, Fut>(
        self,
        session: &mut ironrdp_dvc::DrdynvcClient,
        actual: DirectDvcScope,
        carrier: DvcCarrier,
        callback: F,
    ) -> PduResult<PrivateDvcControl>
    where
        F: Fn(LeasedDvcWrite) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PduResult<()>> + Send + 'static,
    {
        if session.has_channel_name(&self.channel) {
            return Err(pdu_other_err!("DVC grant collides with a registered channel"));
        }
        let (proxy, control) = self.into_proxy(actual, carrier, callback)?;
        session.attach_dynamic_channel(proxy);
        Ok(control)
    }

    fn into_proxy<F, Fut>(
        self,
        actual: DirectDvcScope,
        carrier: DvcCarrier,
        callback: F,
    ) -> PduResult<(DvcNamedPipeProxy, PrivateDvcControl)>
    where
        F: Fn(LeasedDvcWrite) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PduResult<()>> + Send + 'static,
    {
        if actual != self.scope || carrier != DvcCarrier::Direct {
            return Err(pdu_other_err!("DVC grant does not match active direct connection"));
        }
        let label = format!("BATAT-RDP-DVC-{}", uuid::Uuid::new_v4().simple());
        let lease = Arc::new(Lease {
            scope: actual,
            local_path: format!(r"\\.\pipe\{label}"),
            state: Mutex::new(State::Fresh),
            cancel: CancellationToken::new(),
        });
        let callback_lease = lease.clone();
        let mut proxy = DvcNamedPipeProxy::new_async(&self.channel, &label, move |channel_id, messages| {
            callback(LeasedDvcWrite {
                lease: callback_lease.clone(),
                channel_id,
                messages,
            })
        });
        proxy.set_private(lease.clone());
        Ok((proxy, PrivateDvcControl { lease }))
    }
}

fn reserved_name(channel: &str) -> bool {
    let folded = channel.to_ascii_lowercase();
    folded.starts_with("microsoft::windows::rds::")
        || folded.starts_with("rdcamera_")
        || matches!(
            folded.as_str(),
            "drdynvc"
                | "rdpdr"
                | "cliprdr"
                | "rdpsnd"
                | "rail"
                | "echo"
                | "urbdrc"
                | "audio_input"
                | "audio_playback_dvc"
                | "audio_playback_lossy_dvc"
                | "pnpdr"
                | "fileredirectorchannel"
                | "webauthn_channel"
                | "wmsaud"
                | "wmsdl"
                | "textinput_servertoclientdvc"
                | "textinput_clienttoserverdvc"
                | "freerdp::advanced::input"
        )
}

#[derive(Clone, Copy)]
enum State {
    Fresh,
    Starting(u32),
    Established(u32),
    Revoked(Option<u32>),
}

pub(crate) struct Lease {
    scope: DirectDvcScope,
    local_path: String,
    state: Mutex<State>,
    pub(crate) cancel: CancellationToken,
}

impl Lease {
    pub(crate) fn start(&self, id: u32) -> PduResult<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(*state, State::Fresh) {
            return Err(pdu_other_err!("DVC one-shot grant was already used or revoked"));
        }
        *state = State::Starting(id);
        Ok(())
    }

    pub(crate) fn pipe_ready(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let State::Starting(id) = *state else {
            return false;
        };
        *state = State::Established(id);
        true
    }

    pub(crate) fn accepts(&self, id: u32) -> bool {
        matches!(*self.state.lock().unwrap_or_else(|e| e.into_inner()),
            State::Starting(channel) | State::Established(channel) if channel == id)
    }

    pub(crate) fn revoke(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let channel = match *state {
            State::Fresh => None,
            State::Starting(id) | State::Established(id) => Some(id),
            State::Revoked(id) => id,
        };
        *state = State::Revoked(channel);
        self.cancel.cancel();
    }
}

pub struct PrivateDvcControl {
    lease: Arc<Lease>,
}

impl PrivateDvcControl {
    /// Nonce is available only after successful private pipe creation.
    pub fn local_path(&self) -> Option<&str> {
        let state = self.lease.state.lock().unwrap_or_else(|e| e.into_inner());
        matches!(*state, State::Established(_)).then_some(&self.lease.local_path)
    }

    /// Returns whether the ID belongs to this grant, including after revocation.
    pub fn owns_channel(&self, id: u32) -> bool {
        let state = self.lease.state.lock().unwrap_or_else(|e| e.into_inner());
        matches!(*state, State::Starting(channel) | State::Established(channel) | State::Revoked(Some(channel)) if channel == id)
    }

    pub fn revoke(&self) {
        self.lease.revoke();
    }
}

impl Drop for PrivateDvcControl {
    fn drop(&mut self) {
        self.revoke();
    }
}

/// Queue this envelope instead of queuing reusable raw SVC data.
pub struct LeasedDvcWrite {
    lease: Arc<Lease>,
    channel_id: u32,
    messages: Vec<SvcMessage>,
}

impl std::fmt::Debug for LeasedDvcWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeasedDvcWrite").finish_non_exhaustive()
    }
}

impl LeasedDvcWrite {
    pub fn channel_id(&self) -> u32 {
        self.channel_id
    }

    /// Observe revocation while committing an already-authorized frame.
    /// A cancelled partial write requires closing the carrier.
    pub fn revocation(&self) -> impl Future<Output = ()> + Send + 'static {
        self.lease.cancel.clone().cancelled_owned()
    }

    /// The active-session writer invokes this at final dequeue, synchronously, with the
    /// current connection and channel. The closure must commit to that current
    /// transport without queuing a new ungated event, awaiting or reentering the lease.
    pub fn deliver<T>(
        self,
        current: DirectDvcScope,
        channel: u32,
        send: impl FnOnce(Vec<SvcMessage>) -> T,
    ) -> Option<T> {
        let state = self.lease.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.lease.scope != current
            || self.channel_id != channel
            || !matches!(*state, State::Established(active) if active == channel)
        {
            return None;
        }
        Some(send(self.messages))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::time::Duration;
    use ironrdp_core::{decode, encode_vec};
    use ironrdp_dvc::{
        DrdynvcClient,
        pdu::{
            ClosePdu, CreateRequestPdu, CreationStatus, DataPdu, DrdynvcClientPdu, DrdynvcDataPdu, DrdynvcServerPdu,
        },
    };
    use ironrdp_svc::SvcProcessor;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::windows::named_pipe::ClientOptions,
        sync::mpsc,
        time::{sleep, timeout},
    };

    const CHANNEL: &str = "FixtureVendor::Windows::Synthetic";
    const SCOPE: DirectDvcScope = DirectDvcScope {
        profile: 7,
        connection: 11,
    };
    const ID: u32 = 37;

    fn create(session: &mut DrdynvcClient, id: u32) -> bool {
        let request = DrdynvcServerPdu::Create(CreateRequestPdu::new(id, CHANNEL.to_owned()));
        let responses = session.process(&encode_vec(&request).unwrap()).unwrap();
        responses.iter().any(|response| {
            matches!(decode::<DrdynvcClientPdu>(&response.encode_unframed_pdu().unwrap()).unwrap(),
                DrdynvcClientPdu::Create(ack) if ack.channel_id() == id && ack.creation_status() == CreationStatus::OK)
        })
    }

    fn attach(session: &mut DrdynvcClient) -> (PrivateDvcControl, mpsc::Receiver<LeasedDvcWrite>) {
        let (send, recv) = mpsc::channel(4);
        let grant = DirectDvcGrant::issue(SCOPE, DvcCarrier::Direct, CHANNEL).unwrap();
        let control = grant
            .attach(session, SCOPE, DvcCarrier::Direct, move |message| {
                let send = send.clone();
                async move {
                    send.send(message)
                        .await
                        .map_err(|_| pdu_other_err!("fixture queue closed"))
                }
            })
            .unwrap();
        (control, recv)
    }

    async fn path(control: &PrivateDvcControl) -> String {
        timeout(Duration::from_secs(2), async {
            loop {
                if let Some(path) = control.local_path() {
                    return path.to_owned();
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }

    #[test]
    fn one_time_grant_rejects_cross_profile_carrier_and_reserved_name() {
        for name in [
            "drdynvc",
            "Microsoft::Windows::RDS::InteractiveEntraAuth",
            "rdcamera_Device_Enumerator",
            "invalid\0vendor",
        ] {
            assert!(DirectDvcGrant::issue(SCOPE, DvcCarrier::Direct, name).is_err());
        }
        assert!(DirectDvcGrant::issue(SCOPE, DvcCarrier::Other, CHANNEL).is_err());
        for actual in [
            DirectDvcScope { profile: 8, ..SCOPE },
            DirectDvcScope {
                connection: 12,
                ..SCOPE
            },
        ] {
            let mut session = DrdynvcClient::new();
            let grant = DirectDvcGrant::issue(SCOPE, DvcCarrier::Direct, CHANNEL).unwrap();
            assert!(
                grant
                    .attach(&mut session, actual, DvcCarrier::Direct, |_| async { Ok(()) })
                    .is_err()
            );
            assert!(!session.has_channel_name(CHANNEL));
        }
        let mut session = DrdynvcClient::new();
        let (_first, _) = attach(&mut session);
        let grant = DirectDvcGrant::issue(SCOPE, DvcCarrier::Direct, CHANNEL).unwrap();
        assert!(
            grant
                .attach(&mut session, SCOPE, DvcCarrier::Direct, |_| async { Ok(()) })
                .is_err()
        );
    }

    #[tokio::test]
    async fn drdynvc_and_win32_pipe_round_trip_then_revoke_queued_data() {
        let mut session = DrdynvcClient::new();
        let (control, mut output) = attach(&mut session);
        assert!(control.local_path().is_none());
        assert!(create(&mut session, ID));
        let pipe = path(&control).await;
        assert!(pipe.starts_with(r"\\.\pipe\BATAT-RDP-DVC-"));
        let mut helper = ClientOptions::new().open(&pipe).unwrap();
        assert!(ClientOptions::new().open(&pipe).is_err());

        let send = DrdynvcServerPdu::Data(DrdynvcDataPdu::Data(DataPdu::new(ID, b"from server".to_vec())));
        session.process(&encode_vec(&send).unwrap()).unwrap();
        let mut bytes = [0; 11];
        timeout(Duration::from_secs(2), helper.read_exact(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&bytes, b"from server");

        helper.write_all(b"from helper").await.unwrap();
        let event = timeout(Duration::from_secs(2), output.recv()).await.unwrap().unwrap();
        let wire = event
            .deliver(SCOPE, ID, |messages| {
                assert_eq!(messages.len(), 1);
                messages[0].encode_unframed_pdu().unwrap()
            })
            .unwrap();
        let decoded = decode::<DrdynvcClientPdu>(&wire).unwrap();
        let DrdynvcClientPdu::Data(DrdynvcDataPdu::Data(pdu)) = decoded else {
            panic!("expected DVC data");
        };
        assert_eq!(pdu.data(), b"from helper");

        helper.write_all(b"stale").await.unwrap();
        let queued = timeout(Duration::from_secs(2), output.recv()).await.unwrap().unwrap();
        control.revoke();
        assert!(control.local_path().is_none());
        assert!(
            queued
                .deliver(SCOPE, ID, |_| panic!("revoked write reached dispatch"))
                .is_none()
        );
        assert!(session.process(&encode_vec(&send).unwrap()).is_err());

        let close = DrdynvcServerPdu::Close(ClosePdu::new(ID));
        session.process(&encode_vec(&close).unwrap()).unwrap();
        assert!(!create(&mut session, ID + 1));
        assert!(ClientOptions::new().open(&pipe).is_err());
    }

    #[tokio::test]
    async fn remote_close_kills_queued_events_and_one_shot_cannot_reopen() {
        let mut session = DrdynvcClient::new();
        let (control, mut output) = attach(&mut session);
        assert!(create(&mut session, ID));
        let pipe = path(&control).await;
        let mut helper = ClientOptions::new().open(&pipe).unwrap();
        for (scope, channel) in [
            (
                DirectDvcScope {
                    connection: SCOPE.connection + 1,
                    ..SCOPE
                },
                ID,
            ),
            (SCOPE, ID + 1),
        ] {
            helper.write_all(b"synthetic").await.unwrap();
            let event = timeout(Duration::from_secs(2), output.recv()).await.unwrap().unwrap();
            assert!(
                event
                    .deliver(scope, channel, |_| panic!("event crossed a connection or channel"))
                    .is_none()
            );
        }
        helper.write_all(b"queue then close").await.unwrap();
        let event = timeout(Duration::from_secs(2), output.recv()).await.unwrap().unwrap();
        session
            .process(&encode_vec(&DrdynvcServerPdu::Close(ClosePdu::new(ID))).unwrap())
            .unwrap();
        assert!(
            event
                .deliver(SCOPE, ID, |_| panic!("DVC close leaked queued output"))
                .is_none()
        );
        assert!(control.local_path().is_none());
        assert!(!create(&mut session, ID));
        assert!(ClientOptions::new().open(&pipe).is_err());
    }

    #[tokio::test]
    async fn helper_disconnect_revokes_pipe_and_queued_payload_without_reopening() {
        let mut session = DrdynvcClient::new();
        let (control, mut output) = attach(&mut session);
        assert!(create(&mut session, ID));
        let pipe = path(&control).await;
        let mut helper = ClientOptions::new().open(&pipe).unwrap();
        helper.write_all(b"last helper bytes").await.unwrap();
        let event = timeout(Duration::from_secs(2), output.recv()).await.unwrap().unwrap();
        drop(helper);
        timeout(Duration::from_secs(2), async {
            while control.local_path().is_some() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            event
                .deliver(SCOPE, ID, |_| panic!("stale helper bytes dispatched"))
                .is_none()
        );
        assert!(ClientOptions::new().open(&pipe).is_err());
        let close = DrdynvcServerPdu::Close(ClosePdu::new(ID));
        session.process(&encode_vec(&close).unwrap()).unwrap();
        assert!(!create(&mut session, ID));
    }
}
