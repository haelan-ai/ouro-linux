// SPDX-License-Identifier: MPL-2.0

use super::*;

/// A stand-in hash: enough to tell inputs apart.
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (n, byte) in bytes.iter().enumerate() {
        out[n % 32] = out[n % 32].wrapping_mul(31).wrapping_add(*byte);
    }
    out[0] ^= bytes.len() as u8;
    out
}

/// A cpio `newc` entry, as xtask writes them.
fn entry(name: &str, data: &[u8]) -> Vec<u8> {
    let fields = [
        1,
        0o100444,
        0,
        0,
        1,
        0,
        data.len(),
        0,
        0,
        0,
        0,
        name.len() + 1,
        0,
    ];
    let mut out = b"070701".to_vec();
    for field in fields {
        out.extend(format!("{field:08x}").bytes());
    }
    out.extend(name.bytes());
    out.push(0);
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

/// A PE32+ file for arm64 with one section holding an initramfs with an
/// anchors file of `anchors`, then the stamp place.
fn image(anchors: &[u8]) -> Vec<u8> {
    let mut archive = entry("init", b"a program");
    archive.extend(entry("etc/node/anchors", anchors));
    archive.extend(entry("TRAILER!!!", b""));
    archive.extend(stamp_place_built());

    let mut pe = vec![0u8; 0x200];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    pe[0x40..0x44].copy_from_slice(b"PE\0\0");
    pe[0x44..0x46].copy_from_slice(&0xaa64u16.to_le_bytes());
    pe[0x46..0x48].copy_from_slice(&1u16.to_le_bytes()); // sections
    pe[0x54..0x56].copy_from_slice(&240u16.to_le_bytes()); // optional header
    let optional = 0x58;
    pe[optional + 60..optional + 64].copy_from_slice(&0x200u32.to_le_bytes());
    let section = optional + 240;
    pe[section + 16..section + 20].copy_from_slice(&(archive.len() as u32).to_le_bytes());
    pe[section + 20..section + 24].copy_from_slice(&0x200u32.to_le_bytes());
    pe.extend(archive);
    pe
}

#[test]
fn the_anchors_are_found_by_their_archive_entry() {
    let generic = image(&[0; 64]);
    let place = anchors(&generic).unwrap();
    assert_eq!(place.len(), 64);
    assert!(generic[place].iter().all(|b| *b == 0));

    // The name alone, as a program holds it, is no entry.
    let mut named = generic.clone();
    named.extend(b"/etc/node/anchors\0");
    assert_eq!(anchors(&named), anchors(&generic));
}

#[test]
fn stamping_and_signing_keep_the_release_hash() {
    let generic = image(&[0; 64]);
    let release = hash(&generic, digest).unwrap();

    // Stamped: the anchors written in.
    let mut stamped = generic.clone();
    let place = anchors(&stamped).unwrap();
    stamped[place.start..place.start + 6].copy_from_slice(b"# node");
    assert_eq!(hash(&stamped, digest), Some(release));
    // And extensions added, in the stamp place.
    let place = stamp_place(&stamped).unwrap();
    let accepted = archive(&[("etc/plugins/agent", 0o100444, b"path=/x\n")]);
    stamped[place.start..place.start + accepted.len()].copy_from_slice(&accepted);
    assert_eq!(hash(&stamped, digest), Some(release));

    // Signed: a checksum, the certificate table's entry, and the
    // signature after the sections.
    let optional = 0x58;
    let unsigned = authenticode(&stamped, digest);
    stamped[optional + 64..optional + 68].copy_from_slice(&7u32.to_le_bytes());
    let at = stamped.len() as u32;
    stamped[optional + 144..optional + 148].copy_from_slice(&at.to_le_bytes());
    stamped[optional + 148..optional + 152].copy_from_slice(&100u32.to_le_bytes());
    stamped.extend([9; 100]);
    assert_eq!(hash(&stamped, digest), Some(release));
    // Authenticode covers the anchors, and not the signature either.
    assert_eq!(authenticode(&stamped, digest), unsigned);
    assert_ne!(
        authenticode(&stamped, digest),
        authenticode(&generic, digest)
    );

    // Anything else changed is another image.
    let mut tampered = generic.clone();
    let at = tampered
        .windows(9)
        .position(|window| window == b"a program")
        .unwrap();
    tampered[at] ^= 1;
    assert_ne!(hash(&tampered, digest), Some(release));
}

#[test]
fn a_manifest_round_trips_and_names_its_images() {
    let manifest = Manifest {
        release: "dev-0123".to_owned(),
        images: vec![
            Image {
                name: "boot".to_owned(),
                hash: [1; 32],
            },
            Image {
                name: "run".to_owned(),
                hash: [2; 32],
            },
        ],
        extensions: Vec::new(),
        files: Vec::new(),
    };
    let text = manifest.encode();
    assert_eq!(Manifest::decode(&text), Some(manifest.clone()));
    assert!(manifest.names(&[2; 32]));
    assert!(!manifest.names(&[3; 32]));
    assert_eq!(Manifest::decode("image boot sha256:00\n"), None);
}

#[test]
fn a_manifest_round_trips_its_extensions() {
    let manifest = Manifest {
        release: "dev-0123".to_owned(),
        images: vec![Image {
            name: "run".to_owned(),
            hash: [2; 32],
        }],
        extensions: vec![
            Extension {
                name: "cuda".to_owned(),
                hash: [4; 32],
            },
            Extension {
                name: "fixture".to_owned(),
                hash: [5; 32],
            },
        ],
        files: Vec::new(),
    };
    let text = manifest.encode();
    assert!(text.ends_with(&format!(
        "  - name: fixture\n    sha256: {}\n",
        hex(&[5; 32])
    )));
    assert_eq!(Manifest::decode(&text), Some(manifest.clone()));
    assert_eq!(manifest.extension("cuda").map(|e| e.hash), Some([4; 32]));
    assert_eq!(manifest.extension("gpu"), None);
}

#[test]
fn a_manifest_reads_its_keys_in_any_order_and_refuses_broken_ones() {
    let image = format!("image:\n  - name: run\n    sha256: {}\n", hex(&[2; 32]));
    let extension = format!(
        "extension:\n  - name: cuda\n    sha256: {}\n",
        hex(&[4; 32])
    );
    let start = "format: release manifest v1\nrelease: dev\n";
    let read = Manifest::decode(&format!("{start}{image}{extension}")).unwrap();
    assert_eq!(
        Manifest::decode(&format!("{start}{extension}{image}")),
        Some(read.clone())
    );
    assert_eq!(
        Manifest::decode(&format!("{start}{image}model:\n  - x\n{extension}")),
        Some(read)
    );
    assert_eq!(
        Manifest::decode(&format!(
            "{start}{image}extension:\n  - name: cuda\n    sha256: 00\n"
        )),
        None
    );
    // One reading only: a key given twice, at any depth, is refused.
    assert_eq!(Manifest::decode(&format!("{start}{image}{image}")), None);
    assert_eq!(
        Manifest::decode(&format!(
            "{start}image:\n  - name: run\n    name: other\n    sha256: {}\n",
            hex(&[2; 32])
        )),
        None
    );
    // No anchors, aliases or flow forms.
    for odd in [
        format!(
            "{start}image: &a\n  - name: run\n    sha256: {}\n",
            hex(&[2; 32])
        ),
        format!("{start}image: *a\n"),
        format!("{start}image: [{{name: run}}]\n"),
    ] {
        assert_eq!(Manifest::decode(&odd), None, "{odd}");
    }
    // What it is comes first, and is a release manifest's: a stamp, or a
    // config document, is no manifest.
    assert!(
        Manifest::read(&format!(
            "release: dev\nformat: release manifest v1\n{image}"
        ))
        .is_err()
    );
    assert!(Manifest::read(&format!("format: stamp v1\nrelease: dev\n{image}")).is_err());
    // The old line form is refused as not YAML.
    let old = format!(
        "# release manifest v1\nrelease dev\nimage run sha256:{}\n",
        hex(&[2; 32])
    );
    assert!(Manifest::read(&old).unwrap_err().contains("it is not YAML"));
}

fn release() -> layout::Release {
    layout::Release {
        name: "dev-0123".to_owned(),
        boot: b"MZ a boot image".repeat(100),
        extensions: vec![
            ("cuda".to_owned(), vec![7; 5000]),
            ("fixture".to_owned(), vec![8; 4096]),
        ],
        manifest: b"# release manifest v1\nrelease dev-0123\n".to_vec(),
        signature: vec![0x30, 0x45, 1, 2, 3],
        certificate: None,
        stamp: None,
    }
}

#[test]
fn a_release_layout_reads_back_as_written_and_the_same_each_time() {
    let release = release();
    let tar = release.write(digest);
    assert_eq!(tar.len() % 512, 0);
    assert_eq!(tar, release.write(digest));
    assert_eq!(layout::Release::read(&tar, digest), Ok(release));

    // With no extensions too.
    let bare = layout::Release {
        extensions: Vec::new(),
        ..self::release()
    };
    assert_eq!(layout::Release::read(&bare.write(digest), digest), Ok(bare));

    // The release key's certificate rides in the signature part, beside
    // the signature, and comes back as it went.
    let certificate = crate::pem("CERTIFICATE", b"a certificate's DER");
    let carried = layout::Release {
        certificate: Some(certificate.clone().into_bytes()),
        ..self::release()
    };
    let read = layout::Release::read(&carried.write(digest), digest).unwrap();
    assert_eq!(read, carried);
    assert_eq!(crate::der(&certificate).unwrap(), b"a certificate's DER");

    // Stamped: the stamp and its signature come back too.
    let stamped = layout::Release {
        certificate: Some(certificate.into_bytes()),
        stamp: Some(layout::Stamp {
            text: b"# stamp v1\nrelease dev-0123\n".to_vec(),
            signature: vec![0x30, 0x46, 9],
        }),
        ..self::release()
    };
    let tar = stamped.write(digest);
    assert_eq!(layout::Release::read(&tar, digest).as_ref(), Ok(&stamped));
    assert!(tar.windows(5).any(|w| w == b"stamp"));

    // Its signed parts alone: no boot image or extension bytes.
    let signed = layout::Release::read_signed(&tar, digest).unwrap();
    assert_eq!(signed.stamp, stamped.stamp);
    assert_eq!(signed.manifest, stamped.manifest);
    assert!(signed.boot.is_empty());
    assert_eq!(signed.extensions.len(), 2);
    assert!(signed.extensions.iter().all(|(_, bytes)| bytes.is_empty()));
}

#[test]
fn a_release_layout_refuses_a_changed_blob() {
    let release = release();
    let mut tar = release.write(digest);
    // The cuda extension's bytes are the only run of sevens.
    let at = tar
        .windows(5000)
        .position(|w| w.iter().all(|&b| b == 7))
        .unwrap();
    tar[at + 100] = 6;
    let refused = layout::Release::read(&tar, digest).unwrap_err();
    assert!(refused.contains("doesn't come to its digest"), "{refused}");
}

/// A ustar header for a regular file at `path`, with its checksum.
fn tar_header(path: &str, size: usize) -> Vec<u8> {
    let mut block = vec![0u8; 512];
    block[..path.len()].copy_from_slice(path.as_bytes());
    block[100..108].copy_from_slice(b"0000644\0");
    block[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    block[148..156].copy_from_slice(b"        ");
    block[156] = b'0';
    block[257..263].copy_from_slice(b"ustar\0");
    let sum: u32 = block.iter().map(|&b| b as u32).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    block
}

#[test]
fn a_release_layout_refuses_paths_out_of_it_and_links() {
    let release = release();
    let tar = release.write(digest);
    for (path, kind, refusal) in [
        ("../x", b'0', "outside the layout"),
        ("blobs/../../x", b'0', "outside the layout"),
        ("/etc/x", b'0', "outside the layout"),
        ("notes", b'0', "no place for"),
        ("blobs/sha256/link", b'2', "isn't a file or a directory"),
    ] {
        let mut header = tar_header(path, 0);
        header[156] = kind;
        header[148..156].copy_from_slice(b"        ");
        let sum: u32 = header.iter().map(|&b| b as u32).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut hostile = header;
        hostile.extend(&tar);
        let refused = layout::Release::read(&hostile, digest).unwrap_err();
        assert!(refused.contains(refusal), "{path}: {refused}");
    }
}

#[test]
fn json_round_trips_strings_with_quotes_and_backslashes() {
    use crate::json::{Value, parse};
    let value = Value::object([
        (
            "name",
            Value::string("a \"quoted\" \\ path\n\twith\u{1} control"),
        ),
        ("size", Value::Number(18_446_744_073_709_551_615)),
        (
            "list",
            Value::Array(vec![Value::string("é ✓"), Value::Object(Vec::new())]),
        ),
    ]);
    let text = value.encode();
    assert_eq!(parse(&text), Some(value));
    assert_eq!(
        parse(r#"{"a":"\ud83d\ude00\/"}"#),
        Some(Value::object([("a", Value::string("\u{1f600}/"))]))
    );
    for bad in [
        r#"{"a":1,}"#,
        r#"{"a":01}"#,
        r#""\x""#,
        "[1] 2",
        "-1",
        "1.5",
        "true",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
}

#[test]
fn a_stamp_round_trips_and_no_other_form_reads() {
    let stamp = Stamp {
        release: "dev-0123".to_owned(),
        image: Image {
            name: "boot".to_owned(),
            hash: [1; 32],
        },
        authenticode: [2; 32],
        extensions: Vec::new(),
        files: Vec::new(),
    };
    assert_eq!(Stamp::decode(&stamp.encode()), Some(stamp.clone()));
    // One form only: the old line form, and an older magic, read as no
    // stamp; and a manifest is no stamp.
    let old = format!(
        "# stamp v1\nrelease dev-0123\nimage boot sha256:{}\nauthenticode sha256:{}\n",
        hex(&[1; 32]),
        hex(&[2; 32])
    );
    assert_eq!(Stamp::decode(&old), None);
    let manifest = stamp
        .encode()
        .replacen("format: stamp v1", "format: release manifest v1", 1);
    assert_eq!(Stamp::decode(&manifest), None);
    // A key a later release adds is passed over; a critical one it
    // doesn't understand is refused, by name.
    assert_eq!(
        Stamp::decode(&format!("{}board: jetson\n", stamp.encode())),
        Some(stamp.clone())
    );
    assert!(
        Stamp::read(&format!("{}critical:\n  board: jetson\n", stamp.encode()))
            .unwrap_err()
            .contains("critical board")
    );

    // With the extensions an organization added.
    let accepted = Stamp {
        extensions: vec![Extension {
            name: "agent".to_owned(),
            hash: [3; 32],
        }],
        files: vec![File {
            path: "/extensions/agent/bin/agent".to_owned(),
            hash: [4; 32],
        }],
        ..stamp
    };
    let text = accepted.encode();
    assert!(text.ends_with(&format!(
        "extension:\n  - name: agent\n    sha256: {}\nfile:\n  - path: /extensions/agent/bin/agent\n    sha256: {}\n",
        "03".repeat(32),
        "04".repeat(32)
    )), "{text}");
    assert_eq!(Stamp::decode(&text), Some(accepted));
    assert_eq!(Stamp::decode(&format!("{text}model x\n")), None);
}

#[test]
fn the_stamp_place_is_found_by_its_marker_and_left_out_of_the_release_hash() {
    let built = stamp_place_built();
    let mut image = b"kernel text ".to_vec();
    image.extend(entry("init", b"init"));
    image.extend(entry("TRAILER!!!", b""));
    let marker = image.len();
    image.extend(&built);
    image.extend(b" more kernel");
    let place = stamp_place(&image).unwrap();
    assert_eq!(place.len(), STAMP_PLACE_SIZE);
    assert_eq!(place.end, marker + built.len());
    assert!(unstamped(&image[place.clone()]));

    // A stamp's archive, written over it, leaves the place where it was.
    let mut stamped = image.clone();
    let written = archive(&[("etc/plugins/agent", 0o100444, b"path=/x\n")]);
    stamped[place.start..place.start + written.len()].copy_from_slice(&written);
    assert_eq!(stamp_place(&stamped), Some(place.clone()));
    assert!(!unstamped(&stamped[place.clone()]));
    assert_eq!(
        file(&stamped, "etc/plugins/agent").map(|at| &stamped[at]),
        Some(&b"path=/x\n"[..])
    );
    // No marker, or one counting past the image's end, is no place.
    assert_eq!(stamp_place(&image[..marker]), None);
    assert_eq!(stamp_place(&image[..place.end - 1]), None);
}

#[test]
fn pem_decodes_to_der() {
    let pem = "-----BEGIN CERTIFICATE-----\nAAEC/w==\n-----END CERTIFICATE-----\n";
    assert_eq!(der(pem), Some(vec![0, 1, 2, 255]));
}

#[test]
fn files_are_found_by_name_and_by_prefix() {
    let mut archive = entry("etc/board", b"partition:\n  boot: 256MiB\n");
    archive.extend(entry("etc/extensions", b""));
    archive.extend(entry("etc/extensions/cuda", b"hash: ab\nsize: 8192\n"));
    archive.extend(entry("etc/extensions/fixture", b"hash: cd\nsize: 4096\n"));
    // A name a program holds, with no entry before it.
    archive.extend(b"etc/extensions/stranger\0");
    archive.extend(entry("TRAILER!!!", b""));

    let board = file(&archive, "etc/board").unwrap();
    assert_eq!(&archive[board], b"partition:\n  boot: 256MiB\n");
    assert_eq!(file(&archive, "etc/boar"), None);

    let pins: Vec<(String, Vec<u8>)> = files(&archive, "etc/extensions/")
        .into_iter()
        .map(|(name, data)| (name, archive[data].to_vec()))
        .collect();
    assert_eq!(
        pins,
        [
            (
                "etc/extensions/cuda".to_owned(),
                b"hash: ab\nsize: 8192\n".to_vec()
            ),
            (
                "etc/extensions/fixture".to_owned(),
                b"hash: cd\nsize: 4096\n".to_vec()
            ),
        ]
    );

    // Held twice, a file is no one file.
    let mut twice = archive.clone();
    twice.extend(entry("etc/board", b"partition:\n  boot: 512MiB\n"));
    assert_eq!(file(&twice, "etc/board"), None);
    assert!(files(&twice, "etc/board").is_empty());
    assert_eq!(entries(&twice, "etc/board").len(), 2);
}

#[test]
fn an_images_pins_are_read_and_a_bad_one_refused() {
    let pin = |hash: &str| format!("hash: {hash}\nsize: 8192\n");
    let mut archive = entry("etc/extensions", b"");
    archive.extend(entry(
        "etc/extensions/cuda",
        pin(&"ab".repeat(32)).as_bytes(),
    ));
    archive.extend(entry("TRAILER!!!", b""));
    assert_eq!(
        pins(&archive),
        Ok(vec![Pin {
            name: "cuda".to_owned(),
            hash: [0xab; 32],
            size: 8192,
            offset: 0,
        }])
    );
    for bad in [
        pin("ab"),
        pin(&"ab".repeat(32)) + "salt: 00\n",
        "size: 1\n".to_owned(),
        pin(&"ab".repeat(32)) + "offset: 4096\n",
        pin(&"ab".repeat(32)) + "offset: 0\noffset: 0\n",
    ] {
        let mut archive = entry("etc/extensions/cuda", bad.as_bytes());
        archive.extend(entry("TRAILER!!!", b""));
        assert!(pins(&archive).is_err(), "{bad:?}");
    }
}

#[test]
fn a_pin_takes_its_image_a_superblock_and_each_level_of_its_tree() {
    let pin = |size| Pin {
        name: "cuda".to_owned(),
        hash: [0; 32],
        size,
        offset: 0,
    };
    // Two blocks: one level of one block.
    assert_eq!(pin(8192).length(), (2 + 1 + 1) * 4096);
    // A partial block counts whole.
    assert_eq!(pin(5000).length(), (2 + 1 + 1) * 4096);
    // 128 blocks still fit one hash block; 129 take two, and a top.
    assert_eq!(pin(128 * 4096).length(), (128 + 1 + 1) * 4096);
    assert_eq!(pin(129 * 4096).length(), (129 + 1 + 2 + 1) * 4096);
}

#[test]
fn several_extensions_share_a_half_where_they_dont_overlap() {
    let pin = |hash: &str, size: u64, offset: u64| {
        format!("hash: {hash}\nsize: {size}\noffset: {offset}\n")
    };
    let archive = |second: u64| {
        let mut archive = entry("etc/extensions", b"");
        archive.extend(entry(
            "etc/extensions/cuda",
            pin(&"ab".repeat(32), 3 << 20, 0).as_bytes(),
        ));
        archive.extend(entry(
            "etc/extensions/runtime",
            pin(&"cd".repeat(32), 8192, second).as_bytes(),
        ));
        archive.extend(entry("TRAILER!!!", b""));
        archive
    };
    // cuda's 3 MiB and its tree reach past 3 MiB, so 4 MiB is clear and
    // 3 MiB isn't.
    let pins = pins(&archive(4 << 20)).unwrap();
    assert_eq!(
        pins.iter()
            .map(|pin| (pin.name.as_str(), pin.offset))
            .collect::<Vec<_>>(),
        [("cuda", 0), ("runtime", 4 << 20)]
    );
    let err = super::pins(&archive(3 << 20)).unwrap_err();
    assert!(err.contains("cuda and runtime"), "{err}");
}

#[test]
fn a_manifest_names_each_program() {
    let file = |path: &str, byte: u8| File {
        path: path.to_owned(),
        hash: [byte; 32],
    };
    let manifest = Manifest {
        release: "dev-0123".to_owned(),
        images: vec![Image {
            name: "run".to_owned(),
            hash: [2; 32],
        }],
        extensions: vec![Extension {
            name: "cuda".to_owned(),
            hash: [4; 32],
        }],
        files: vec![
            file("/bin/state", 7),
            file("/extensions/cuda/bin/gpu", 8),
            file("/bin/api", 6),
        ],
    };
    let text = manifest.encode();
    // Sorted by path, after every image and extension.
    assert!(text.ends_with(&format!(
        "file:\n  - path: /bin/api\n    sha256: {}\n  - path: /bin/state\n    sha256: {}\n  - path: /extensions/cuda/bin/gpu\n    sha256: {}\n",
        hex(&[6; 32]),
        hex(&[7; 32]),
        hex(&[8; 32])
    )), "{text}");
    let decoded = Manifest::decode(&text).unwrap();
    assert_eq!(decoded.file("/bin/state").map(|f| f.hash), Some([7; 32]));
    assert_eq!(decoded.file("/bin/other"), None);
    // A relative path, or a hash that isn't one, is refused.
    for bad in [
        format!("  - path: bin/x\n    sha256: {}\n", hex(&[1; 32])),
        "  - path: /bin/x\n    sha256: 01\n".to_owned(),
    ] {
        assert_eq!(Manifest::decode(&format!("{text}{bad}")), None, "{bad}");
    }
}

fn packed() -> layout::Extension {
    layout::Extension {
        name: "agent".to_owned(),
        extension: vec![9; 8192],
        manifest: b"# extension manifest v1\n".to_vec(),
        signature: Vec::new(),
        certificate: None,
        declarations: vec![
            (
                "agent".to_owned(),
                b"path=/extensions/agent/bin/agent\n".to_vec(),
            ),
            (
                "watch".to_owned(),
                b"path=/extensions/agent/bin/watch\n".to_vec(),
            ),
        ],
    }
}

#[test]
fn a_signed_extension_reads_back_with_its_signature_before_its_declarations() {
    let signed = layout::Extension {
        signature: vec![0x30, 3, 2, 1, 7],
        certificate: Some(
            b"-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n".to_vec(),
        ),
        ..packed()
    };
    let tar = signed.write(digest);
    assert_eq!(layout::Extension::read(&tar, digest), Ok(signed.clone()));
    // Signed or not, it carries the same extension, so the same root hash.
    let unsigned = layout::Extension::read(&packed().write(digest), digest).unwrap();
    assert_eq!(unsigned.extension, signed.extension);
    assert!(unsigned.signature.is_empty());
}

#[test]
fn a_packed_extension_reads_back_as_written_and_isnt_a_release() {
    let packed = packed();
    let tar = packed.write(digest);
    assert_eq!(tar, packed.write(digest));
    assert_eq!(layout::Extension::read(&tar, digest), Ok(packed));
    let refused = layout::Release::read(&tar, digest).unwrap_err();
    assert!(
        refused.contains("not a application/vnd.node.release.v1"),
        "{refused}"
    );
    let refused = layout::Extension::read(&release().write(digest), digest).unwrap_err();
    assert!(
        refused.contains("not a application/vnd.node.extension.artifact.v1"),
        "{refused}"
    );
}

#[test]
fn a_packed_extension_declares_each_plugin_once_or_none() {
    let mut none = packed();
    none.declarations.clear();
    assert_eq!(
        layout::Extension::read(&none.write(digest), digest),
        Ok(none)
    );
    let mut twice = packed();
    twice.declarations[1].0 = "agent".to_owned();
    let refused = layout::Extension::read(&twice.write(digest), digest).unwrap_err();
    assert!(refused.contains("the plugin agent twice"), "{refused}");
    let mut misnamed = packed();
    misnamed.name = "a b".to_owned();
    assert!(layout::Extension::read(&misnamed.write(digest), digest).is_err());
}

#[test]
fn an_extension_manifest_reads_back_and_keeps_its_files_in_it() {
    let manifest = extension::Manifest {
        extension: Extension {
            name: "agent".to_owned(),
            hash: [0xab; 32],
        },
        size: 12288,
        files: vec![
            File {
                path: "/extensions/agent/plugins/agent".to_owned(),
                hash: [2; 32],
            },
            File {
                path: "/extensions/agent/bin/agent".to_owned(),
                hash: [1; 32],
            },
        ],
    };
    let text = manifest.encode();
    let start = format!(
        "format: extension manifest v1\nextension:\n  name: agent\n  sha256: {}\n  size: 12288\n",
        "ab".repeat(32)
    );
    assert!(
        text.starts_with(&format!(
            "{start}file:\n  - path: /extensions/agent/bin/agent\n"
        )),
        "{text}"
    );
    let mut sorted = manifest.clone();
    sorted.files.sort();
    assert_eq!(extension::Manifest::decode(&text), Some(sorted));

    let file = |path: &str| format!("  - path: {path}\n    sha256: {}\n", "01".repeat(32));
    for bad in [
        file("/extensions/other/bin/x"),
        file("/bin/x"),
        file("/extensions/agent/../x"),
        file("/extensions/agent/bin/x") + &file("/extensions/agent/bin/x"),
    ] {
        assert_eq!(
            extension::Manifest::decode(&format!("{start}file:\n{bad}")),
            None,
            "{bad}"
        );
    }
    // A key it doesn't know is passed over; a critical one is refused.
    assert!(extension::Manifest::decode(&format!("{start}model: x\n")).is_some());
    assert_eq!(
        extension::Manifest::decode(&format!("{start}critical:\n  model: x\n")),
        None
    );
    assert_eq!(
        extension::Manifest::decode(&start.replace("size: 12288", "size: 0")),
        None
    );
    // The old line form is no manifest.
    let old = format!(
        "# extension manifest v1\nextension agent sha256:{} size=12288\n",
        "ab".repeat(32)
    );
    assert_eq!(extension::Manifest::decode(&old), None);
}

#[test]
fn a_manifest_passes_over_keys_it_doesnt_know_unless_critical() {
    let known = "format: release manifest v1\nrelease: next\nimage:\n  - name: boot\n    sha256: "
        .to_owned()
        + &"ab".repeat(32)
        + "\n";
    let manifest = Manifest::read(&known).unwrap();
    // A key a later release adds, which this node doesn't know: passed
    // over, so the release still installs here.
    let later = known.clone() + "board: jetson\n";
    assert_eq!(Manifest::read(&later), Ok(manifest.clone()));
    // Marked critical, it must be understood: refused, by name.
    let critical = known.clone() + "critical:\n  board: jetson\n";
    assert_eq!(
        Manifest::read(&critical),
        Err("the manifest is malformed: it has a critical board, which this node doesn't understand".to_owned())
    );
    // A critical that isn't a map is refused too; an empty one asks nothing.
    assert!(Manifest::read(&(known.clone() + "critical: board\n")).is_err());
    // A known key that isn't whole is still malformed.
    assert!(Manifest::read(&known.replace(&"ab".repeat(32), "zz")).is_err());
}

/// A program's path is any text: a space, a percent sign, a tab, a
/// newline, a colon and a space, a hash and non-ASCII read back as written
/// in a manifest; a relative path is refused.
#[test]
fn a_manifest_holds_any_path() {
    for path in [
        "/extensions/docs/Docs/First node.md",
        "/share/100%.md",
        "/a\tb\nc",
        "/a\u{a0}b",
        "/é: #x",
        "/- dash",
    ] {
        let manifest = Manifest {
            release: "dev".to_owned(),
            images: Vec::new(),
            extensions: Vec::new(),
            files: vec![File {
                path: path.to_owned(),
                hash: [7; 32],
            }],
        };
        assert_eq!(Manifest::read(&manifest.encode()), Ok(manifest), "{path}");
    }
    assert_eq!(File::new("relative", &"07".repeat(32)), None);
}

/// A slot's marker reads back as written; a key it doesn't know, which a
/// newer release may write, is passed over; the old form is refused.
#[test]
fn a_slot_marker_reads_back_and_passes_over_what_it_doesnt_know() {
    let marker = crate::Marker {
        release: "ouro-boot-v1: #2".to_owned(),
        image: format!("sha256:{}", "ab".repeat(32)),
        measurement: format!("sha256:{}", "cd".repeat(32)),
        transfer: "01".repeat(16),
        trial: Some("previous-boot/request".to_owned()),
    };
    assert_eq!(crate::Marker::decode(&marker.encode()), Ok(marker.clone()));
    let staged = crate::Marker {
        trial: None,
        ..marker.clone()
    };
    assert_eq!(crate::Marker::decode(&staged.encode()), Ok(staged));
    for invalid in [
        format!("{}transfer: {}\n", marker.encode(), marker.transfer),
        marker.encode().replace("measurement:", "other:"),
        marker.encode().replace(&marker.measurement, "sha256:00"),
        marker.encode().replace("transfer:", "other:"),
        marker.encode().replace(&marker.transfer, &"00".repeat(16)),
        marker.encode().replace(&marker.transfer, &"AB".repeat(16)),
    ] {
        assert!(crate::Marker::decode(&invalid).is_err(), "{invalid}");
    }
    let newer = format!("{}slot: B\n", marker.encode());
    assert_eq!(crate::Marker::decode(&newer), Ok(marker));
    let old = crate::Marker::decode("release=v1\nimage=sha256:00\n").unwrap_err();
    assert!(
        old.contains("it is not YAML") || old.contains("has no image"),
        "{old}"
    );
    assert!(crate::Marker::decode("release: v1\n").is_err());
}

/// A slot's release file reads back as written; a key it doesn't know,
/// which another release may write, is passed over; the old key=value form
/// is refused, saying it isn't YAML; a field that isn't hex says so.
#[test]
fn a_slots_release_file_reads_back_and_passes_over_what_it_doesnt_know() {
    let shown = crate::Shown {
        stamp: b"# stamp v1\nrelease r\n".to_vec(),
        stamp_signature: vec![1, 2, 3],
        manifest: b"# release manifest v1\n".to_vec(),
        signature: vec![4, 5],
        certificate: Some("-----BEGIN CERTIFICATE-----\n".to_owned()),
    };
    assert_eq!(crate::Shown::decode(&shown.encode()), Ok(shown.clone()));
    let newer = format!("{}slot: B\n", shown.encode());
    assert_eq!(crate::Shown::decode(&newer), Ok(shown.clone()));
    let old: String = shown
        .fields()
        .into_iter()
        .map(|(name, value)| format!("{name}={value}\n"))
        .collect();
    assert!(
        crate::Shown::decode(&old)
            .unwrap_err()
            .contains("it is not YAML")
    );
    let bad = shown
        .encode()
        .replacen("signature: 0405", "signature: zz", 1);
    assert!(
        crate::Shown::decode(&bad)
            .unwrap_err()
            .contains("signature")
    );
}
