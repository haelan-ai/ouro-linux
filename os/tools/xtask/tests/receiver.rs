// SPDX-License-Identifier: MPL-2.0

//! Exercise the node receiver without linking the Linux startup code.

#[path = "../../../src/state/service/src/release/incoming.rs"]
mod incoming;

/// Exercise the actual lengths and part order of a stamped release.
/// The independent stream test checks chunk framing and short writes.
#[test]
#[ignore = "requires a stamped local release"]
fn stamped_release() -> Result<(), String> {
    use std::{env, fs, path::Path};

    let path = env::var_os("STAGING_RELEASE").ok_or("set STAGING_RELEASE")?;
    let release = host::upgrade::read(Path::new(&path))?;
    let stamp = release.stamp.as_ref().ok_or("missing stamp")?;
    let root = env::temp_dir().join(format!("stage-release-{}", std::process::id()));
    let upload = store::upload::Incoming::begin(&root)?;
    let dir = upload.dir();
    let mut transfer = incoming::Incoming::begin(
        dir,
        store::server::Release {
            size: release.boot.len() as u64,
            manifest: &release.manifest,
            signature: &release.signature,
            certificate: release.certificate.as_deref(),
            stamp: Some((&stamp.text, &stamp.signature)),
        },
    )?;
    transfer.write(&release.boot)?;
    let mut total = 0;
    for (name, data) in &release.extensions {
        assert!(!name.is_empty() && !name.contains('/'));
        let length = data.len() as u64;
        transfer.extension(name, length)?;
        // Sparse lengths keep the rehearsal independent of disk throughput.
        fs::OpenOptions::new()
            .write(true)
            .open(dir.join(format!(".incoming-{name}")))
            .and_then(|file| file.set_len(length))
            .map_err(|why| why.to_string())?;
        total += length;
        println!("{name} uses {length} bytes");
    }
    transfer.finish()?;
    for (name, data) in &release.extensions {
        let file = fs::metadata(dir.join(format!("{name}.extension"))).unwrap();
        assert_eq!(file.len(), data.len() as u64);
    }
    println!("Boot uses {} bytes, extensions {total}", release.boot.len());
    drop(upload);
    fs::remove_dir(root).map_err(|why| why.to_string())
}
