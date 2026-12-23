// SPDX-License-Identifier: MPL-2.0

//! Test program the fixture extension carries, at `/bin/resident` in it,
//! named by the extension's launch file. init starts it from there as its
//! own user, which only init's table says, and keeps it running; it says
//! so and stays, so `run`'s client finds it running. The upgrade scenario
//! carries it in an extension of its own too, `visitor`, so it names the
//! extension it was started from.

use std::{env, thread};

fn main() {
    let path = env::args().next().unwrap_or_default();
    match path
        .strip_prefix("/extensions/")
        .and_then(|rest| rest.split_once('/'))
    {
        Some((extension, _)) => println!("resident: running from the {extension} extension"),
        None => println!("resident: running from {path}"),
    }
    loop {
        thread::park();
    }
}
