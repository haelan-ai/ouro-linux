// SPDX-License-Identifier: MPL-2.0

//! The client requests an authenticated change to the database of
//! permitted boot signers. The running image still pins the old signer
//! when it first sees a release from the new one. Both sides use the
//! exact same representation of the transition.

/// The owner's identifier in the organization's EFI signature lists.
pub const OWNER: [u8; 16] = guid("4e6f6465-0000-4000-8000-000000000001");
/// EFI_CERT_X509_GUID.
pub const CERT_X509: [u8; 16] = guid("a5c059a1-94e4-4aa7-87b5-ab155c2bf072");

/// A rotation keeps the current certificate first to preserve rollback.
/// Each certificate gets its own list because their lengths can differ.
pub fn rotation(current: &[u8], next: &[u8]) -> Vec<u8> {
    let entry = |der: &[u8]| list(&CERT_X509, &[[&OWNER[..], der].concat()]);
    [entry(current), entry(next)].concat()
}

/// An EFI signature list of `signatures`, each its owner and its data.
pub fn list(kind: &[u8; 16], signatures: &[Vec<u8>]) -> Vec<u8> {
    let size = signatures.first().map_or(0, Vec::len);
    let mut out = kind.to_vec();
    out.extend(((28 + size * signatures.len()) as u32).to_le_bytes());
    out.extend(0u32.to_le_bytes()); // SignatureHeaderSize
    out.extend((size as u32).to_le_bytes());
    for signature in signatures {
        out.extend(signature);
    }
    out
}

/// A GUID, from its text, in the mixed-endian bytes UEFI keeps.
pub const fn guid(text: &str) -> [u8; 16] {
    let text = text.as_bytes();
    let mut hex = [0u8; 16];
    let (mut n, mut i) = (0, 0);
    while i < text.len() {
        if text[i] != b'-' {
            let digit = match text[i] {
                b'0'..=b'9' => text[i] - b'0',
                b'a'..=b'f' => text[i] - b'a' + 10,
                _ => panic!("not a GUID"),
            };
            hex[n / 2] |= if n % 2 == 0 { digit << 4 } else { digit };
            n += 1;
        }
        i += 1;
    }
    [
        hex[3], hex[2], hex[1], hex[0], hex[5], hex[4], hex[7], hex[6], hex[8], hex[9], hex[10],
        hex[11], hex[12], hex[13], hex[14], hex[15],
    ]
}
