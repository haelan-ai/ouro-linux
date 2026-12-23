// SPDX-License-Identifier: MPL-2.0

//! Give the real Linux loader the same two participants as the abstract
//! inventory model. The table records only what the first user receives.
use super::*;
use std::fmt::Write;

fn declaration(name: &str, user: u32, rights: u8) -> String {
    let mut text = format!("description: Measures light\npath: /bin/{name}\nuser: {user}\n");
    if rights & 2 != 0 {
        text.push_str("delegate: yes\n");
    }
    if rights & 1 != 0 {
        text.push_str("permission:\n  - r\n");
    }
    text
}

#[test]
fn inventory_cases() {
    let mut table = String::from("case\tadmitted\tread\tdelegate\n");
    for case in 0u8..128 {
        let root = Root::new();
        let fault = case % 8;
        let a = declaration("meter", 1500, case >> 3);
        let mut b = declaration("display", if fault == 7 { 1501 } else { 1500 }, case >> 5);
        if fault == 4 {
            b = "user: invalid\n".into();
        }
        let mut base = Manifest::default();
        base.record("meter", a.as_bytes()).unwrap();
        base.record("display", b.as_bytes()).unwrap();
        root.write(BASE, &base.encode());
        root.write("etc/plugins/meter.yaml", &a);
        root.write("etc/plugins/display.yaml", &b);
        match fault {
            1 => fs::remove_file(root.0.join("etc/plugins/display.yaml")).unwrap(),
            2 => root.write("etc/plugins/display.yaml", &format!("{b}\n")),
            3 => root.write("etc/plugins/spare.yaml", &declaration("spare", 1500, 0)),
            5 => root.install(ADDITIONS, "meter", &a),
            6 => {
                for name in ["meter", "display"] {
                    fs::remove_file(root.0.join(format!("etc/plugins/{name}.yaml"))).unwrap();
                }
            }
            _ => {}
        }

        let checked = root.load();
        let read = checked
            .as_ref()
            .is_ok_and(|i| i.permissions()[&1500].iter().any(|r| r == "r"));
        let delegate = checked
            .as_ref()
            .is_ok_and(|i| i.delegates().contains(&1500));
        if matches!(fault, 0 | 7) {
            assert!(checked.is_ok(), "case {case}: {:?}", checked.err());
        } else {
            assert!(checked.is_err(), "accepted invalid case {case}");
        }
        writeln!(table, "{case}\t{}\t{read}\t{delegate}", checked.is_ok()).unwrap();
    }
    if let Some(path) = std::env::var_os("INVENTORY_OUT") {
        fs::write(path, table).unwrap();
    }
}
