use std::{
    sync::{Arc, mpsc},
    thread,
};

pub(super) trait Backend: Send + Sync + 'static {
    type Device: Clone + Send + 'static;

    fn inventory(&self) -> Option<Vec<Self::Device>>;
    fn offer(&self, device: &Self::Device) -> bool;
    fn revoke(&self, device: &Self::Device) -> bool;
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Refresh,
    Offer(usize),
    Revoke,
}

enum Finished<D> {
    Inventory(Option<Vec<D>>),
    Offer(Option<D>),
    Revoke(bool),
}

pub(super) struct State<B: Backend> {
    authenticated: bool,
    raw_backend: Option<Arc<B>>,
    binding: Option<Arc<B>>,
    pending: Option<mpsc::Receiver<Finished<B::Device>>>,
    pub(super) rows: Option<Vec<B::Device>>,
    pub(super) offered: Option<B::Device>,
    pub(super) failed: bool,
}

impl<B: Backend> Default for State<B> {
    fn default() -> Self {
        Self {
            authenticated: false,
            raw_backend: None,
            binding: None,
            pending: None,
            rows: None,
            offered: None,
            failed: false,
        }
    }
}

impl<B: Backend> State<B> {
    pub(super) fn authenticated(&mut self) {
        self.authenticated = true;
        if self.binding.is_none() {
            self.binding = self.raw_backend.clone();
        }
    }

    pub(super) fn bind(&mut self, backend: Option<Arc<B>>) {
        let same_raw = match (&self.raw_backend, &backend) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if same_raw {
            if self.authenticated && self.binding.is_none() {
                self.binding = self.raw_backend.clone();
            }
            self.poll();
            return;
        }
        if self.raw_backend.is_some() {
            self.authenticated = false;
        }
        self.raw_backend = backend;
        self.binding = self
            .raw_backend
            .as_ref()
            .filter(|_| self.authenticated)
            .cloned();
        self.pending = None;
        self.rows = None;
        self.offered = None;
        self.failed = false;
    }

    pub(super) fn bound(&self) -> bool {
        self.binding.is_some()
    }

    pub(super) fn ready(&self) -> bool {
        self.bound() && self.pending.is_none()
    }

    pub(super) fn dispatch(&mut self, action: Action, repaint: impl FnOnce() + Send + 'static) {
        if !self.ready() {
            return;
        }
        let Some(backend) = self.binding.clone() else {
            return;
        };
        let device = match action {
            Action::Refresh if self.offered.is_none() => None,
            Action::Offer(index) if self.offered.is_none() => {
                let Some(device) = self.rows.as_ref().and_then(|rows| rows.get(index)) else {
                    return;
                };
                Some(device.clone())
            }
            Action::Revoke if self.offered.is_some() => self.offered.clone(),
            _ => return,
        };
        self.failed = false;
        let (send, receive) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("batat-rdp-usb".into())
            .spawn(move || {
                let result = match (action, device) {
                    (Action::Refresh, _) => Finished::Inventory(backend.inventory()),
                    (Action::Offer(_), Some(device)) => {
                        Finished::Offer(backend.offer(&device).then_some(device))
                    }
                    (Action::Revoke, Some(device)) => Finished::Revoke(backend.revoke(&device)),
                    _ => return,
                };
                let _ = send.send(result);
                repaint();
            });
        if worker.is_ok() {
            self.pending = Some(receive);
        } else {
            self.failed = true;
        }
    }

    fn poll(&mut self) {
        let Some(job) = &self.pending else {
            return;
        };
        match job.try_recv() {
            Ok(result) => self.finish(result),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.failed = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn finish(&mut self, result: Finished<B::Device>) {
        self.pending = None;
        match result {
            Finished::Inventory(rows) => {
                self.failed = rows.is_none();
                self.rows = rows;
            }
            Finished::Offer(device) => {
                self.failed = device.is_none();
                self.offered = device;
                if self.failed {
                    self.rows = None;
                }
            }
            Finished::Revoke(success) => {
                self.failed = !success;
                if success {
                    self.offered = None;
                    self.rows = None;
                }
            }
        }
    }
}


