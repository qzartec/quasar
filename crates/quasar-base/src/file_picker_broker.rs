use crate::file_picker::{Options, Picker, PickerResult, Request, Selection};
use eframe::egui::{Context, ViewportId};
use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
        Arc,
    },
    time::Duration,
};

const CAPACITY: usize = 8;
const DRAIN_LIMIT: usize = 8;

pub type Owner = crate::ui_dialogs::OwnerIdentity;

pub enum Reply {
    Selected(Selection),
    Cancelled,
    Failed(io::Error),
}

#[cfg_attr(not(test), allow(dead_code))]
struct Envelope {
    #[allow(dead_code)]
    token: u64,
    owner: Owner,
    request: Request,
    options: Options,
    cancelled: Arc<AtomicBool>,
    reply: SyncSender<Reply>,
    permit: Permit,
}

struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub struct Ticket {
    #[cfg_attr(not(test), allow(dead_code))]
    token: u64,
    cancelled: Arc<AtomicBool>,
    receiver: Receiver<Reply>,
    repaint: Context,
}
#[cfg_attr(not(test), allow(dead_code))]
impl Ticket {
    #[cfg(any(test, feature = "test-support"))]
    pub fn selected_for_test(selection: Selection) -> Self {
        Self::reply_for_test(Reply::Selected(selection))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reply_for_test(reply: Reply) -> Self {
        let (send, receiver) = mpsc::sync_channel(1);
        send.send(reply).ok().unwrap();
        Self {
            token: 0,
            cancelled: Arc::new(AtomicBool::new(false)),
            receiver,
            repaint: Context::default(),
        }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.repaint.request_repaint();
    }
    pub fn try_take(&self) -> Option<Reply> {
        match self.receiver.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Reply::Cancelled),
        }
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone)]
pub struct Client {
    sender: SyncSender<Envelope>,
    next: Arc<AtomicU64>,
    outstanding: Arc<AtomicUsize>,
    repaint: Context,
}
#[derive(Debug)]
pub enum SubmitError {
    Busy,
    Closed,
    OwnerMismatch,
}
impl Client {
    pub fn submit(&self, request: Request, owner: Owner) -> Result<Ticket, SubmitError> {
        self.submit_with_options(request, owner, Options::default())
    }

