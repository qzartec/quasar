use std::ffi::OsString;
use std::io;

use nusb::MaybeFuture as _;

use crate::device::{OpenedDevice, identity};
use crate::manager::{DeviceKey, RedirectableDevice};
use crate::runtime_grants::UsbSelection;
use crate::{DEFAULT_LOCAL_CLASSES, LocalUsbDevice, RuntimeUsbControl};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Attachment {
    id: nusb::DeviceId,
    instance: OsString,
    bus: String,
    port: Vec<u8>,
    address: u8,
    vendor: u16,
    product: u16,
}

impl Attachment {
    fn from_info(info: &nusb::DeviceInfo) -> Self {
        #[cfg(windows)]
        let instance = info.instance_id().to_owned();
        #[cfg(target_os = "linux")]
        let instance = info.sysfs_path().as_os_str().to_owned();
        #[cfg(not(any(windows, target_os = "linux")))]
        let instance = OsString::from(format!("{}:{}", info.bus_id(), info.device_address()));
        Self {
            id: info.id(),
            instance,
            bus: info.bus_id().to_owned(),
            port: info.port_chain().to_vec(),
            address: info.device_address(),
            vendor: info.vendor_id(),
            product: info.product_id(),
        }
    }
}

/// A single Windows USB inventory row. The attachment authorization is opaque.
#[derive(Clone)]
pub struct RuntimeUsbDevice {
    selection: UsbSelection<DeviceKey>,
    attachment: Attachment,
    local: LocalUsbDevice,
}

impl RuntimeUsbDevice {
    pub fn local(&self) -> &LocalUsbDevice {
        &self.local
    }
}

fn eligible(info: &nusb::DeviceInfo) -> bool {
    #[cfg(windows)]
    let driver_ok = info
        .driver()
        .is_some_and(|driver| driver.eq_ignore_ascii_case("WinUSB"));
    #[cfg(not(windows))]
    let driver_ok = true;
    driver_ok
        && !DEFAULT_LOCAL_CLASSES.contains(&info.class())
        && !info
            .interfaces()
            .any(|iface| DEFAULT_LOCAL_CLASSES.contains(&iface.class()))
}

/// A caller must supply the current local OS permission before attempting any device open.
fn open_exact<T, K: Eq, O>(
    selected: &K,
    current: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
    policy: impl FnOnce() -> bool,
    open: impl FnOnce(T) -> Option<O>,
) -> Option<O> {
    let mut matches = current.into_iter().filter(|item| &key(item) == selected);
    let device = matches.next()?;
    if matches.next().is_some() || !policy() {
        return None;
    }
    open(device)
}

impl RuntimeUsbControl {
    /// Snapshot eligible local devices while the connection has a live removal watch.
    ///
    /// Run on a background worker. Enumeration never opens a device.
    pub fn local_inventory(&self) -> io::Result<Vec<RuntimeUsbDevice>> {
        let unavailable = || io::Error::new(io::ErrorKind::NotConnected, "USB inventory unavailable");
        let epoch = self.inventory_epoch().ok_or_else(unavailable)?;
        let devices = nusb::list_devices()
            .wait()?
            .filter(eligible)
            .map(|info| (DeviceKey::Nusb(info.id()), info))
            .collect::<Vec<_>>();
        let rows = self.inventory_rows(epoch, devices).ok_or_else(unavailable)?;

        Ok(rows
            .into_iter()
            .map(|(selection, info)| RuntimeUsbDevice {
                selection,
                attachment: Attachment::from_info(&info),
                local: LocalUsbDevice {
                    identity: identity(&info),
                    manufacturer: info.manufacturer_string().map(str::to_owned),
                    product: info.product_string().map(str::to_owned),
                    #[cfg(windows)]
                    driver: info.driver().map(str::to_owned),
                    #[cfg(not(windows))]
                    driver: None,
                },
            })
            .collect())
    }

    /// Revoke only this inventory row's attachment grant.
    pub fn revoke_local(&self, selected: &RuntimeUsbDevice) -> bool {
        self.revoke_selection(&selected.selection)
    }

    /// Attempt one explicit offer of the selected attachment on a background worker.
    ///
    /// Device open is allowed only under the existing Windows RemoteFX USB policy, with the
    /// device already bound to WinUSB. No drivers are detached, installed or substituted.
    pub fn offer_local(&self, selected: &RuntimeUsbDevice) -> bool {
        self.offer(&selected.selection, |claim| -> Option<Box<dyn RedirectableDevice>> {
            if claim.key() != &DeviceKey::Nusb(selected.attachment.id) {
                return None;
            }
            open_exact(
                &selected.attachment,
                nusb::list_devices().wait().ok()?.filter(eligible),
                Attachment::from_info,
                || {
                    #[cfg(windows)]
                    let permitted = crate::tsusb::permits_runtime_usb();
                    #[cfg(not(windows))]
                    let permitted = true;
                    permitted && claim.is_current()
                },
                |info| {
                    #[cfg(windows)]
                    let opened = OpenedDevice::open_without_driver_changes(
                        &info,
                        &identity(&info),
                        || claim.is_current(),
                    );
                    #[cfg(not(windows))]
                    let opened = OpenedDevice::open(&info, &identity(&info));
                    opened
                        .ok()
                        .map(|device| Box::new(device) as Box<dyn RedirectableDevice>)
                },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_current_snapshot_is_required_and_policy_denial_never_opens() {
        let selected = (12, 8);
        assert_eq!(
            open_exact(&selected, [(99, 8), (12, 9), (12, 8)], |row| *row, || true, Some),
            Some(selected)
        );
        let forbidden = |_| -> Option<()> { panic!("unapproved device was opened") };
        assert!(open_exact(&selected, [(12, 9)], |row| *row, || true, forbidden).is_none());
        assert!(open_exact(&selected, [(12, 8), (12, 8)], |row| *row, || true, forbidden).is_none());
        assert!(open_exact(&selected, [selected], |row| *row, || false, forbidden).is_none());
    }
}
