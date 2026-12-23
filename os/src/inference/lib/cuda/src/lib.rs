// SPDX-License-Identifier: MPL-2.0

//! NVIDIA's CUDA driver API (`libcuda`), the few calls running our kernels
//! takes: a context on the GPU, a module of compiled kernels, memory on
//! the device, copies to and from it, and launches. The calls are C, so
//! this is the one crate besides `syscall` with `unsafe` code, and only in
//! the declarations and the wrappers around them; everything it offers is
//! safe. It links `libcuda`, which needs glibc, so it builds only for glibc
//! Linux, as the GPU helper in the CUDA extension is.
//!
//! On the Jetson the GPU shares the board's memory, so copies are cheap,
//! but they still go through the driver.

#![cfg(all(target_os = "linux", target_env = "gnu"))]

mod shared;

use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    fmt, ptr,
};

/// A device pointer, as the driver gives it.
type DevicePointer = u64;

#[link(name = "cuda")]
unsafe extern "C" {
    fn cuInit(flags: c_uint) -> c_int;
    fn cuDeviceGet(device: *mut c_int, ordinal: c_int) -> c_int;
    fn cuDeviceGetAttribute(value: *mut c_int, attribute: c_int, device: c_int) -> c_int;
    fn cuDevicePrimaryCtxRetain(context: *mut *mut c_void, device: c_int) -> c_int;
    fn cuCtxSetCurrent(context: *mut c_void) -> c_int;
    fn cuCtxSynchronize() -> c_int;
    fn cuModuleLoadData(module: *mut *mut c_void, image: *const c_void) -> c_int;
    fn cuModuleGetFunction(
        function: *mut *mut c_void,
        module: *mut c_void,
        name: *const c_char,
    ) -> c_int;
    fn cuModuleUnload(module: *mut c_void) -> c_int;
    fn cuFuncGetAttribute(value: *mut c_int, attribute: c_int, function: *mut c_void) -> c_int;
    fn cuFuncSetAttribute(function: *mut c_void, attribute: c_int, value: c_int) -> c_int;
    #[link_name = "cuMemAlloc_v2"]
    fn cuMemAlloc(pointer: *mut DevicePointer, bytes: usize) -> c_int;
    #[link_name = "cuMemFree_v2"]
    fn cuMemFree(pointer: DevicePointer) -> c_int;
    #[link_name = "cuMemGetInfo_v2"]
    fn cuMemGetInfo(free: *mut usize, total: *mut usize) -> c_int;
    #[link_name = "cuMemcpyHtoD_v2"]
    fn cuMemcpyHtoD(to: DevicePointer, from: *const c_void, bytes: usize) -> c_int;
    #[link_name = "cuMemcpyDtoH_v2"]
    fn cuMemcpyDtoH(to: *mut c_void, from: DevicePointer, bytes: usize) -> c_int;
    #[link_name = "cuMemcpyDtoD_v2"]
    fn cuMemcpyDtoD(to: DevicePointer, from: DevicePointer, bytes: usize) -> c_int;
    #[allow(clippy::too_many_arguments)]
    fn cuLaunchKernel(
        function: *mut c_void,
        grid_x: c_uint,
        grid_y: c_uint,
        grid_z: c_uint,
        block_x: c_uint,
        block_y: c_uint,
        block_z: c_uint,
        shared: c_uint,
        stream: *mut c_void,
        parameters: *mut *mut c_void,
        extra: *mut *mut c_void,
    ) -> c_int;
    fn cuGetErrorName(code: c_int, name: *mut *const c_char) -> c_int;
    fn cuEventCreate(event: *mut *mut c_void, flags: c_uint) -> c_int;
    fn cuEventRecord(event: *mut c_void, stream: *mut c_void) -> c_int;
    fn cuEventSynchronize(event: *mut c_void) -> c_int;
    fn cuEventElapsedTime(milliseconds: *mut f32, start: *mut c_void, end: *mut c_void) -> c_int;
    #[link_name = "cuEventDestroy_v2"]
    fn cuEventDestroy(event: *mut c_void) -> c_int;
}

