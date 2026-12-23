// SPDX-License-Identifier: MPL-2.0

//! Signing, with the AWS-LC cli links statically: a release's
//! manifest (ECDSA P-256), a stamp (RSA PKCS #1 v1.5), both over
//! SHA-256 and in DER as openssl writes them, and a PE image for UEFI
//! Secure Boot, Authenticode, which `sbsign` did: a PKCS #7 SignedData over
//! the image's Authenticode hash, in the image's certificate table.
//!
//! Keys are PKCS #8 in PEM, as the ceremony writes them.

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, RSA_PKCS1_SHA256, RsaKeyPair},
};
use platform::pki::der::{NULL, oid, pem, seq, set, tlv};

/// ECDSA P-256 over SHA-256 of `message`, in DER, with the key in `pem`.
pub fn ecdsa(pem: &str, message: &[u8]) -> Result<Vec<u8>, String> {
    let der = platform::release::der(pem).ok_or("the key is malformed")?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &der)
        .map_err(|err| format!("the key isn't ECDSA P-256: {err}"))?;
    let signature = key
        .sign(&SystemRandom::new(), message)
        .map_err(|err| format!("signing: {err}"))?;
    Ok(signature.as_ref().to_vec())
}

/// RSA PKCS #1 v1.5 over SHA-256 of `message`, with the key in `pem`.
pub fn rsa(pem: &str, message: &[u8]) -> Result<Vec<u8>, String> {
    let der = platform::release::der(pem).ok_or("the key is malformed")?;
    let key = RsaKeyPair::from_pkcs8(&der).map_err(|err| format!("the key isn't RSA: {err}"))?;
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        message,
        &mut signature,
    )
    .map_err(|err| format!("signing: {err}"))?;
    Ok(signature)
}

/// `image`, an unsigned PE32+ file, signed for UEFI with the RSA key in
/// `key` whose certificate is `certificate`, both PEM.
pub fn authenticode(image: &[u8], certificate: &str, key: &str) -> Result<Vec<u8>, String> {
    let u32_at = |image: &[u8], at: usize| {
        image
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or("the boot image isn't a PE file")
    };
    let header = u32_at(image, 0x3c)?;
    let table = header + 24 + 144; // the certificate table's entry, PE32+
    if u32_at(image, table + 4)? != 0 {
        return Err("the boot image is signed already".to_owned());
    }

    // The signature goes on the end, eight-aligned; the padding is
    // hashed, as it comes before the certificates.
    let mut image = image.to_vec();
    image.resize(image.len().next_multiple_of(8), 0);
    let hash = platform::release::authenticode(&image, platform::attest::sha256)
        .ok_or("the boot image isn't a PE file")?;

    let der = platform::release::der(certificate).ok_or("the certificate is malformed")?;
    let parts = platform::release::certificate(&der).ok_or("the certificate is malformed")?;
    let sha256 = seq(&[&oid(&[2, 16, 840, 1, 101, 3, 4, 2, 1]), &NULL]);
    let indirect_data = oid(&[1, 3, 6, 1, 4, 1, 311, 2, 1, 4]);

    // SpcIndirectDataContent: the image's hash, as a PE image's.
    let obsolete: Vec<u8> = "<<<Obsolete>>>"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let file = tlv(0xa0, &tlv(0xa2, &tlv(0x80, &obsolete)));
    let image_data = seq(&[&[0x03, 0x01, 0x00], &file]);
    let pe_image = seq(&[&oid(&[1, 3, 6, 1, 4, 1, 311, 2, 1, 15]), &image_data]);
    let digest = seq(&[&sha256, &tlv(0x04, &hash)]);
    let content = [pe_image, digest].concat();
    let indirect = tlv(0x30, &content);

    // The signed attributes: what the content is, and its digest, which
    // is over the content's value alone.
    let mut attributes = [
        seq(&[&oid(&[1, 2, 840, 113549, 1, 9, 3]), &set(&[&indirect_data])]),
        seq(&[
            &oid(&[1, 2, 840, 113549, 1, 9, 4]),
            &set(&[&tlv(0x04, &platform::attest::sha256(&content))]),
        ]),
        // SpcSpOpusInfo, empty.
        seq(&[&oid(&[1, 3, 6, 1, 4, 1, 311, 2, 1, 12]), &set(&[&seq(&[])])]),
    ];
    // A SET OF is in order of its elements' encodings.
    attributes.sort();
    let attributes = attributes.concat();
    let signature = rsa(key, &tlv(0x31, &attributes))?;

    let signer = seq(&[
        &[0x02, 0x01, 0x01],
        &seq(&[parts.issuer, parts.serial]),
        &sha256,
        &tlv(0xa0, &attributes),
        &seq(&[&oid(&[1, 2, 840, 113549, 1, 1, 1]), &NULL]),
        &tlv(0x04, &signature),
    ]);
    let signed_data = seq(&[
        &[0x02, 0x01, 0x01],
        &set(&[&sha256]),
        &seq(&[&indirect_data, &tlv(0xa0, &indirect)]),
        &tlv(0xa0, &der),
        &set(&[&signer]),
    ]);
    let pkcs7 = seq(&[
        &oid(&[1, 2, 840, 113549, 1, 7, 2]),
        &tlv(0xa0, &signed_data),
    ]);

    // WIN_CERTIFICATE: its length, revision 2.0, PKCS #7, then the
    // SignedData, eight-aligned.
    let length = (8 + pkcs7.len()).next_multiple_of(8);
    let at = image.len();
    image.extend((length as u32).to_le_bytes());
    image.extend(0x0200u16.to_le_bytes());
    image.extend(0x0002u16.to_le_bytes());
    image.extend(&pkcs7);
    image.resize(at + length, 0);
    image[table..table + 4].copy_from_slice(&(at as u32).to_le_bytes());
    image[table + 4..table + 8].copy_from_slice(&(length as u32).to_le_bytes());
    Ok(image)
}

