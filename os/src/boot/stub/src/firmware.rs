// SPDX-License-Identifier: MPL-2.0

//! The UEFI firmware, as the stub calls it: the few boot services and
//! protocols it uses, from the UEFI 2.10 specification, behind safe
//! functions. The only module with `unsafe` code: every call into the
//! firmware goes through a table of function pointers it hands over.
//!
//! The firmware calls `efi_main`, the image's entry point, with the
//! stub's image handle and its system table, and the stub never returns
//! from a successful boot: the kernel's own EFI stub takes the machine.

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
};

/// A firmware call's outcome: 0 for success, the high bit set for an
/// error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Status(usize);

impl Status {
    pub const SUCCESS: Status = Status(0);
    const ERROR: usize = 1 << (usize::BITS - 1);
    pub const LOAD_ERROR: Status = Status(Self::ERROR | 1);
    pub const SECURITY_VIOLATION: Status = Status(Self::ERROR | 26);

    pub fn is_error(self) -> bool {
        self.0 & Self::ERROR != 0
    }

    fn result(self) -> Result<(), Status> {
        if self.is_error() { Err(self) } else { Ok(()) }
    }
}

type Handle = *mut c_void;

/// A GUID, as UEFI lays one out.
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// The device tree's configuration table.
const DEVICE_TREE: Guid = Guid(
    0xb1b6_21d5,
    0xf19c,
    0x41a5,
    [0x83, 0x0b, 0xd9, 0x15, 0x2c, 0x69, 0xaa, 0xe0],
);
/// `EFI_SECURITY2_ARCH_PROTOCOL`: Secure Boot's check of an image loaded.
const SECURITY2: Guid = Guid(
    0x94ab_2f58,
    0x1438,
    0x4ef1,
    [0x91, 0x52, 0x18, 0x94, 0x1a, 0x3a, 0x0e, 0x68],
);
/// `EFI_SECURITY_ARCH_PROTOCOL`, its older form, which some firmware asks
/// instead.
const SECURITY: Guid = Guid(
    0xa464_23e3,
    0x4617,
    0x49f1,
    [0xb9, 0xff, 0xd1, 0xbf, 0xa9, 0x11, 0x58, 0x39],
);

