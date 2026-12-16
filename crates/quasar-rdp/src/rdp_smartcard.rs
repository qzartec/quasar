
use crate::rdp_transport::RdpText;
use anyhow::{bail, Result};
use ironrdp_client::rdp::WindowsSmartCardCredentials;
use sha2::{Digest, Sha256};
use std::{ffi::c_void, mem::size_of, ptr::{self, NonNull}};
use windows_sys::{
    core::w,
    Win32::Security::Cryptography::{
        CertCloseStore, CertEnumCertificatesInStore, CertFreeCertificateContext,
        CertGetCertificateContextProperty, CertGetNameStringW, CertOpenStore,
        CertVerifyTimeValidity, NCryptFreeObject, NCryptGetProperty, NCryptOpenKey,
        NCryptOpenStorageProvider, CERT_CONTEXT, CERT_KEY_PROV_INFO_PROP_ID, CERT_NAME_UPN_TYPE,
        CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG,
        CERT_SYSTEM_STORE_CURRENT_USER, CRYPT_KEY_PROV_INFO, HCERTSTORE,
        MS_SMART_CARD_KEY_STORAGE_PROVIDER, NCRYPT_ALGORITHM_PROPERTY, NCRYPT_HANDLE,
        NCRYPT_READER_PROPERTY, NCRYPT_SILENT_FLAG,
    },
};
use zeroize::Zeroizing;

const CARD_PROVIDER: &str = "Microsoft Smart Card Key Storage Provider";
const MAX_PROPERTY_BYTES: usize = 16 * 1024;

struct Store(NonNull<c_void>);
impl Store {
    fn from_raw(handle: HCERTSTORE) -> Option<Self> {
        NonNull::new(handle).map(Self)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: only a successful CertOpenStore is wrapped and this store owns the handle.
        unsafe { CertCloseStore(self.0.as_ptr(), 0) };
    }
}

struct KeyHandle(NCRYPT_HANDLE);
impl Drop for KeyHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { NCryptFreeObject(self.0) };
        }
    }
}

pub(crate) fn resolve(
    upn: &str,
    fingerprint: &str,
    pin: Zeroizing<String>,
) -> Result<WindowsSmartCardCredentials> {
    let store = Store::from_raw(unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            0,
            0,
            CERT_SYSTEM_STORE_CURRENT_USER
                | CERT_STORE_READONLY_FLAG
                | CERT_STORE_OPEN_EXISTING_FLAG,
            w!("MY").cast(),
        )
    })
    .ok_or_else(|| {
        let os_err = std::io::Error::last_os_error();
        tracing::warn!(os_error = ?os_err, "RDP smart card CertOpenStore(MY) failed");
        RdpText("msg.2c7a88d4d5261d5f")
    })?;
    let mut context = ptr::null_mut();
    let mut selected = None;
    loop {
        context = unsafe { CertEnumCertificatesInStore(store.0.as_ptr(), context) };
        if context.is_null() {
            break;
        }
        let cert = unsafe { &*context };
        if cert.pbCertEncoded.is_null()
            || cert.pCertInfo.is_null()
            || cert.cbCertEncoded == 0
            || cert.cbCertEncoded > 64 * 1024
            || unsafe { CertVerifyTimeValidity(ptr::null(), cert.pCertInfo) } != 0
        {
            continue;
        }
        let der =
            unsafe { std::slice::from_raw_parts(cert.pbCertEncoded, cert.cbCertEncoded as usize) };
        if !fingerprint.is_empty()
            && !format!("{:x}", Sha256::digest(der)).eq_ignore_ascii_case(fingerprint)
        {
            continue;
        }
        let Some(username) = certificate_upn(context).filter(|name| name.eq_ignore_ascii_case(upn))
        else {
            continue;
        };
        let Some(container_name) = card_container(context) else {
            continue;
        };
        if selected.is_some() {
            unsafe { CertFreeCertificateContext(context) };
            bail!(RdpText("msg.455422441f61bb6f"));
        }
        selected = Some((username, der.to_vec(), container_name));
    }
    let Some((username, certificate, container_name)) = selected else {
        bail!(RdpText("msg.609a83a3eac13de8"));
    };
    let reader_name = match card_reader(&container_name) {
        CardReaderLookup::Ready(name) => name,
        CardReaderLookup::UnsupportedAlgorithm(algorithm) => {
            bail!(crate::tr_format!(
                "msg.56744ecab6fb69f4",
                algorithm = algorithm
            ));
        }
        CardReaderLookup::Unavailable => bail!(RdpText("msg.d96d418def350b8d")),
    };
    Ok(WindowsSmartCardCredentials {
        username,
        pin: pin.to_string(),
        certificate,
        private_key: None,
        reader_name,
        card_name: None,
        container_name: Some(container_name),
        csp_name: Some(CARD_PROVIDER.to_owned()),
    })
}