/// A call the driver refused, by its error's name, such as
/// `CUDA_ERROR_OUT_OF_MEMORY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub call: &'static str,
    pub code: i32,
    pub name: String,
    details: Option<String>,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {} ({})", self.call, self.name, self.code)?;
        if let Some(details) = &self.details {
            write!(f, " [{details}]")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A driver call's answer as a result.
fn check(call: &'static str, code: c_int) -> Result<()> {
    if code == 0 {
        return Ok(());
    }
    let mut name: *const c_char = ptr::null();
    // SAFETY: the driver writes a pointer to a static string, or leaves
    // it null for a code it doesn't know.
    let named = unsafe { cuGetErrorName(code, &mut name) } == 0 && !name.is_null();
    let name = if named {
        // SAFETY: the driver's names are static, NUL-terminated strings.
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    } else {
        "an unknown error".to_owned()
    };
    Err(Error {
        call,
        code,
        name,
        details: None,
    })
}

/// The GPU's primary context, made current on this thread. Every other
/// call needs it current on the thread that makes it.
pub struct Context {
    context: *mut c_void,
    device: c_int,
}

impl Context {
    /// GPU `ordinal`'s context: the Jetson has one GPU, 0.
    pub fn new(ordinal: i32) -> Result<Context> {
        let mut device = 0;
        let mut context = ptr::null_mut();
        // SAFETY: each call writes only through the pointer it's given.
        unsafe {
            check("cuInit", cuInit(0))?;
            check("cuDeviceGet", cuDeviceGet(&mut device, ordinal))?;
            check(
                "cuDevicePrimaryCtxRetain",
                cuDevicePrimaryCtxRetain(&mut context, device),
            )?;
            check("cuCtxSetCurrent", cuCtxSetCurrent(context))?;
        }
        Ok(Context { context, device })
    }

    /// The device's memory free and in all, in bytes. A GPU that shares
    /// the machine's memory (`integrated`) has what the kernel says could
    /// be had without swapping, its page cache too, which the driver
    /// counts as used; any other, what the driver counts free.
    pub fn memory(&self) -> Result<(usize, usize)> {
        let (mut free, mut total) = (0, 0);
        // SAFETY: the driver writes the two counts.
        check("cuMemGetInfo", unsafe {
            cuMemGetInfo(&mut free, &mut total)
        })?;
        if self.integrated()? {
            let available = std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.strip_prefix("MemAvailable:"))?
                        .trim()
                        .strip_suffix("kB")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                });
            if let Some(kib) = available {
                free = free.max(kib * 1024);
            }
        }
        Ok((free, total))
    }

    /// Whether the GPU shares the machine's memory, as a Jetson's and a
    /// Spark's do.
    pub fn integrated(&self) -> Result<bool> {
        // CU_DEVICE_ATTRIBUTE_INTEGRATED.
        const INTEGRATED: c_int = 18;
        Ok(self.attribute(INTEGRATED)? != 0)
    }

    fn attribute(&self, attribute: c_int) -> Result<c_int> {
        let mut value = 0;
        // SAFETY: the driver writes the value.
        check("cuDeviceGetAttribute", unsafe {
            cuDeviceGetAttribute(&mut value, attribute, self.device)
        })?;
        Ok(value)
    }

    /// Makes the context current on the calling thread.
    pub fn make_current(&self) -> Result<()> {
        // SAFETY: the context came from the driver and is still retained.
        check("cuCtxSetCurrent", unsafe { cuCtxSetCurrent(self.context) })
    }

    /// Waits for every launch so far to finish.
    pub fn synchronize(&self) -> Result<()> {
        // SAFETY: no arguments.
        check("cuCtxSynchronize", unsafe { cuCtxSynchronize() })
    }
}

/// A point in the GPU's work, marked when every launch before it has
/// run: two of them time what ran between, by the GPU's own clock, with
/// nothing waiting on it in between.
pub struct Event {
    event: *mut c_void,
}

impl Event {
    /// Marks the point the launches so far reach.
    pub fn record(_context: &Context) -> Result<Event> {
        let mut event = ptr::null_mut();
        // SAFETY: the driver writes the event; recording it on the default
        // stream, which every launch here uses, only reads it.
        unsafe {
            check("cuEventCreate", cuEventCreate(&mut event, 0))?;
            let event = Event { event };
            check("cuEventRecord", cuEventRecord(event.event, ptr::null_mut()))?;
            Ok(event)
        }
    }

    /// The milliseconds from `self` to `later`, once the GPU reaches
    /// `later`, which this waits for.
    pub fn until(&self, later: &Event) -> Result<f32> {
        let mut milliseconds = 0.0;
        // SAFETY: both events came from the driver and were recorded.
        unsafe {
            check("cuEventSynchronize", cuEventSynchronize(later.event))?;
            check(
                "cuEventElapsedTime",
                cuEventElapsedTime(&mut milliseconds, self.event, later.event),
            )?;
        }
        Ok(milliseconds)
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the event came from the driver and is destroyed once.
        unsafe { cuEventDestroy(self.event) };
    }
}

/// Compiled kernels, loaded on the GPU.
pub struct Module {
    module: *mut c_void,
}

impl Module {
    /// Loads a cubin: machine code ptxas made for this GPU.
    pub fn load(_context: &Context, cubin: &[u8]) -> Result<Module> {
        let mut module = ptr::null_mut();
        // SAFETY: the driver reads the image, whose length its ELF header
        // gives, and copies it; `cubin` outlives the call.
        check("cuModuleLoadData", unsafe {
            cuModuleLoadData(&mut module, cubin.as_ptr().cast())
        })?;
        Ok(Module { module })
    }