/// A client certificate for `name` with `permissions`, signed by the CA
/// whose certificate is `issuer` and key `issuer_key` (ECDSA P-256), and
/// its new key: both PEM. Built here, not by rcgen, which can't write the
/// permissions extension's OID, an arc too large for its u64s.
pub fn client_certificate(
    name: &str,
    permissions: &[&str],
    issuer: &str,
    issuer_key: &str,
) -> Result<(String, String), String> {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
        .map_err(|err| format!("making a key: {err}"))?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref())
        .map_err(|err| format!("reading the key: {err}"))?;
    let point = aws_lc_rs::signature::KeyPair::public_key(&key)
        .as_ref()
        .to_vec();

    let issuer_der =
        platform::release::der(issuer).ok_or("the issuer's certificate is malformed")?;
    let issuer_parts = platform::release::certificate(&issuer_der)
        .ok_or("the issuer's certificate is malformed")?;
    let mut serial = [0u8; 16];
    aws_lc_rs::rand::fill(&mut serial).map_err(|err| err.to_string())?;
    serial[0] = (serial[0] & 0x7f) | 0x01;
    let ecdsa_sha256 = seq(&[&oid(&[1, 2, 840, 10045, 4, 3, 2])]);
    let name_part =
        |arcs: &[u64], value: &str| set(&[&seq(&[&oid(arcs), &tlv(0x0c, value.as_bytes())])]);
    let subject = seq(&[
        &name_part(&[2, 5, 4, 10], "development"),
        &name_part(&[2, 5, 4, 3], name),
    ]);
    let key_info = platform::pki::key_info(&point);
    let extension = |arcs: &[u8], critical: bool, value: &[u8]| {
        let mut parts = vec![tlv(0x06, arcs)];
        if critical {
            parts.push(vec![0x01, 0x01, 0xff]);
        }
        parts.push(tlv(0x04, value));
        tlv(0x30, &parts.concat())
    };
    let named: Vec<Vec<u8>> = permissions
        .iter()
        .map(|permission| tlv(0x0c, permission.as_bytes()))
        .collect();
    let named: Vec<&[u8]> = named.iter().map(Vec::as_slice).collect();
    let extensions = seq(&[
        // basicConstraints: not a CA.
        &extension(&[0x55, 0x1d, 0x13], true, &seq(&[])),
        // keyUsage: digitalSignature.
        &extension(&[0x55, 0x1d, 0x0f], true, &[0x03, 0x02, 0x07, 0x80]),
        // extKeyUsage: clientAuth.
        &extension(
            &[0x55, 0x1d, 0x25],
            false,
            &seq(&[&oid(&[1, 3, 6, 1, 5, 5, 7, 3, 2])]),
        ),
        &extension(&platform::pki::PERMISSIONS_OID, false, &seq(&named)),
    ]);
    let tbs = seq(&[
        &tlv(0xa0, &[0x02, 0x01, 0x02]),
        &tlv(0x02, &serial),
        &ecdsa_sha256,
        issuer_parts.subject,
        // 1975 to 4096, as the ceremony's other certificates.
        &platform::pki::validity(),
        &subject,
        &key_info,
        &tlv(0xa3, &extensions),
    ]);
    let signature = ecdsa(issuer_key, &tbs)?;
    let certificate = platform::pki::signed(&tbs, &signature);
    Ok((
        pem("CERTIFICATE", &certificate),
        pem("PRIVATE KEY", pkcs8.as_ref()),
    ))
}

/// A PKCS #7 SignedData, as UEFI's authenticated variables take it: over
/// `message`, which it doesn't carry (detached), with no signed attributes,
/// so the signature is over the message itself, RSA PKCS #1 v1.5 over
/// SHA-256 with the key in `key`, whose certificate, `certificate`, it
/// carries. Just the SignedData, without the ContentInfo around it.
pub fn pkcs7_detached(message: &[u8], certificate: &str, key: &str) -> Result<Vec<u8>, String> {
    let der = platform::release::der(certificate).ok_or("the certificate is malformed")?;
    let parts = platform::release::certificate(&der).ok_or("the certificate is malformed")?;
    let sha256 = seq(&[&oid(&[2, 16, 840, 1, 101, 3, 4, 2, 1]), &NULL]);
    let signature = rsa(key, message)?;
    let signer = seq(&[
        &[0x02, 0x01, 0x01],
        &seq(&[parts.issuer, parts.serial]),
        &sha256,
        &seq(&[&oid(&[1, 2, 840, 113549, 1, 1, 1]), &NULL]),
        &tlv(0x04, &signature),
    ]);
    Ok(seq(&[
        &[0x02, 0x01, 0x01],
        &set(&[&sha256]),
        &seq(&[&oid(&[1, 2, 840, 113549, 1, 7, 1])]),
        &tlv(0xa0, &der),
        &set(&[&signer]),
    ]))
}

/// `signed_data`, a PKCS #7 SignedData, in its ContentInfo, as tools such
/// as openssl read it.
pub fn content_info(signed_data: &[u8]) -> Vec<u8> {
    seq(&[&oid(&[1, 2, 840, 113549, 1, 7, 2]), &tlv(0xa0, signed_data)])
}
