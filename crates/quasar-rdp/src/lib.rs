pub mod rdp;
#[cfg(windows)]
pub mod rdp_camera;
pub mod rdp_clean_path;
pub mod rdp_cloud;
pub mod rdp_entra;
pub mod rdp_entra_dialog;
pub mod rdp_entra_worker;
pub mod rdp_file;
pub mod rdp_graphics_preset;
pub mod rdp_location;
pub mod rdp_rail;
pub mod rdp_relative_input;
#[cfg(windows)]
pub mod rdp_restricted_admin;
pub mod rdp_session_failure;
#[cfg(windows)]
pub mod rdp_shell_keys;
#[cfg(windows)]
pub mod rdp_smartcard;
pub mod rdp_touch_input;
#[cfg(windows)]
pub mod rdp_touch_win32;
pub mod rdp_trace;
pub mod rdp_transport;
pub mod rdp_usb;
pub mod rdp_vmconnect;

pub(crate) use quasar_base::{
    connection_error_log, connection_errors, enterprise_policy, env_labels, file_picker,
    file_picker_broker, i18n, network_proxy, remote_surface, saved_profile,
    saved_profile_manager, storage, tr_format, ui_dialogs, ui_widgets, vault_types,
};


pub fn register_rdp_cert_backend() {
    quasar_base::saved_profile::register_cert_backend(
        quasar_base::saved_profile::CertProtocol::Rdp,
        quasar_base::saved_profile::CertBackend {
            list: || {
                rdp_transport::list_trusted_certs().map(|list| {
                    list.into_iter()
                        .map(|cert| quasar_base::saved_profile::TrustedCertRecord {
                            key: cert.key,
                            endpoint: cert.endpoint,
                            route: cert.route,
                            fingerprint: cert.fingerprint,
                        })
                        .collect()
                })
            },
            revoke: rdp_transport::revoke_trusted_cert,
        },
    );
}