/// `EFI_LOADED_IMAGE_PROTOCOL`: what loaded the stub, and from where.
const LOADED_IMAGE: Guid = Guid(
    0x5b1b_31a1,
    0x9562,
    0x11d2,
    [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
);
/// `EFI_DEVICE_PATH_PROTOCOL`: a device's path, node by node.
const DEVICE_PATH: Guid = Guid(
    0x0957_6e91,
    0x6d3f,
    0x11d2,
    [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
);
/// The Boot Loader Interface's vendor, under which `LoaderDevicePartUUID`
/// lives, as systemd's stub sets it.
const LOADER: Guid = Guid(
    0x4a67_b082,
    0x0a4c,
    0x41cf,
    [0xb6, 0xc7, 0x44, 0x0b, 0x29, 0xbb, 0x8c, 0x4f],
);
/// The node's own vendor, under which `NodeBootPartition` lives.
const NODE: Guid = Guid(
    0x6e6f_6465,
    0x6274,
    0x4b9a,
    [0x9a, 0x53, 0x74, 0x75, 0x62, 0x70, 0x61, 0x72],
);
/// A variable the running system can read, kept until the next boot.
const VOLATILE: u32 = 0x2 | 0x4;

#[repr(C)]
struct LoadedImage {
    revision: u32,
    parent: Handle,
    system: *const SystemTable,
    device: Handle,
}

/// The runtime services, as far as `SetVariable`.
#[repr(C)]
struct RuntimeServices {
    header: TableHeader,
    get_time: usize,
    set_time: usize,
    get_wakeup_time: usize,
    set_wakeup_time: usize,
    set_virtual_address_map: usize,
    convert_pointer: usize,
    get_variable: usize,
    get_next_variable_name: usize,
    set_variable:
        unsafe extern "efiapi" fn(*const u16, *const Guid, u32, usize, *const c_void) -> Status,
}

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct SystemTable {
    header: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    console_in: *mut c_void,
    console_out_handle: Handle,
    console_out: *mut TextOutput,
    standard_error_handle: Handle,
    standard_error: *mut c_void,
    runtime_services: *mut RuntimeServices,
    boot_services: *mut BootServices,
    number_of_table_entries: usize,
    configuration_table: *mut c_void,
}

#[repr(C)]
struct TextOutput {
    reset: usize,
    output_string: unsafe extern "efiapi" fn(*mut TextOutput, *const u16) -> Status,
}

/// The boot services, in the specification's order; those the stub
/// doesn't call are placeholders of a pointer's size.
#[repr(C)]
struct BootServices {
    header: TableHeader,
    raise_tpl: usize,
    restore_tpl: usize,
    allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> Status,
    free_pages: unsafe extern "efiapi" fn(u64, usize) -> Status,
    get_memory_map: usize,
    allocate_pool: usize,
    free_pool: usize,
    create_event: usize,
    set_timer: usize,
    wait_for_event: usize,
    signal_event: usize,
    close_event: usize,
    check_event: usize,
    install_protocol_interface: usize,
    reinstall_protocol_interface: usize,
    uninstall_protocol_interface: usize,
    handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> Status,
    reserved: usize,
    register_protocol_notify: usize,
    locate_handle: usize,
    locate_device_path: usize,
    install_configuration_table: unsafe extern "efiapi" fn(*const Guid, *mut c_void) -> Status,
    load_image: unsafe extern "efiapi" fn(
        bool,
        Handle,
        *const c_void,
        *const c_void,
        usize,
        *mut Handle,
    ) -> Status,
    start_image: unsafe extern "efiapi" fn(Handle, *mut usize, *mut *mut u16) -> Status,
    exit: usize,
    unload_image: unsafe extern "efiapi" fn(Handle) -> Status,
    exit_boot_services: usize,
    get_next_monotonic_count: usize,
    stall: usize,
    set_watchdog_timer: usize,
    connect_controller: usize,
    disconnect_controller: usize,
    open_protocol: usize,
    close_protocol: usize,
    open_protocol_information: usize,
    protocols_per_handle: usize,
    locate_handle_buffer: usize,
    locate_protocol:
        unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> Status,
}

type Authenticate2 =
    unsafe extern "efiapi" fn(*const Security2, *const c_void, *mut c_void, usize, bool) -> Status;
type Authenticate = unsafe extern "efiapi" fn(*const Security, u32, *const c_void) -> Status;

#[repr(C)]
struct Security2 {
    file_authentication: Authenticate2,
}

#[repr(C)]
struct Security {
    file_authentication_state: Authenticate,
}

/// `AllocateAnyPages`.
const ANY_PAGES: u32 = 0;
/// `EfiACPIReclaimMemory`: the device tree's, as the kernel expects it,
/// kept past the boot services.
const RECLAIM: u32 = 9;
const PAGE: usize = 4096;

/// The image the stub vouches for while it loads it, by where its bytes
/// are and how many: the firmware's Secure Boot check is answered for that
/// image alone, and asked as before for any other.
static VOUCHED: AtomicPtr<u8> = AtomicPtr::new(ptr::null_mut());
static VOUCHED_LEN: AtomicUsize = AtomicUsize::new(0);
/// Whether the older check is to be answered: only during the stub's own
/// load, which names no file.
static VOUCHING: AtomicBool = AtomicBool::new(false);
/// The firmware's own checks, which the stub's stand in front of.
static AUTHENTICATE2: AtomicUsize = AtomicUsize::new(0);
static AUTHENTICATE: AtomicUsize = AtomicUsize::new(0);

/// The firmware, as the stub uses it.
pub struct Firmware {
    image: Handle,
    system: *const SystemTable,
}

#[unsafe(no_mangle)]
extern "efiapi" fn efi_main(image: Handle, system: *const SystemTable) -> Status {
    crate::boot(&Firmware { image, system })
}

impl Firmware {
    fn boot_services(&self) -> &BootServices {
        // SAFETY: the firmware hands over a valid system table whose boot
        // services stay until ExitBootServices, which only the kernel calls.
        unsafe { &*(*self.system).boot_services }
    }

    /// The protocol `guid`, if the firmware has one.
    fn protocol<T>(&self, guid: &Guid) -> Option<*mut T> {
        let mut interface = ptr::null_mut();
        // SAFETY: LocateProtocol writes one pointer to the interface.
        let status = unsafe {
            (self.boot_services().locate_protocol)(guid, ptr::null_mut(), &mut interface)
        };
        (!status.is_error() && !interface.is_null()).then_some(interface.cast())
    }

    /// The hard-drive node of the path of the device the stub was loaded
    /// from, the partition it booted from, as the firmware gives it.
    pub fn boot_partition(&self) -> Option<[u8; 42]> {
        let mut loaded: *mut c_void = ptr::null_mut();
        // SAFETY: HandleProtocol writes one pointer to the stub's own
        // loaded-image protocol, valid while it runs.
        unsafe { (self.boot_services().handle_protocol)(self.image, &LOADED_IMAGE, &mut loaded) }
            .result()
            .ok()?;
        // SAFETY: as the specification lays it out, the device's handle third.
        let device = unsafe { (*loaded.cast::<LoadedImage>()).device };
        let mut path: *mut c_void = ptr::null_mut();
        // SAFETY: HandleProtocol writes one pointer to the device's path.
        unsafe { (self.boot_services().handle_protocol)(device, &DEVICE_PATH, &mut path) }
            .result()
            .ok()?;
        let mut node = path.cast::<u8>().cast_const();
        let (kind, subtype, length) = stub::HARD_DRIVE;
        for _ in 0..64 {
            // SAFETY: a device path is nodes, each starting with its type,
            // subtype and two-byte length, ending with an end node; at most
            // 64 are read.
            let (t, s, l) = unsafe {
                (
                    *node,
                    *node.add(1),
                    u16::from_le_bytes([*node.add(2), *node.add(3)]),
                )
            };
            if t == 0x7f && s == 0xff {
                return None;
            }
            if l < 4 {
                return None;
            }
            if (t, s, usize::from(l)) == (kind, subtype, length) {
                let mut copy = [0u8; 42];
                // SAFETY: the node is `length` bytes, as its header says.
                unsafe { ptr::copy_nonoverlapping(node, copy.as_mut_ptr(), length) };
                return Some(copy);
            }
            // SAFETY: the next node starts where this one ends.
            node = unsafe { node.add(usize::from(l)) };
        }
        None
    }

    /// Sets the volatile variables that say which partition the stub booted
    /// from: `LoaderDevicePartUUID`, as systemd's stub does, and
    /// `NodeBootPartition`, its number, start and size, by which the node
    /// finds its boot disk through the kernel.
    pub fn record_boot_partition(&self, guid: &[u16; 37], place: &[u8]) -> Result<(), Status> {
        let name = |text: &str, out: &mut [u16; 32]| {
            for (i, unit) in text.encode_utf16().enumerate() {
                out[i] = unit;
            }
        };
        let (mut loader, mut node) = ([0u16; 32], [0u16; 32]);
        name("LoaderDevicePartUUID", &mut loader);
        name("NodeBootPartition", &mut node);
        // SAFETY: the system table's runtime services, valid while it runs.
        let runtime = unsafe { &*(*self.system).runtime_services };
        // SAFETY: NUL-terminated names, and the data's length in bytes.
        unsafe {
            (runtime.set_variable)(
                loader.as_ptr(),
                &LOADER,
                VOLATILE,
                guid.len() * 2,
                guid.as_ptr().cast(),
            )
            .result()?;
            (runtime.set_variable)(
                node.as_ptr(),
                &NODE,
                VOLATILE,
                place.len(),
                place.as_ptr().cast(),
            )
            .result()
        }
    }

    /// Writes `text` on the firmware's console, a line.
    pub fn say(&self, text: &str) {
        // SAFETY: the system table's console is valid while boot services
        // are; a null one has nothing to write to.
        let out = unsafe { (*self.system).console_out };
        if out.is_null() {
            return;
        }
        let mut line = [0u16; 160];
        let units = text.encode_utf16().chain("\r\n".encode_utf16());
        for chunk in units.collect_chunks::<159>() {
            let (chunk, length) = chunk;
            line[..length].copy_from_slice(&chunk[..length]);
            line[length] = 0;
            // SAFETY: a NUL-terminated UTF-16 string, as OutputString takes.
            unsafe { ((*out).output_string)(out, line.as_ptr()) };
        }
    }

    /// `size` bytes, zeroed, of memory the kernel keeps past the boot
    /// services, as a device tree's must be.
    pub fn allocate(&self, size: usize) -> Result<&'static mut [u8], Status> {
        let pages = size.div_ceil(PAGE);
        let mut address = 0u64;
        // SAFETY: AllocatePages writes the address of `pages` pages.
        unsafe { (self.boot_services().allocate_pages)(ANY_PAGES, RECLAIM, pages, &mut address) }
            .result()?;
        let memory = address as usize as *mut u8;
        // SAFETY: the pages are ours alone from here, and never freed while
        // the stub runs: they become the kernel's device tree.
        unsafe {
            ptr::write_bytes(memory, 0, pages * PAGE);
            Ok(core::slice::from_raw_parts_mut(memory, size))
        }
    }

    /// Hands the firmware `tree` as the machine's device tree, in place of
    /// any it had, which the kernel's EFI stub then takes.
    pub fn install_tree(&self, tree: &'static [u8]) -> Result<(), Status> {
        // SAFETY: the table points at memory that lasts past the boot
        // services (`allocate`).
        unsafe {
            (self.boot_services().install_configuration_table)(
                &DEVICE_TREE,
                tree.as_ptr() as *mut c_void,
            )
        }
        .result()
    }

    /// Loads `kernel`, a UEFI image the stub carries inside its own signed
    /// image, and starts it. Secure Boot's check of the load is answered
    /// "yes" for exactly these bytes, since the stub's own signature
    /// already covers them, and only during this load; any other image is
    /// checked by the firmware as before. Returns only if the kernel
    /// couldn't be loaded or started, or gave the machine back.
    pub fn start(&self, kernel: &'static [u8]) -> Status {
        let security2 = self.protocol::<Security2>(&SECURITY2);
        let security = self.protocol::<Security>(&SECURITY);
        VOUCHED.store(kernel.as_ptr() as *mut u8, Ordering::SeqCst);
        VOUCHED_LEN.store(kernel.len(), Ordering::SeqCst);
        VOUCHING.store(true, Ordering::SeqCst);
        // SAFETY: the firmware's checks are swapped for the stub's, which
        // call them for anything but this load, and swapped back after it.
        // UEFI runs one thing at a time, so nothing else loads meanwhile.
        unsafe {
            if let Some(security2) = security2 {
                AUTHENTICATE2.store((*security2).file_authentication as usize, Ordering::SeqCst);
                (*security2).file_authentication = authenticate2;
            }
            if let Some(security) = security {
                AUTHENTICATE.store(
                    (*security).file_authentication_state as usize,
                    Ordering::SeqCst,
                );
                (*security).file_authentication_state = authenticate;
            }
        }
        let mut handle: Handle = ptr::null_mut();
        // SAFETY: LoadImage copies the image from the buffer, which names
        // no file, and writes its handle.
        let loaded = unsafe {
            (self.boot_services().load_image)(
                false,
                self.image,
                ptr::null(),
                kernel.as_ptr().cast(),
                kernel.len(),
                &mut handle,
            )
        };
        VOUCHING.store(false, Ordering::SeqCst);
        VOUCHED.store(ptr::null_mut(), Ordering::SeqCst);
        VOUCHED_LEN.store(0, Ordering::SeqCst);
        // SAFETY: the firmware's own checks, as they were.
        unsafe {
            if let Some(security2) = security2 {
                (*security2).file_authentication = core::mem::transmute::<usize, Authenticate2>(
                    AUTHENTICATE2.load(Ordering::SeqCst),
                );
            }
            if let Some(security) = security {
                (*security).file_authentication_state = core::mem::transmute::<usize, Authenticate>(
                    AUTHENTICATE.load(Ordering::SeqCst),
                );
            }
        }
        if loaded.is_error() {
            return loaded;
        }
        // SAFETY: StartImage runs the loaded image; it returns only if the
        // image exits.
        let started =
            unsafe { (self.boot_services().start_image)(handle, ptr::null_mut(), ptr::null_mut()) };
        // SAFETY: the image gave the machine back; it is unloaded.
        unsafe { (self.boot_services().unload_image)(handle) };
        started
    }
}

/// Whether `buffer`, `size` bytes, is the image the stub vouches for: the
/// same bytes, wherever the firmware copied them.
fn vouched(buffer: *const c_void, size: usize) -> bool {
    let (ours, length) = (
        VOUCHED.load(Ordering::SeqCst),
        VOUCHED_LEN.load(Ordering::SeqCst),
    );
    if ours.is_null() || buffer.is_null() || size != length {
        return false;
    }
    if ours.cast_const().cast() == buffer {
        return true;
    }
    // SAFETY: both are `length` bytes the firmware and the stub hold.
    unsafe {
        core::slice::from_raw_parts(ours, length)
            == core::slice::from_raw_parts(buffer.cast::<u8>(), length)
    }
}

/// The stub's answer to `EFI_SECURITY2_ARCH_PROTOCOL.FileAuthentication`:
/// yes for the image it vouches for, the firmware's own answer for any
/// other.
unsafe extern "efiapi" fn authenticate2(
    this: *const Security2,
    path: *const c_void,
    buffer: *mut c_void,
    size: usize,
    boot_policy: bool,
) -> Status {
    if vouched(buffer, size) {
        return Status::SUCCESS;
    }
    match AUTHENTICATE2.load(Ordering::SeqCst) {
        0 => Status::SECURITY_VIOLATION,
        // SAFETY: the firmware's own function, as it was installed.
        own => unsafe {
            core::mem::transmute::<usize, Authenticate2>(own)(this, path, buffer, size, boot_policy)
        },
    }
}

/// The stub's answer to the older `FileAuthenticationState`, which names
/// a file and not its bytes: yes only during the stub's own load, which
/// names none, the firmware's own answer otherwise.
unsafe extern "efiapi" fn authenticate(
    this: *const Security,
    status: u32,
    file: *const c_void,
) -> Status {
    if VOUCHING.load(Ordering::SeqCst) && file.is_null() {
        return Status::SUCCESS;
    }
    match AUTHENTICATE.load(Ordering::SeqCst) {
        0 => Status::SECURITY_VIOLATION,
        // SAFETY: the firmware's own function, as it was installed.
        own => unsafe { core::mem::transmute::<usize, Authenticate>(own)(this, status, file) },
    }
}

/// Splits UTF-16 units into chunks of up to `N`, each with its length.
trait Chunks: Iterator<Item = u16> + Sized {
    fn collect_chunks<const N: usize>(self) -> ChunkIter<Self, N> {
        ChunkIter(self)
    }
}

impl<I: Iterator<Item = u16>> Chunks for I {}

struct ChunkIter<I, const N: usize>(I);

impl<I: Iterator<Item = u16>, const N: usize> Iterator for ChunkIter<I, N> {
    type Item = ([u16; N], usize);

    fn next(&mut self) -> Option<Self::Item> {
        let mut chunk = [0u16; N];
        let mut length = 0;
        for unit in self.0.by_ref() {
            chunk[length] = unit;
            length += 1;
            if length == N {
                break;
            }
        }
        (length > 0).then_some((chunk, length))
    }
}
