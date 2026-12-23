// SPDX-License-Identifier: MPL-2.0

//! Test program for the second boot, on the disk the first left behind.
//!
//! The first boot's last config set the hostname from the disk's size, as
//! `node-${storage.Disk.v1.state/vda#size}`, and grew the disk to 1 GiB.
//! Here configd should load that config from the state partition, so the
//! hostname comes back as `node-1073741824` with nothing applying it anew,
//! and the source stand-in should stand aside. The host flipped a byte of
//! the fixture extension's `/share/block` on the disk before this boot, so
//! reading it must be an I/O error, while `/share/check` still reads. Then
//! the host reboots the machine through the API.
//!
//! It runs on the boots after too, from the image the host upgrades to,
//! whose fixture extension the upgrade brought, with another line in
//! `/share/check` and no byte flipped: there it says which extensions
//! partition the fixture came from. On a slot being tried whose
//! extension didn't come to its pin, so never opened, it says so and goes
//! on, so the boot plugin's verdict rests on the extension alone.

use std::{
    process, thread,
    time::{Duration, Instant},
};

use store::{Key, SOCKET, client::Client};

const TIMEOUT: Duration = Duration::from_secs(30);

/// What the fixture extension's `/share/check` holds.
const FIXTURE_LINE: &str = "fixture: read through dm-verity\n";
/// What it holds as the upgrade brought it (xtask's `CHANGED_FIXTURE`).
const UPGRADED_LINE: &str = "fixture: read through dm-verity, as the upgrade brought it\n";
/// Linux's errno for an I/O error, which dm-verity gives for a block that
/// doesn't match its tree.
const EIO: i32 = 5;

fn main() {
    let saved = wait_for(&Key::only("config.Saved.v1.state"), |spec| {
        store::Read::of(spec.as_bytes()).get("loaded") == Some("true")
    });
    let generation = store::Read::of(saved.as_bytes())
        .get("generation")
        .unwrap_or("?")
        .to_owned();
    println!("reboot: configd loaded the saved config, generation {generation}");

    // The first boot's client is absent on subsequent boots. Take its
    // place as mirror's input producer and check the controller remains
    // usable with the recovered configuration.
    let mut writer = Client::connect(SOCKET).unwrap_or_else(|why| fail(why.to_string()));
    let input = Key::of("fixture.Input.v1", "restart");
    writer
        .claim_described(
            &[input.collection()],
            "description: an input for the mirror fixture after restart\n",
        )
        .and_then(|()| writer.create(input, store::Written::sent(b"restart".to_vec())))
        .unwrap_or_else(|why| fail(format!("publishing the mirror input: {why}")));
    wait_for(&Key::of("fixture.Output.v1", "restart"), |spec| {
        spec == "RESTART"
    });

    let fixture = wait_for(&Key::of("storage.Extension.v1.state", "fixture"), |spec| {
        let read = store::Read::of(spec.as_bytes());
        read.get("mount") == Some("/extensions/fixture") || read.get("error").is_some()
    });
    let read = store::Read::of(fixture.as_bytes());
    let field = |key: &str| read.get(key).unwrap_or("?").to_owned();
    let partition = field("partition");
    let check = std::fs::read_to_string("/extensions/fixture/share/check");
    let block = std::fs::read("/extensions/fixture/share/block");
    match (&check, &block) {
        _ if read.get("error").is_some() => {
            println!(
                "reboot: the fixture extension didn't open: {}",
                field("error")
            );
        }
        (Ok(check), Err(err)) if check == FIXTURE_LINE && err.raw_os_error() == Some(EIO) => {
            println!(
                "reboot: a flipped byte in the fixture extension's data reads as an I/O error, and its check still reads, from {partition}"
            );
        }
        (Ok(check), Ok(block))
            if check == UPGRADED_LINE
                && block.len() == 4096
                && block.iter().all(|&b| b == b'x') =>
        {
            println!(
                "reboot: the fixture extension is the upgrade's, from {partition}, and reads whole"
            );
        }
        _ => fail(format!(
            "the tampered fixture extension read as {check:?} and {:?}",
            block.as_ref().map(Vec::len)
        )),
    }

    wait_for(&Key::only("network.Hostname.v1.state"), |spec| {
        store::Read::of(spec.as_bytes()).get("hostname") == Some("node-1073741824")
    });
    let slot = ["A", "B"]
        .into_iter()
        .find(|slot| {
            wait_for_within(
                &Key::of("boot.Slot.v1.state", slot),
                |spec| store::Read::of(spec.as_bytes()).get("booted") == Some("true"),
                Duration::from_secs(5),
            )
            .is_some()
        })
        .unwrap_or_else(|| fail("no slot's entry started this boot".to_owned()));
    println!("reboot: this boot came from slot {slot}'s entry");
    let committed = ["A", "B"]
        .into_iter()
        .find(|slot| {
            wait_for_within(
                &Key::of("boot.Slot.v1.state", slot),
                |spec| store::Read::of(spec.as_bytes()).get("committed") == Some("true"),
                Duration::from_secs(5),
            )
            .is_some()
        })
        .unwrap_or_else(|| fail("no slot is committed".to_owned()));
    println!("reboot: slot {committed} is committed");
    println!("reboot: the hostname is node-1073741824 again, from the saved expression");

    loop {
        thread::park();
    }
}

/// Like `wait_for`, but gives up after `timeout`, with `None`.
fn wait_for_within(key: &Key, wanted: impl Fn(&str) -> bool, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let found = Client::connect(SOCKET)
            .ok()
            .and_then(|mut store| store.get(key).ok().flatten())
            .map(|record| String::from_utf8_lossy(&record.spec).into_owned());
        if let Some(spec) = found.filter(|spec| wanted(spec)) {
            return Some(spec);
        }
        thread::sleep(Duration::from_millis(100));
    }
    None
}

/// Waits until the record at `key` exists and `wanted` its spec, and
/// returns the spec.
fn wait_for(key: &Key, wanted: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + TIMEOUT;
    let mut last = None;
    loop {
        let found = Client::connect(SOCKET)
            .ok()
            .and_then(|mut store| store.get(key).ok().flatten())
            .map(|record| String::from_utf8_lossy(&record.spec).into_owned());
        if let Some(spec) = &found
            && wanted(spec)
        {
            return spec.clone();
        }
        last = found.or(last);
        if Instant::now() >= deadline {
            fail(format!("{key} never matched; last {last:?}"));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn fail(why: String) -> ! {
    println!("reboot: {why}");
    process::exit(1)
}
