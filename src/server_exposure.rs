use std::net::SocketAddr;

#[derive(Clone, Copy)]
pub(crate) struct Permit {
    address: SocketAddr,
    service: &'static str,
}

#[derive(Default)]
pub(crate) struct Consent {
    target: Option<SocketAddr>,
    service: &'static str,
    confirmed: bool,
}

impl Consent {
    pub(crate) fn show(
        &mut self,
        ui: &mut eframe::egui::Ui,
        service: &'static str,
        address: &str,
        no_password: bool,
    ) {
        let target = address.trim().parse::<SocketAddr>().ok();
        if self.target != target || self.service != service {
            self.confirmed = false;
            self.target = target;
            self.service = service;
        }
        if let Some(address) = target.filter(|address| !address.ip().is_loopback()) {
            let message = if no_password {
                crate::tr_format!("msg.91d28a8abf8c1f3e", service = service, address = address)
            } else {
                crate::tr_format!("msg.512ea2bf2de994ed", service = service, address = address)
            };
            let response = ui.checkbox(&mut self.confirmed, message);
            
            let _ = response;
        }
    }
    pub(crate) fn permit(&self, address: SocketAddr) -> Option<Permit> {
        (self.confirmed && self.target == Some(address)).then_some(Permit {
            address,
            service: self.service,
        })
    }
}

pub(crate) fn require(
    service: &'static str,
    address: SocketAddr,
    permit: Option<Permit>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        address.ip().is_loopback()
            || permit.is_some_and(|p| p.address == address && p.service == service),
        crate::tr_format!("msg.5a9c76af55f57f79", service = service, address = address)
    );
    Ok(())
}