    pub fn submit_with_options(
        &self,
        request: Request,
        owner: Owner,
        options: Options,
    ) -> Result<Ticket, SubmitError> {
        if request.owner != owner.viewport
            || !crate::ui_dialogs::owner_identity_live(&self.repaint, owner)
        {
            return Err(SubmitError::OwnerMismatch);
        }
        let mut count = self.outstanding.load(Ordering::Acquire);
        loop {
            if count >= CAPACITY {
                return Err(SubmitError::Busy);
            }
            match self.outstanding.compare_exchange_weak(
                count,
                count + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => count = actual,
            }
        }
        let permit = Permit(self.outstanding.clone());
        let token = self.next.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        let (reply, receiver) = mpsc::sync_channel(1);
        let envelope = Envelope {
            token,
            owner,
            request,
            options,
            cancelled: cancelled.clone(),
            reply,
            permit,
        };
        match self.sender.try_send(envelope) {
            Ok(()) => {
                self.repaint.request_repaint();
                Ok(Ticket {
                    token,
                    cancelled,
                    receiver,
                    repaint: self.repaint.clone(),
                })
            }
            Err(TrySendError::Full(_)) => Err(SubmitError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(SubmitError::Closed),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
struct Active {
    owner: Owner,
    cancelled: Arc<AtomicBool>,
    reply: SyncSender<Reply>,
    picker: Picker,
    #[allow(dead_code)]
    permit: Permit,
}
pub struct Broker {
    incoming: Receiver<Envelope>,
    client: Client,
    queue: VecDeque<Envelope>,
    active: Option<Active>,
    owners: HashMap<ViewportId, u64>,
}
#[cfg_attr(not(test), allow(dead_code))]
impl Broker {
    pub fn new(ctx: &Context) -> Self {
        let (sender, incoming) = mpsc::sync_channel(CAPACITY);
        Self {
            incoming,
            client: Client {
                sender,
                next: Arc::new(AtomicU64::new(1)),
                outstanding: Arc::new(AtomicUsize::new(0)),
                repaint: ctx.clone(),
            },
            queue: VecDeque::new(),
            active: None,
            owners: HashMap::new(),
        }
    }
    pub fn client(&self) -> Client {
        self.client.clone()
    }
    pub fn activate_owner(&mut self, owner: Owner) {
        if self.owners.insert(owner.viewport, owner.generation) != Some(owner.generation) {
            self.cancel_stale();
        }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cancel_owner(&mut self, owner: Owner) {
        if self.owners.get(&owner.viewport) == Some(&owner.generation) {
            self.owners.remove(&owner.viewport);
        }
        self.cancel_stale();
    }
    fn current(&self, envelope: &Envelope) -> bool {
        !envelope.cancelled.load(Ordering::Acquire)
            && self.owners.get(&envelope.owner.viewport) == Some(&envelope.owner.generation)
            && crate::ui_dialogs::owner_identity_live(&self.client.repaint, envelope.owner)
    }
    fn cancel_stale(&mut self) {
        let owners = &self.owners;
        let ctx = &self.client.repaint;
        self.queue.retain(|entry| {
            let keep = !entry.cancelled.load(Ordering::Acquire)
                && owners.get(&entry.owner.viewport) == Some(&entry.owner.generation)
                && crate::ui_dialogs::owner_identity_live(ctx, entry.owner);
            if !keep {
                let _ = entry.reply.try_send(Reply::Cancelled);
            }
            keep
        });
        if self.active.as_ref().is_some_and(|entry| {
            entry.cancelled.load(Ordering::Acquire)
                || self.owners.get(&entry.owner.viewport) != Some(&entry.owner.generation)
                || !crate::ui_dialogs::owner_identity_live(ctx, entry.owner)
        }) {
            if let Some(entry) = self.active.take() {
                let _ = entry.reply.try_send(Reply::Cancelled);
            }
        }
    }
    pub fn update(&mut self, ctx: &Context) {
        self.cancel_stale();
        for _ in 0..DRAIN_LIMIT {
            if self.queue.len() >= CAPACITY {
                break;
            }
            match self.incoming.try_recv() {
                Ok(entry) if self.current(&entry) => self.queue.push_back(entry),
                Ok(entry) => {
                    let _ = entry.reply.try_send(Reply::Cancelled);
                }
                Err(_) => break,
            }
        }
        if self.active.is_none() {
            while let Some(entry) = self.queue.pop_front() {
                if !self.current(&entry) {
                    let _ = entry.reply.try_send(Reply::Cancelled);
                    continue;
                }
                let Envelope {
                    token: _,
                    owner,
                    request,
                    options,
                    cancelled,
                    reply,
                    permit,
                } = entry;
                match Picker::with_options(request, options) {
                    Ok(mut picker) => {
                        if !picker.bind_owner(owner) {
                            let _ = reply.try_send(Reply::Cancelled);
                            continue;
                        }
                        self.active = Some(Active {
                            owner,
                            cancelled,
                            reply,
                            picker,
                            permit,
                        });
                        break;
                    }
                    Err(error) => {
                        let _ = reply.try_send(Reply::Failed(error));
                    }
                }
            }
        }
        if let Some(active) = self.active.as_mut() {
            if let PickerResult::Finished(selection) = active.picker.show(ctx) {
                let active = self.active.take().expect("active picker exists");
                let valid = !active.cancelled.load(Ordering::Acquire)
                    && self.owners.get(&active.owner.viewport) == Some(&active.owner.generation)
                    && crate::ui_dialogs::owner_identity_live(ctx, active.owner);
                let reply = if valid {
                    active.picker.remember_directory();
                    match selection {
                        Some(value) => Reply::Selected(value),
                        None => Reply::Cancelled,
                    }
                } else {
                    Reply::Cancelled
                };
                let _ = active.reply.try_send(reply);
                ctx.request_repaint();
            }
        }
        if self.active.is_some() || !self.queue.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        if let Some(entry) = self.active.take() {
            let _ = entry.reply.try_send(Reply::Cancelled);
        }
        for entry in self.queue.drain(..) {
            let _ = entry.reply.try_send(Reply::Cancelled);
        }
        while let Ok(entry) = self.incoming.try_recv() {
            let _ = entry.reply.try_send(Reply::Cancelled);
        }
    }
}


