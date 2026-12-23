// SPDX-License-Identifier: MPL-2.0

//! Apply the memory and CPU limits declared for a program in its own control group.

use plugin::Declaration;
use std::ffi::CString;
use std::path::Path;

/// cgroup v2's hierarchy, which init mounts.
const CGROUP: &str = "/sys/fs/cgroup";

/// Hands the CPU, memory and process controllers down from the root
/// cgroup, once, so each program's group counts and limits its own.
pub(super) fn enable_controllers() {
    for controller in ["cpu", "memory", "pids"] {
        let control = Path::new(CGROUP).join("cgroup.subtree_control");
        if let Err(err) = std::fs::write(control, format!("+{controller}")) {
            say!("init: enabling cgroup's {controller} controller failed: {err}");
        }
    }
}

/// The cgroup of `declaration`'s program, `/sys/fs/cgroup/<name>`, made
/// with what it declares, `memory.max` and `cpu.max`, and with
/// `memory.oom.group`, so the kernel, ending one of its processes for
/// memory, ends them all; and its `cgroup.procs`, which the program joins
/// before it runs.
pub(super) fn cgroup(declaration: &Declaration) -> Result<CString, String> {
    let dir = Path::new(CGROUP).join(&declaration.name);
    match std::fs::create_dir(&dir) {
        Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "its cgroup, {}, can't be made: {err}",
                dir.display()
            ));
        }
        _ => {}
    }
    let set = |file: &str, value: String| {
        std::fs::write(dir.join(file), &value)
            .map_err(|err| format!("its cgroup's {file} can't be {value}: {err}"))
    };
    set("memory.oom.group", "1".to_owned())?;
    if let Some(bytes) = declaration.memory {
        set("memory.max", bytes.to_string())?;
    }
    if let Some(quota) = declaration.cpu {
        set("cpu.max", format!("{quota} {}", plugin::CPU_PERIOD))?;
    }
    CString::new(
        dir.join("cgroup.procs")
            .into_os_string()
            .into_encoded_bytes(),
    )
    .map_err(|_| format!("its cgroup, {}, isn't a path", dir.display()))
}
