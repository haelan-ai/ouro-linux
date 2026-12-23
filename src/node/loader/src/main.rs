// SPDX-License-Identifier: MPL-2.0

//! The loader: the one program on the node that holds `CAP_BPF`. For each
//! plugin whose declaration names an eBPF object (`probes=`, a file in the
//! signed image), it loads the object, and serves that plugin alone, by
//! its user as the kernel gives it, on `/run/node/run/loader.sock`: the
//! object's maps to read and write, and its probes to attach, each only at
//! the tracepoints its declaration lists (`probe=<program>:<category>/<name>`).
//! A plugin never holds `CAP_BPF`, and nothing loads a probe its signed
//! declaration doesn't name: one way in, explicit, measured with the image.
//!
//! One request a line, its answer lines then `end`:
//! - `maps`: a map's name a line;
//! - `read <map>`: an entry a line, `<key> <value>` in hex, a per-CPU map's
//!   value every CPU's, one after another, each rounded up to 8 bytes;
//! - `write <map> <key> <value>`: sets it, `ok`;
//! - `attach <program>`: attaches it where declared, `ok`, or `error <why>`;
//! - `readings`: each of its declaration's probe entries (`reading`), by
//!   its place, `<place> on` or `<place> off <why>`. The loader turns the
//!   entries into jobs itself, as it loads the object: each in its slot of
//!   the object's `CONFIG`, its fields found by name in each tracepoint's
//!   format file, the map frozen, then each slot attached (`plugin::jobs`);
//! - `wait <map>`: one of its own ring buffers' records, each in hex, those
//!   there now or, with none, the next that come; the wait ends when the
//!   connection closes. Any other map is refused, in words.
//!
//! A bad request is answered `error <why>`.

#[cfg(target_os = "linux")]
mod linux;
mod ring;

#[cfg(target_os = "linux")]
fn main() {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("loader: runs only on Linux");
    std::process::exit(1);
}
