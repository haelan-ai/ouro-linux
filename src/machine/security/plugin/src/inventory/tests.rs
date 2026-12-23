// SPDX-License-Identifier: MPL-2.0

use super::*;

#[path = "comparison.rs"]
mod comparison;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const METER: &str = "description: Measures daylight\npath: /bin/meter\nuser: 1500\n";
const KEEPER: &str = "description: Tends the garden\npath: /extensions/garden/bin/keeper\n\
                      extension: garden\nuser: 1501\ndelegate: yes\npermission:\n  - r\n";

/// A fresh root holds the same files as a stamped boot archive. No
/// executable or extension mount is needed to check its declarations.
struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "ouro-inventory-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let root = Self(path);
        fs::create_dir_all(root.0.join("etc/plugins")).unwrap();
        fs::create_dir(root.0.join("etc/node")).unwrap();
        root.install(BASE, "meter", METER);
        root.write(ADDITIONS, &Manifest::default().encode());
        root
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn install(&self, list: &str, program: &str, text: &str) {
        let mut manifest = Manifest::default();
        manifest.record(program, text.as_bytes()).unwrap();
        self.write(list, &manifest.encode());
        self.write(&format!("etc/plugins/{program}.yaml"), text);
    }

    fn load(&self) -> Result<Inventory, String> {
        Inventory::from_root(&self.0)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn every_assignment_uses_the_checked_bytes_even_before_an_extension_mounts() {
    let root = Root::new();
    let base = root.load().unwrap();
    assert_eq!(base.programs().len(), 1);
    assert!(base.permissions()[&1500].is_empty());
    assert!(base.delegates().is_empty());

    root.install(ADDITIONS, "keeper", KEEPER);
    let complete = root.load().unwrap();
    fs::remove_file(root.0.join("etc/plugins/keeper.yaml")).unwrap();
    assert!(root.load().is_err());
    assert_eq!(complete.programs()[0].name, "keeper");
    assert_eq!(complete.programs()[1].name, "meter");
    assert_eq!(complete.permissions()[&1501], ["r"]);
    assert_eq!(complete.delegates(), BTreeSet::from([1501]));
    assert!(base.delegates().is_empty());
    // Losing the list as well must not restore the appearance of a
    // complete image, even though the base by itself still matches.
    fs::remove_file(root.0.join(ADDITIONS)).unwrap();
    assert!(root.load().is_err());
}

#[test]
fn a_valid_declaration_from_another_release_cannot_grant_read_access() {
    let here = Root::new();
    let other = Root::new();
    let observer = format!("{METER}permission:\n  - r\n");
    other.install(BASE, "meter", &observer);
    assert!(here.load().unwrap().permissions()[&1500].is_empty());
    assert_eq!(other.load().unwrap().permissions()[&1500], ["r"]);

    here.write("etc/plugins/meter.yaml", &observer);
    assert!(here.load().is_err());
    here.write("etc/plugins/meter.yaml", METER);
    fs::copy(other.0.join(BASE), here.0.join(BASE)).unwrap();
    assert!(here.load().is_err());
}

#[test]
fn both_lists_are_required_even_without_extensions() {
    for file in [BASE, ADDITIONS] {
        let root = Root::new();
        for bad in [
            "",
            "count: 1\n",
            "count: 1\nmeter.yaml: bad\n",
            "count: 0\n---\ncount: 0\n",
        ] {
            root.write(file, bad);
            assert!(root.load().is_err(), "{file} accepted {bad:?}");
        }
        fs::remove_file(root.0.join(file)).unwrap();
        assert!(root.load().is_err());
    }
}

#[cfg(unix)]
#[test]
fn a_matching_file_cannot_point_outside_the_image() {
    let root = Root::new();
    let other = Root::new();
    let path = "etc/plugins/meter.yaml";
    fs::remove_file(root.0.join(path)).unwrap();
    std::os::unix::fs::symlink(other.0.join(path), root.0.join(path)).unwrap();
    assert!(root.load().is_err());
    fs::remove_file(root.0.join(path)).unwrap();
    fs::remove_dir(root.0.join("etc/plugins")).unwrap();
    std::os::unix::fs::symlink(other.0.join("etc/plugins"), root.0.join("etc/plugins")).unwrap();
    assert!(root.load().is_err());
}

#[test]
fn every_file_must_be_regular_expected_and_unchanged() {
    let root = Root::new();
    root.write("etc/plugins/meter.yaml", &format!("{METER}\n"));
    assert!(root.load().is_err());
    root.write("etc/plugins/meter.yaml", METER);
    root.write("etc/plugins/keeper.yaml", KEEPER);
    assert!(root.load().is_err());
    fs::remove_file(root.0.join("etc/plugins/keeper.yaml")).unwrap();
    root.write("etc/plugins/notes", "extra file");
    assert!(root.load().is_err());
    fs::remove_file(root.0.join("etc/plugins/notes")).unwrap();
    let meter = root.0.join("etc/plugins/meter.yaml");
    fs::remove_file(&meter).unwrap();
    assert!(root.load().is_err());
    fs::create_dir(&meter).unwrap();
    assert!(root.load().is_err());
}

#[test]
fn approval_cannot_override_the_declaration_parser_or_claim_a_name_twice() {
    let root = Root::new();
    root.install(ADDITIONS, "keeper", "user: 0\n");
    assert!(root.load().is_err());
    let root = Root::new();
    root.install(ADDITIONS, "meter", METER);
    assert!(root.load().is_err());

    let mut manifest = Manifest::default();
    manifest.record("meter", METER.as_bytes()).unwrap();
    assert!(manifest.record("meter", KEEPER.as_bytes()).is_err());
    assert!(manifest.record("../meter", METER.as_bytes()).is_err());
}
