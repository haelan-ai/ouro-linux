// SPDX-License-Identifier: MPL-2.0

//! A test machine's UEFI variables with Secure Boot on under an
//! organization's keys: its firmware flash, as if the keys had been
//! enrolled in setup mode from `cli node install`'s `.auth` files, so a
//! QEMU machine boots enforcing from its first boot. What `virt-fw-vars --set-pk
//! --add-kek --add-db --sb` did, in Rust, byte for byte.
//!
//! EDK2 keeps its variables in a flash volume: a firmware volume header,
//! a variable store header, then each variable, an authenticated
//! variable's header, its name in UTF-16 and its data, four-aligned, the
//! erased flash after them all ones. Enrolling writes, into a blank store
//! from the firmware's build (`vars.fd`): `PK`, `KEK` and `db`, each an
//! EFI signature list of one X.509 certificate, owned by the organization;
//! a placeholder `dbx`, since firmware wants one, listing the SHA-256 of
//! nothing; and `SecureBootEnable` on and `CustomMode` off.

use host::secureboot::{
    CERT_SHA256, CERT_X509, GLOBAL, NV_BS_RT, OWNER, SECURITY_DATABASE, TIME_AUTHENTICATED, guid,
    list,
};

/// EDK2's `SecureBootEnable` and `CustomMode` vendors.
const SECURE_BOOT_ENABLE: [u8; 16] = guid("f0a30bc7-af08-4556-99c4-001009c93a44");
const CUSTOM_MODE: [u8; 16] = guid("c076ec0c-7028-4399-a072-71ee5c448b9f");
/// The placeholder `dbx` entry's owner, as virt-firmware writes it.
const PLACEHOLDER_OWNER: [u8; 16] = guid("a0baa8a3-041d-48a8-bc87-c36d121b5e3d");
/// EDK2's authenticated variable store.
const AUTHENTICATED_STORE: [u8; 16] = guid("aaf32c78-947b-439a-a180-2e144ec37792");

/// A variable: its name, vendor, attributes, timestamp and data.
type Variable = (&'static str, [u8; 16], u32, [u8; 16], Vec<u8>);

/// The blank store's firmware volume header is this long, and the
/// variable store header after it.
const STORE: usize = 0x48;
const STORE_HEADER: usize = 28;

/// `blank`, a firmware's empty variable store, with `pk`, `kek` and `db`,
/// X.509 certificates in DER, enrolled and Secure Boot on.
pub(crate) fn enroll(
    blank: &[u8],
    pk: &[u8],
    kek: &[u8],
    db: &[u8],
    entry: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    if blank.get(STORE..STORE + 16) != Some(&AUTHENTICATED_STORE[..]) {
        return Err("it isn't an EDK2 authenticated variable store".to_owned());
    }
    let size =
        u32::from_le_bytes(blank[STORE + 16..STORE + 20].try_into().expect("4 bytes")) as usize;
    let first = STORE + STORE_HEADER;
    if blank.get(first..first + 2) != Some(&[0xff, 0xff][..]) {
        return Err("the variable store isn't blank".to_owned());
    }

    let year = |year: u16| {
        let mut time = [0u8; 16];
        time[..2].copy_from_slice(&year.to_le_bytes());
        time[2] = 1; // January
        time[3] = 1; // the first
        time
    };
    let certificate = |der: &[u8]| list(&CERT_X509, &[[&OWNER[..], der].concat()]);
    let dbx = list(
        &CERT_SHA256,
        &[[&PLACEHOLDER_OWNER[..], &attest::sha256(b"")[..]].concat()],
    );
    let keys = NV_BS_RT | TIME_AUTHENTICATED;
    // In the order of their names, as virt-firmware writes them.
    let variables: [Variable; 6] = [
        ("CustomMode", CUSTOM_MODE, 0x03, [0; 16], vec![0]),
        ("KEK", GLOBAL, keys, year(1975), certificate(kek)),
        ("PK", GLOBAL, keys, year(2010), certificate(pk)),
        (
            "SecureBootEnable",
            SECURE_BOOT_ENABLE,
            0x03,
            [0; 16],
            vec![1],
        ),
        ("db", SECURITY_DATABASE, keys, year(1975), certificate(db)),
        ("dbx", SECURITY_DATABASE, keys, year(2010), dbx),
    ];

    let mut vars = blank.to_vec();
    let mut at = first;
    let extra = entry.map(|data| ("Boot7E57", GLOBAL, NV_BS_RT, [0; 16], data));
    for (name, vendor, attributes, time, data) in variables.into_iter().chain(extra) {
        let name: Vec<u8> = name
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut variable = Vec::new();
        variable.extend(0x55aau16.to_le_bytes()); // StartId
        variable.push(0x3f); // State: added
        variable.push(0);
        variable.extend(attributes.to_le_bytes());
        variable.extend(0u64.to_le_bytes()); // MonotonicCount
        variable.extend(time);
        variable.extend(0u32.to_le_bytes()); // PubKeyIndex
        variable.extend((name.len() as u32).to_le_bytes());
        variable.extend((data.len() as u32).to_le_bytes());
        variable.extend(vendor);
        variable.extend(name);
        variable.extend(data);
        at = at.next_multiple_of(4);
        if at + variable.len() > STORE + size {
            return Err("the variable store is too small".to_owned());
        }
        vars[at..at + variable.len()].copy_from_slice(&variable);
        at += variable.len();
    }
    Ok(vars)
}
