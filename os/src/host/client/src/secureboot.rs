// SPDX-License-Identifier: MPL-2.0

//! Secure Boot's keys as firmware takes them: EFI signature lists, and
//! the signed `.auth` files a machine's firmware enrolls them from in setup
//! mode (UEFI 2.10, 8.2.2, `EFI_VARIABLE_AUTHENTICATION_2`).
//!
//! Each `.auth` file is a timestamp, a PKCS #7 SignedData over the
//! variable's name, vendor, attributes, that timestamp and its data, then
//! the data: one EFI signature list holding the certificate. `db` is
//! signed by KEK, `KEK` by PK, and `PK` by itself; enrolled in that order,
//! `PK` last, the firmware leaves setup mode and enforces signatures.

use crate::{ceremony::Ceremony, sign};

pub use platform::release::secureboot::{CERT_X509, OWNER, guid, list};

/// EFI_GLOBAL_VARIABLE: `PK` and `KEK`'s vendor.
pub const GLOBAL: [u8; 16] = guid("8be4df61-93ca-11d2-aa0d-00e098032b8c");
/// EFI_IMAGE_SECURITY_DATABASE: `db` and `dbx`'s vendor.
pub const SECURITY_DATABASE: [u8; 16] = guid("d719b2cb-3d3a-4596-a3bc-dad00e67656f");
/// The signature type for a SHA-256 hash.
pub const CERT_SHA256: [u8; 16] = guid("c1c41626-504c-4092-aca9-41f936934328");
/// EFI_CERT_TYPE_PKCS7_GUID: what a `.auth` file's certificate is.
const CERT_PKCS7: [u8; 16] = guid("4aafd29d-68df-49ee-8aa9-347d375665a7");

/// Non-volatile, boot service and runtime access; and time-based
/// authenticated writes, for the key databases.
pub const NV_BS_RT: u32 = 0x07;
pub const TIME_AUTHENTICATED: u32 = 0x20;

/// The `.auth` files that enroll `ceremony`'s keys, in the order to load
/// them: `db`, `KEK`, then `PK`, each its variable's name and the file.
pub fn auth(ceremony: &Ceremony) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let der = |name: &str| -> Result<Vec<u8>, String> {
        platform::release::der(&ceremony.read(name)?)
            .ok_or_else(|| format!("{name}'s certificate is malformed"))
    };
    let mut files = Vec::new();
    for (name, vendor, signer) in [
        ("db", SECURITY_DATABASE, "KEK"),
        ("KEK", GLOBAL, "PK"),
        ("PK", GLOBAL, "PK"),
    ] {
        let data = list(&CERT_X509, &[[&OWNER[..], &der(name)?].concat()]);
        let file = authenticated(
            name,
            vendor,
            &data,
            &ceremony.read(signer)?,
            &ceremony.private(signer)?,
        )?;
        files.push((name, file));
    }
    Ok(files)
}

/// `data` for the variable `name` of `vendor`, as an
/// `EFI_VARIABLE_AUTHENTICATION_2` the key in `key`, whose certificate is
/// `certificate`, signs.
fn authenticated(
    name: &str,
    vendor: [u8; 16],
    data: &[u8],
    certificate: &str,
    key: &str,
) -> Result<Vec<u8>, String> {
    // EFI_TIME, 2010-01-01: a fixed time, so the same keys make the same
    // files; firmware takes any for a first enrollment.
    authenticated_at(name, vendor, data, certificate, key, (2010, 1, 1, 0, 0, 0))
}

/// The authenticated write that changes the enrolled variable `variable`
/// (`db`, `dbx`, `KEK` or `PK`) to `data`, signed by the key its own needs
/// (`KEK` for db and dbx, `PK` for KEK and PK), at `when` (year, month,
/// day, hour, minute, second, UTC), later than the time of the write it
/// replaces, as firmware requires. It replaces the variable whole, as the
/// node predicts PCR 7 from: a dbx revocation is the whole new list. What
/// `boot.SecureBoot.v1.action` takes, in base64.
pub fn update(
    ceremony: &Ceremony,
    variable: &str,
    data: &[u8],
    when: (u16, u8, u8, u8, u8, u8),
) -> Result<Vec<u8>, String> {
    let (vendor, signer) = match variable {
        "db" | "dbx" => (SECURITY_DATABASE, "KEK"),
        "KEK" | "PK" => (GLOBAL, "PK"),
        _ => return Err(format!("{variable} isn't db, dbx, KEK or PK")),
    };
    authenticated_at(
        variable,
        vendor,
        data,
        &ceremony.read(signer)?,
        &ceremony.private(signer)?,
        when,
    )
}

/// [`authenticated`] at `when`.
fn authenticated_at(
    name: &str,
    vendor: [u8; 16],
    data: &[u8],
    certificate: &str,
    key: &str,
    when: (u16, u8, u8, u8, u8, u8),
) -> Result<Vec<u8>, String> {
    let (year, month, day, hour, minute, second) = when;
    let mut time = [0u8; 16];
    time[..2].copy_from_slice(&year.to_le_bytes());
    time[2..7].copy_from_slice(&[month, day, hour, minute, second]);
    let attributes = NV_BS_RT | TIME_AUTHENTICATED;
    let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let signed = [&name[..], &vendor, &attributes.to_le_bytes(), &time, data].concat();
    let pkcs7 = sign::pkcs7_detached(&signed, certificate, key)?;

    // WIN_CERTIFICATE_UEFI_GUID: its length, revision 2.0, type
    // EFI_CERT_TYPE_GUID, the PKCS #7 GUID, then the SignedData.
    let mut out = time.to_vec();
    out.extend(((24 + pkcs7.len()) as u32).to_le_bytes());
    out.extend(0x0200u16.to_le_bytes());
    out.extend(0x0ef1u16.to_le_bytes());
    out.extend(CERT_PKCS7);
    out.extend(pkcs7);
    out.extend(data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_are_in_uefi_byte_order() {
        // EFI_CERT_X509_GUID, as the firmware's lists start.
        assert_eq!(
            CERT_X509,
            [
                0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b,
                0xf0, 0x72
            ]
        );
    }
}

#[cfg(test)]
mod update {
    use super::*;

    /// An update is an authenticated write the node reads the contents of,
    /// signed by the key the variable's own needs.
    #[test]
    fn an_update_carries_the_new_contents() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-sb-update-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let data = list(&CERT_SHA256, &[[&OWNER[..], &[7u8; 32]].concat()]);
        let auth = update(&ceremony, "db", &data, (2026, 12, 15, 12, 0, 0)).unwrap();
        assert_eq!(
            platform::attest::authenticated_contents(&auth),
            Some(data.as_slice())
        );
        assert_eq!(&auth[..2], &2026u16.to_le_bytes());
        assert!(update(&ceremony, "MokList", &data, (2026, 1, 1, 0, 0, 0)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