fn certificate_upn(context: *const CERT_CONTEXT) -> Option<String> {
    let count = unsafe {
        CertGetNameStringW(
            context,
            CERT_NAME_UPN_TYPE,
            0,
            ptr::null(),
            ptr::null_mut(),
            0,
        )
    };
    if !(2..=1024).contains(&count) {
        return None;
    }
    let mut units = vec![0u16; count as usize];
    let actual = unsafe {
        CertGetNameStringW(
            context,
            CERT_NAME_UPN_TYPE,
            0,
            ptr::null(),
            units.as_mut_ptr(),
            count,
        )
    };
    (actual == count)
        .then(|| String::from_utf16(&units[..(count - 1) as usize]).ok())
        .flatten()
}

fn card_container(context: *const CERT_CONTEXT) -> Option<String> {
    let mut length = 0;
    if unsafe {
        CertGetCertificateContextProperty(
            context,
            CERT_KEY_PROV_INFO_PROP_ID,
            ptr::null_mut(),
            &mut length,
        )
    } == 0
        || !(size_of::<CRYPT_KEY_PROV_INFO>()..=MAX_PROPERTY_BYTES).contains(&(length as usize))
    {
        return None;
    }
    let mut storage = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    let starts = storage.as_mut_ptr().cast::<u8>();
    if unsafe {
        CertGetCertificateContextProperty(
            context,
            CERT_KEY_PROV_INFO_PROP_ID,
            starts.cast(),
            &mut length,
        )
    } == 0
        || (length as usize) < size_of::<CRYPT_KEY_PROV_INFO>()
        || length as usize > storage.len() * size_of::<usize>()
    {
        return None;
    }
    let info = unsafe { &*starts.cast::<CRYPT_KEY_PROV_INFO>() };
    let data = unsafe { std::slice::from_raw_parts(starts, length as usize) };
    if info.dwProvType != 0
        || !packed_wide(data, info.pwszProvName)?.eq_ignore_ascii_case(CARD_PROVIDER)
    {
        return None;
    }
    packed_wide(data, info.pwszContainerName).filter(|name| !name.is_empty())
}

fn packed_wide(data: &[u8], value: *const u16) -> Option<String> {
    let offset = (value as usize).checked_sub(data.as_ptr() as usize)?;
    let bytes = data.get(offset..)?;
    read_wide(
        bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
    )
}

fn read_wide(units: impl Iterator<Item = u16>) -> Option<String> {
    let mut value = Vec::new();
    for unit in units {
        if unit == 0 {
            return String::from_utf16(&value).ok();
        }
        value.push(unit);
    }
    None
}

fn key_property(key: NCRYPT_HANDLE, name: *const u16) -> Option<String> {
    let mut length = 0;
    if unsafe {
        NCryptGetProperty(
            key,
            name,
            ptr::null_mut(),
            0,
            &mut length,
            NCRYPT_SILENT_FLAG,
        )
    } != 0
        || !(2..=MAX_PROPERTY_BYTES).contains(&(length as usize))
        || length % 2 != 0
    {
        return None;
    }
    let mut units = vec![0u16; length as usize / 2];
    let capacity = length;
    if unsafe {
        NCryptGetProperty(
            key,
            name,
            units.as_mut_ptr().cast(),
            capacity,
            &mut length,
            NCRYPT_SILENT_FLAG,
        )
    } != 0
        || length > capacity
        || length % 2 != 0
    {
        return None;
    }
    read_wide(units.into_iter().take(length as usize / 2))
}

#[derive(Debug, PartialEq, Eq)]
enum CardReaderLookup {
    Ready(String),
    UnsupportedAlgorithm(String),
    Unavailable,
}

fn classify_card_key_algorithm(
    algorithm: Option<&str>,
    reader: Option<String>,
) -> CardReaderLookup {
    match algorithm {
        Some(alg) if alg.eq_ignore_ascii_case("RSA") => match reader.filter(|r| !r.is_empty()) {
            Some(name) => CardReaderLookup::Ready(name),
            None => CardReaderLookup::Unavailable,
        },
        Some(alg) if !alg.trim().is_empty() => {
            CardReaderLookup::UnsupportedAlgorithm(alg.trim().to_owned())
        }
        _ => CardReaderLookup::Unavailable,
    }
}

fn card_reader(container: &str) -> CardReaderLookup {
    let mut provider = KeyHandle(0);
    let provider_status =
        unsafe { NCryptOpenStorageProvider(&mut provider.0, MS_SMART_CARD_KEY_STORAGE_PROVIDER, 0) };
    if provider_status != 0 {
        tracing::warn!(
            status = format_args!("0x{:08X}", provider_status as u32),
            "RDP smart card NCryptOpenStorageProvider failed"
        );
        return CardReaderLookup::Unavailable;
    }
    let container: Vec<_> = container.encode_utf16().chain([0]).collect();
    let mut key = KeyHandle(0);
    let key_status = unsafe {
        NCryptOpenKey(
            provider.0,
            &mut key.0,
            container.as_ptr(),
            0,
            NCRYPT_SILENT_FLAG,
        )
    };
    if key_status != 0 {
        tracing::warn!(
            status = format_args!("0x{:08X}", key_status as u32),
            "RDP smart card NCryptOpenKey failed"
        );
        return CardReaderLookup::Unavailable;
    }
    let algorithm = key_property(key.0, NCRYPT_ALGORITHM_PROPERTY);
    let reader = key_property(key.0, NCRYPT_READER_PROPERTY);
    classify_card_key_algorithm(algorithm.as_deref(), reader)
}


