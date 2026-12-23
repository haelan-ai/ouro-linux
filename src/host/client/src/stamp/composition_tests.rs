// SPDX-License-Identifier: MPL-2.0

//! Exercise review, signing and installation with software keys created
//! for each test. No firmware, credentials or files from an actual node.

use std::{fs, os::unix::fs::PermissionsExt};

use platform::{
    attest,
    plugin::inventory,
    release::{self, layout::Release},
};

use super::{CheckedRelease, Decision, Prepared};
use crate::{ceremony::Ceremony, extension, sign};

struct Fixture {
    ceremony: Ceremony,
    base: Release,
}

impl Fixture {
    fn new(test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!(
            "{}-composition-{test}-{}",
            env!("CLI"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&folder);
        let ceremony = Ceremony::new(folder);
        ceremony.make().unwrap();

        // A PE32+ image with one section containing a board, two empty
        // inventories (one added on review) and space for the anchors.
        let mut boot = vec![0u8; 512];
        boot[..2].copy_from_slice(b"MZ");
        boot[0x3c] = 128;
        boot[128..132].copy_from_slice(b"PE\0\0");
        boot[134] = 1;
        boot[148] = 240;
        let optional = 128 + 24;
        boot[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        boot[optional + 60..optional + 64].copy_from_slice(&512u32.to_le_bytes());
        let section = optional + 240;
        boot[section + 20..section + 24].copy_from_slice(&512u32.to_le_bytes());
        let board = b"cmdline: console=ttyAMA0\npartition:\n  boot: 256MiB\n  extensions-a: 128MiB\n  extensions-b: 128MiB\n";
        boot.extend(release::archive(&[
            ("etc/board", 0o100444, board),
            ("etc/node/anchors", 0o100444, &super::placeholder()),
            (
                inventory::BASE,
                0o100444,
                inventory::Manifest::default().encode().as_bytes(),
            ),
        ]));
        boot.extend(release::stamp_place_built());
        // Include data before the signature that requires eight-byte alignment.
        boot.push(1);
        let size = (boot.len() - 512) as u32;
        boot[section + 16..section + 20].copy_from_slice(&size.to_le_bytes());
        let base = super::release(&ceremony, boot, "garden", "sample", vec![], vec![]).unwrap();
        Self { ceremony, base }
    }

    fn prepare(&self) -> Prepared {
        Prepared::prepare(&self.ceremony, self.base.clone(), vec![]).unwrap()
    }

    fn signed(&self) -> Release {
        self.prepare()
            .review(|_, _| Ok(Decision::Accept))
            .unwrap()
            .sign()
            .unwrap()
            .0
    }

    fn extension(&self) -> release::layout::Extension {
        let dir = self.ceremony.dir.join("flowers");
        fs::create_dir_all(dir.join("plugins")).unwrap();
        fs::write(dir.join("light"), b"light meter").unwrap();
        fs::set_permissions(dir.join("light"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            dir.join("plugins/light.yaml"),
            "description: Reads the light meter\npath: /extensions/flowers/light\ntype:\n  - garden.Light.v1.state\n",
        ).unwrap();
        extension::pack(&dir, &self.ceremony).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.ceremony.dir);
    }
}

#[test]
fn an_unsigned_changed_or_incomplete_image_cannot_reach_review() {
    let fixture = Fixture::new("inputs");
    let prepare = |added| Prepared::prepare(&fixture.ceremony, fixture.base.clone(), vec![added]);
    let original = fixture.extension();
    let mut unsigned = original.clone();
    unsigned.signature.clear();
    assert!(prepare(unsigned).is_err());
    let mut incomplete = original.clone();
    incomplete.declarations.clear();
    assert!(prepare(incomplete).is_err());
    let mut altered = original.clone();
    altered.extension[0] ^= 1;
    assert!(prepare(altered).is_err());
    let mut wrong = original.clone();
    wrong.certificate = Some(fixture.ceremony.read("db").unwrap().into_bytes());
    assert!(prepare(wrong).is_err());
    let mut base = fixture.base.clone();
    base.signature[0] ^= 1;
    assert!(Prepared::prepare(&fixture.ceremony, base, vec![]).is_err());
    let declined = prepare(original)
        .unwrap()
        .review(|_, _| Ok(Decision::Decline));
    assert!(declined.is_err());
}

#[test]
fn the_project_and_organization_can_keep_their_keys_separate() {
    let fixture = Fixture::new("separate");
    let project = Ceremony::new(fixture.ceremony.dir.join("project"));
    project.make_project(None).unwrap();
    let organization = Ceremony::new(fixture.ceremony.dir.join("organization"));
    organization.make_organization(&project, None).unwrap();
    assert!(organization.private("release").is_err());
    assert!(project.private("db").is_err());

    let base = super::release(
        &project,
        fixture.base.boot.clone(),
        "garden",
        "sample",
        vec![],
        vec![],
    )
    .unwrap();
    // A different project really did sign this extension.
    assert!(super::check_release(&project, &base).is_ok());
    let other = fixture.extension();
    assert!(Prepared::prepare(&organization, base.clone(), vec![other]).is_err());
    let extension = extension::pack(&fixture.ceremony.dir.join("flowers"), &project).unwrap();
    let (release, record) = Prepared::prepare(&organization, base, vec![extension])
        .unwrap()
        .review(|_, _| Ok(Decision::Accept))
        .unwrap()
        .sign()
        .unwrap();
    // Check the file a new process receives, including the carried
    // certificate, after the project has taken its keys offline.
    let tar = release.write(attest::sha256);
    fs::remove_dir_all(project.dir).unwrap();
    let loaded = Release::read(&tar, attest::sha256).unwrap();
    let checked = CheckedRelease::verify(&organization, loaded).unwrap();
    assert_eq!(checked.stamp(), &record);
    assert_eq!(checked.anchors(), &super::anchors(&organization).unwrap());
}

#[test]
fn only_the_composition_under_review_is_signed() {
    let fixture = Fixture::new("review");
    let ceremony = &fixture.ceremony;
    let bare = CheckedRelease::verify(ceremony, fixture.signed()).unwrap();
    let added = fixture.extension();
    let candidate = Prepared::prepare(ceremony, fixture.base.clone(), vec![added.clone()]).unwrap();
    let mut seen = None;
    let approved = candidate
        .review(|stamp, programs| {
            assert_eq!(programs.len(), 1);
            assert_eq!(programs[0].name, "light");
            assert_eq!(programs[0].user, extension::user("light"));
            assert_eq!(programs[0].extension.as_deref(), Some("flowers"));
            seen = Some(stamp.authenticode);
            // The source directory can disappear while a person decides.
            fs::remove_dir_all(ceremony.dir.join("flowers")).unwrap();
            Ok(Decision::Accept)
        })
        .unwrap();
    let (release, stamp) = approved.sign().unwrap();
    assert_eq!(Some(stamp.authenticode), seen);
    assert_eq!(stamp.image, bare.stamp().image);
    assert_ne!(stamp.authenticode, bare.stamp().authenticode);
    assert_eq!(release.extensions[0].1, added.extension);
    let checked = CheckedRelease::verify(ceremony, release).unwrap();
    assert_eq!(checked.stamp(), &stamp);
    let mut swapped = checked.release().clone();
    swapped.stamp = bare.into_release().stamp;
    assert!(CheckedRelease::verify(ceremony, swapped).is_err());
    let mut changed = checked.into_release();
    changed.extensions[0].1[0] ^= 1;
    assert!(CheckedRelease::verify(ceremony, changed).is_err());
}

#[test]
fn a_new_db_requires_a_new_review_and_stamp() {
    let fixture = Fixture::new("rotation");
    let ceremony = &fixture.ceremony;
    let before = fixture.signed();
    let candidate = fixture
        .prepare()
        .review(|_, _| Ok(Decision::Accept))
        .unwrap();
    let pending = ceremony.next_db().unwrap();
    assert!(CheckedRelease::verify(ceremony, before.clone()).is_ok());
    // Replacing just the private key also fails, even if the public
    // trust records never changed between the prompt and signing.
    let approved = fixture
        .prepare()
        .review(|_, _| Ok(Decision::Accept))
        .unwrap();
    let key = ceremony.private("db").unwrap();
    let next_key = ceremony.private("db-next").unwrap();
    crate::organization::write(&ceremony.key("db"), next_key.as_bytes(), true).unwrap();
    assert!(approved.sign().is_err());
    crate::organization::write(&ceremony.key("db"), key.as_bytes(), true).unwrap();
    // Both certificates have the same issuer. Substituting the pending
    // key cannot change which one the signed fingerprints designate.
    let db = ceremony.read("db").unwrap();
    fs::write(ceremony.certificate("db"), pending).unwrap();
    assert!(Prepared::prepare(ceremony, fixture.base.clone(), vec![]).is_err());
    fs::write(ceremony.certificate("db"), db).unwrap();
    ceremony.promote_db(1).unwrap();
    assert!(candidate.sign().is_err());
    assert!(CheckedRelease::verify(ceremony, before).is_err());
    assert!(CheckedRelease::verify(ceremony, fixture.signed()).is_ok());
}

#[test]
fn a_valid_detached_stamp_cannot_substitute_for_the_base_or_the_anchors() {
    let fixture = Fixture::new("identity");
    let ceremony = &fixture.ceremony;
    let checked = CheckedRelease::verify(ceremony, fixture.signed()).unwrap();
    for at in [0, release::anchors(&checked.release().boot).unwrap().start] {
        let mut changed = checked.release().clone();
        changed.boot[at] ^= 1;
        let mut record = checked.stamp().clone();
        record.authenticode = release::authenticode(&changed.boot, attest::sha256).unwrap();
        let signed = changed.stamp.as_mut().unwrap();
        signed.text = record.encode().into_bytes();
        signed.signature = sign::rsa(&ceremony.private("db").unwrap(), &signed.text).unwrap();
        assert!(CheckedRelease::verify(ceremony, changed).is_err());
    }
}