    /// The kernel called `name`.
    pub fn function(&self, name: &'static str) -> Result<Function> {
        let symbol = CString::new(name).expect("kernel names have no NUL");
        let mut function = ptr::null_mut();
        // SAFETY: the module is loaded; the name is NUL-terminated.
        check("cuModuleGetFunction", unsafe {
            cuModuleGetFunction(&mut function, self.module, symbol.as_ptr())
        })?;
        Ok(Function { function, name })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module came from the driver and is unloaded once.
        unsafe { cuModuleUnload(self.module) };
    }
}

/// A kernel in a loaded module. It must not outlive its module.
#[derive(Clone, Copy)]
pub struct Function {
    function: *mut c_void,
    name: &'static str,
}

impl Function {
    fn attribute(self, attribute: c_int) -> Result<c_int> {
        let mut value = 0;
        // SAFETY: the function belongs to the loaded module. The driver
        // writes just one integer through the output pointer.
        check("cuFuncGetAttribute", unsafe {
            cuFuncGetAttribute(&mut value, attribute, self.function)
        })?;
        Ok(value)
    }

    /// Ask the driver to permit up to `wanted` dynamic shared bytes per
    /// block. Return the actual limit so the caller can reject a model
    /// that would exceed it. Each launch still takes only what it needs.
    #[must_use = "check the permitted size before accepting the work"]
    pub fn allow_shared(self, context: &Context, wanted: usize) -> Result<usize> {
        // CUfunction_attribute and CUdevice_attribute in cuda.h.
        const SHARED_SIZE_BYTES: c_int = 1;
        const MAX_DYNAMIC_SHARED_SIZE_BYTES: c_int = 8;
        const MAX_SHARED_MEMORY_PER_BLOCK_OPTIN: c_int = 97;

        let current = self.attribute(MAX_DYNAMIC_SHARED_SIZE_BYTES)?;
        let fixed = self.attribute(SHARED_SIZE_BYTES)?;
        let total = context.attribute(MAX_SHARED_MEMORY_PER_BLOCK_OPTIN)?;
        let requested = shared::limit(wanted, current, fixed, total);
        if requested == current {
            return Ok(current as usize);
        }
        // SAFETY: this function is loaded in the current context. The
        // requested limit accounts for the cubin's static allocation.
        check("cuFuncSetAttribute", unsafe {
            cuFuncSetAttribute(self.function, MAX_DYNAMIC_SHARED_SIZE_BYTES, requested)
        })
        .map_err(|mut error| {
            error.details = Some(format!(
                "{}, shared bytes per block: {requested} dynamic, {fixed} static, {total} available",
                self.name
            ));
            error
        })?;
        Ok(self.attribute(MAX_DYNAMIC_SHARED_SIZE_BYTES)? as usize)
    }
}

/// Memory on the GPU, `len` bytes, freed when dropped.
pub struct Buffer {
    pointer: DevicePointer,
    len: usize,
}

impl Buffer {
    /// `len` bytes on the GPU, not zeroed.
    pub fn new(_context: &Context, len: usize) -> Result<Buffer> {
        Self::allocate(len)
    }

    /// Allocate sequence storage in the same current context as the weights.
    pub fn sibling(&self, len: usize) -> Result<Buffer> {
        Self::allocate(len)
    }

    fn allocate(len: usize) -> Result<Buffer> {
        let mut pointer = 0;
        // SAFETY: the driver writes the device pointer.
        check("cuMemAlloc", unsafe {
            cuMemAlloc(&mut pointer, len.max(1))
        })?;
        Ok(Buffer { pointer, len })
    }

