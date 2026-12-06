#![cfg_attr(doc, doc = include_str!("../README.md"))]
#![doc(html_logo_url = "https://cdnweb.devolutions.net/images/projects/devolutions/logos/devolutions-icon-shadow.svg")]

mod error;
mod message;
mod os_pipe;
mod platform;
mod proxy;
mod worker;

pub use self::proxy::DvcNamedPipeProxy;

#[cfg(windows)]
mod private;
#[cfg(windows)]
pub use private::{DirectDvcGrant, DirectDvcScope, DvcCarrier, LeasedDvcWrite, PrivateDvcControl};