    /// A buffer holding `bytes`.
    pub fn from_bytes(context: &Context, bytes: &[u8]) -> Result<Buffer> {
        let buffer = Buffer::new(context, bytes.len())?;
        buffer.write(0, bytes)?;
        Ok(buffer)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Copy a committed prefix without passing its contents through the host.
    pub fn copy_prefix(&mut self, from: &Buffer, bytes: usize) -> Result<()> {
        assert!(bytes <= self.len && bytes <= from.len);
        // SAFETY: The buffers are disjoint live allocations and both ranges
        // fit. The copy and subsequent kernels use the same default stream.
        check("cuMemcpyDtoD", unsafe {
            cuMemcpyDtoD(self.pointer, from.pointer, bytes)
        })
    }

    /// The device address `offset` bytes in, to pass to a kernel.
    pub fn at(&self, offset: usize) -> u64 {
        assert!(
            offset <= self.len,
            "{offset} is past the buffer's {}",
            self.len
        );
        self.pointer + offset as u64
    }

    /// Copies `bytes` in at `offset`.
    pub fn write(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        assert!(offset + bytes.len() <= self.len, "a write past the buffer");
        // SAFETY: the range is inside the allocation, and `bytes` is
        // readable for its length.
        check("cuMemcpyHtoD", unsafe {
            cuMemcpyHtoD(self.at(offset), bytes.as_ptr().cast(), bytes.len())
        })
    }

    /// Copies bytes out from `offset` into `out`.
    pub fn read(&self, offset: usize, out: &mut [u8]) -> Result<()> {
        assert!(offset + out.len() <= self.len, "a read past the buffer");
        // SAFETY: the range is inside the allocation, and `out` is writable
        // for its length.
        check("cuMemcpyDtoH", unsafe {
            cuMemcpyDtoH(out.as_mut_ptr().cast(), self.at(offset), out.len())
        })
    }

    /// Copies native little-endian floats directly, as in read_floats.
    #[cfg(target_endian = "little")]
    pub fn write_floats(&self, offset: usize, floats: &[f32]) -> Result<()> {
        let bytes = std::mem::size_of_val(floats);
        assert!(
            offset <= self.len && bytes <= self.len - offset,
            "a write past the buffer"
        );
        // SAFETY: the checked destination covers the slice. The source
        // stays borrowed until the synchronous host copy returns.
        check("cuMemcpyHtoD", unsafe {
            cuMemcpyHtoD(self.at(offset), floats.as_ptr().cast(), bytes)
        })
    }

    #[cfg(target_endian = "big")]
    pub fn write_floats(&self, offset: usize, floats: &[f32]) -> Result<()> {
        let bytes: Vec<u8> = floats.iter().flat_map(|f| f.to_le_bytes()).collect();
        self.write(offset, &bytes)
    }

    /// Copies floats out from `offset` into `out`.
    pub fn read_floats(&self, offset: usize, out: &mut [f32]) -> Result<()> {
        let bytes = std::mem::size_of_val(out);
        assert!(offset + bytes <= self.len, "a read past the buffer");
        // SAFETY: the range is inside the allocation, and `out` is writable
        // for `bytes`; any bit pattern is an f32.
        check("cuMemcpyDtoH", unsafe {
            cuMemcpyDtoH(out.as_mut_ptr().cast(), self.at(offset), bytes)
        })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: the pointer came from cuMemAlloc and is freed once.
        unsafe { cuMemFree(self.pointer) };
    }
}

/// A kernel argument, as its parameter is declared in the PTX.
#[derive(Clone, Copy, Debug)]
pub enum Arg {
    /// A `.u64` device address.
    Pointer(u64),
    U32(u32),
    F32(f32),
}

/// Launches `function` on a grid of `grid` blocks of `block` threads, with
/// `shared` bytes of dynamic shared memory, and `args` in the order its
/// parameters are declared. It runs after the launches before it.
pub fn launch(function: Function, grid: u32, block: u32, shared: u32, args: &[Arg]) -> Result<()> {
    launch_grid(function, (grid, 1), block, shared, args)
}

/// As `launch`, on a grid of `grid.0` by `grid.1` blocks: a kernel reads
/// the second as `%ctaid.y`.
pub fn launch_grid(
    function: Function,
    grid: (u32, u32),
    block: u32,
    shared: u32,
    args: &[Arg],
) -> Result<()> {
    // The driver takes a pointer to each argument's value.
    let mut values: Vec<[u8; 8]> = args
        .iter()
        .map(|arg| {
            let mut value = [0; 8];
            match *arg {
                Arg::Pointer(p) => value.copy_from_slice(&p.to_ne_bytes()),
                Arg::U32(n) => value[..4].copy_from_slice(&n.to_ne_bytes()),
                Arg::F32(f) => value[..4].copy_from_slice(&f.to_ne_bytes()),
            }
            value
        })
        .collect();
    let mut pointers: Vec<*mut c_void> = values
        .iter_mut()
        .map(|value| value.as_mut_ptr().cast())
        .collect();
    // SAFETY: each pointer is to a live value of the parameter's size, read
    // by the driver before the call returns; the function is loaded.
    check("cuLaunchKernel", unsafe {
        cuLaunchKernel(
            function.function,
            grid.0,
            grid.1,
            1,
            block,
            1,
            1,
            shared,
            ptr::null_mut(),
            pointers.as_mut_ptr(),
            ptr::null_mut(),
        )
    })
    .map_err(|mut error| {
        // Report the call that returned the error. CUDA can also surface
        // errors from earlier asynchronous work at this point.
        error.details = Some(format!(
            "{}, grid {}x{}, {block} threads per block, {shared} dynamic shared bytes per block",
            function.name, grid.0, grid.1
        ));
        error
    })
}
