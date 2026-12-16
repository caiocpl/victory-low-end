//! Who holds the process's heap (build feature `memsites`, never in a
//! release). A global allocator over the system's keeps, for every block of
//! [`MIN`] bytes and more, the call stack that made it; the heap calls of
//! the card's driver and of D3D12's runtime ([`WATCHED`], through their
//! import tables, in this process only) are kept the same way, every block,
//! the stack for those of [`MIN`] and more. Once a minute it logs each
//! one's bytes alive and the stacks holding the most. What the title takes,
//! D3D12's heaps and other modules' own allocations are not here.
//!
//! Its own cost: a stack capture per block kept with one, and the table of
//! blocks, 64 MB committed at the first one (a private allocation of 64 MB
//! in the memory map).

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Duration;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    VirtualProtect,
};

/// Rust's blocks under this are counted, not kept; a watched module's are
/// kept without their stack.
const MIN: usize = 4 << 10;
/// Return addresses kept of a stack.
const FRAMES: usize = 24;
/// Distinct stacks. Slot 0 counts what found no room; slot `1 + m` a
/// watched module's blocks under [`MIN`].
const SITES: usize = 1 << 14;
/// Blocks kept at once.
const BLOCKS: usize = 1 << 22;
/// How far a block's place is looked for from its hash.
const PROBE: usize = 4096;
/// A place whose block was released.
const GONE: u64 = u64::MAX;
/// The modules whose heap calls are kept: who made a block is 0 for Rust,
/// `1 + its index` for these.
const WATCHED: [&[u8]; 2] = [b"amdxc64.dll\0", b"D3D12Core.dll\0"];
const FIRST_HASHED: usize = 1 + WATCHED.len();

struct Site {
    key: AtomicU64,
    bytes: AtomicU64,
    blocks: AtomicU64,
    frames: [AtomicUsize; FRAMES],
}

impl Site {
    const fn new() -> Self {
        Site { key: AtomicU64::new(0), bytes: AtomicU64::new(0), blocks: AtomicU64::new(0), frames: [const { AtomicUsize::new(0) }; FRAMES] }
    }
}

static SITE: [Site; SITES] = [const { Site::new() }; SITES];
/// Bytes and count of Rust's blocks under [`MIN`].
static SMALL: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// Bytes alive by who made them (Rust's kept blocks, then each watched module's).
static BY: [AtomicU64; 1 + WATCHED.len()] = [const { AtomicU64::new(0) }; 1 + WATCHED.len()];
/// Each place: a block's address (0 never used, [`GONE`]) and who made it,
/// its site and size (`who << 62 | site << 40 | size`).
static TABLE: AtomicPtr<[AtomicU64; 2]> = AtomicPtr::new(std::ptr::null_mut());

fn table() -> &'static [[AtomicU64; 2]] {
    let mut at = TABLE.load(Acquire);
    if at.is_null() {
        // SAFETY: a fresh allocation of our own, zeroed by the system.
        let made: *mut [AtomicU64; 2] =
            unsafe { VirtualAlloc(std::ptr::null(), BLOCKS * 16, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast();
        if made.is_null() {
            return &[];
        }
        at = match TABLE.compare_exchange(std::ptr::null_mut(), made, AcqRel, Acquire) {
            Ok(_) => made,
            Err(other) => {
                // SAFETY: ours, never handed out.
                unsafe { VirtualFree(made.cast(), 0, MEM_RELEASE) };
                other
            }
        };
    }
    // SAFETY: BLOCKS places of two atomics, alive for the process.
    unsafe { std::slice::from_raw_parts(at, BLOCKS) }
}

fn start_of(address: u64) -> usize {
    (address.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as usize % BLOCKS
}

fn site(frames: &[*mut c_void]) -> usize {
    let key = frames.iter().fold(0xcbf2_9ce4_8422_2325u64, |k, f| (k ^ *f as u64).wrapping_mul(0x100_0000_01b3)) | 1;
    let span = SITES - FIRST_HASHED;
    let mut i = key as usize % span;
    for _ in 0..64 {
        let s = &SITE[FIRST_HASHED + i];
        let had = s.key.load(Relaxed);
        if had == key {
            return FIRST_HASHED + i;
        }
        if had == 0 {
            match s.key.compare_exchange(0, key, Relaxed, Relaxed) {
                Ok(_) => {
                    for (to, f) in s.frames.iter().zip(frames) {
                        to.store(*f as usize, Relaxed);
                    }
                    return FIRST_HASHED + i;
                }
                Err(other) if other == key => return FIRST_HASHED + i,
                Err(_) => {}
            }
        }
        i = (i + 1) % span;
    }
    0
}

/// Keeps a block `who` made; `stack` takes its call stack.
fn made(at: *mut c_void, size: usize, who: usize, stack: bool) {
    let mut s = if stack {
        let mut frames = [std::ptr::null_mut::<c_void>(); FRAMES];
        // SAFETY: room for FRAMES addresses; no hash asked for.
        let n = unsafe { RtlCaptureStackBackTrace(2, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
        site(&frames[..n])
    } else {
        who
    };
    let places = table();
    let address = at as u64;
    let mut placed = false;
    if !places.is_empty() {
        let mut i = start_of(address);
        for _ in 0..PROBE {
            let had = places[i][0].load(Relaxed);
            if (had == 0 || had == GONE) && places[i][0].compare_exchange(had, address, Acquire, Relaxed).is_ok() {
                places[i][1].store((who as u64) << 62 | (s as u64) << 40 | size as u64, Release);
                placed = true;
                break;
            }
            i = (i + 1) % BLOCKS;
        }
    }
    if !placed {
        s = 0;
    }
    SITE[s].bytes.fetch_add(size as u64, Relaxed);
    SITE[s].blocks.fetch_add(1, Relaxed);
    if placed {
        BY[who].fetch_add(size as u64, Relaxed);
    }
}

/// Lets go of a kept block; nothing if it was not kept.
fn released(at: *mut c_void) {
    let places = table();
    let address = at as u64;
    if places.is_empty() {
        return;
    }
    let mut i = start_of(address);
    for _ in 0..PROBE {
        let had = places[i][0].load(Acquire);
        if had == address {
            let what = places[i][1].load(Acquire);
            places[i][0].store(GONE, Release);
            let (who, s, size) = ((what >> 62) as usize, (what >> 40 & 0x3f_ffff) as usize, what & 0xff_ffff_ffff);
            SITE[s].bytes.fetch_sub(size, Relaxed);
            SITE[s].blocks.fetch_sub(1, Relaxed);
            BY[who].fetch_sub(size, Relaxed);
            return;
        }
        if had == 0 {
            return;
        }
        i = (i + 1) % BLOCKS;
    }
}

fn rust_made(at: *mut u8, size: usize) {
    if size < MIN {
        SMALL[0].fetch_add(size as u64, Relaxed);
        SMALL[1].fetch_add(1, Relaxed);
    } else {
        made(at.cast(), size, 0, true);
    }
}

fn rust_released(at: *mut u8, size: usize) {
    if size < MIN {
        SMALL[0].fetch_sub(size as u64, Relaxed);
        SMALL[1].fetch_sub(1, Relaxed);
    } else {
        released(at.cast());
    }
}

struct Sites;

// SAFETY: every call goes to the system's allocator unchanged; the tables
// beside it take no memory from it.
unsafe impl GlobalAlloc for Sites {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { System.alloc(layout) };
        if !at.is_null() {
            rust_made(at, layout.size());
        }
        at
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { System.alloc_zeroed(layout) };
        if !at.is_null() {
            rust_made(at, layout.size());
        }
        at
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        rust_released(at, layout.size());
        // SAFETY: the caller's contract, passed on.
        unsafe { System.dealloc(at, layout) };
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // The old block's place goes while `at` is still ours.
        rust_released(at, layout.size());
        // SAFETY: the caller's contract, passed on.
        let moved = unsafe { System.realloc(at, layout, size) };
        if moved.is_null() {
            rust_made(at, layout.size());
        } else {
            rust_made(moved, size);
        }
        moved
    }
}

#[global_allocator]
static HEAP: Sites = Sites;

/// The real heap calls of each watched module: HeapAlloc, HeapFree, HeapReAlloc.
static REAL: [[AtomicUsize; 3]; WATCHED.len()] = [const { [const { AtomicUsize::new(0) }; 3] }; WATCHED.len()];
type Alloc = unsafe extern "system" fn(HANDLE, u32, usize) -> *mut c_void;
type Free = unsafe extern "system" fn(HANDLE, u32, *mut c_void) -> i32;
type ReAlloc = unsafe extern "system" fn(HANDLE, u32, *mut c_void, usize) -> *mut c_void;

fn watched_made(m: usize, at: *mut c_void, size: usize) {
    if !at.is_null() {
        made(at, size, 1 + m, size >= MIN);
    }
}

macro_rules! calls {
    ($m:literal, $alloc:ident, $free:ident, $realloc:ident) => {
        unsafe extern "system" fn $alloc(heap: HANDLE, flags: u32, size: usize) -> *mut c_void {
            // SAFETY: the module's own HeapAlloc, stored before this was put in its slot.
            let at = unsafe { std::mem::transmute::<usize, Alloc>(REAL[$m][0].load(Relaxed))(heap, flags, size) };
            watched_made($m, at, size);
            at
        }
        unsafe extern "system" fn $free(heap: HANDLE, flags: u32, at: *mut c_void) -> i32 {
            if !at.is_null() {
                released(at);
            }
            // SAFETY: the module's own HeapFree.
            unsafe { std::mem::transmute::<usize, Free>(REAL[$m][1].load(Relaxed))(heap, flags, at) }
        }
        unsafe extern "system" fn $realloc(heap: HANDLE, flags: u32, at: *mut c_void, size: usize) -> *mut c_void {
            // SAFETY: the module's own HeapReAlloc.
            let moved = unsafe { std::mem::transmute::<usize, ReAlloc>(REAL[$m][2].load(Relaxed))(heap, flags, at, size) };
            if !moved.is_null() {
                released(at);
                watched_made($m, moved, size);
            }
            moved
        }
    };
}
calls!(0, alloc0, free0, realloc0);
calls!(1, alloc1, free1, realloc1);

/// Puts our calls in the import slots of `module`'s HeapAlloc, HeapFree and
/// HeapReAlloc from KERNEL32; how many it put.
///
/// # Safety
/// `base` is a loaded image's base.
unsafe fn hook(base: usize, m: usize, calls: [usize; 3]) -> usize {
    let read = |at: usize| -> u32 { unsafe { (at as *const u32).read_unaligned() } };
    let nt = base + read(base + 0x3c) as usize;
    let imports = read(nt + 24 + 120) as usize;
    if imports == 0 {
        return 0;
    }
    let mut put = 0;
    let mut d = base + imports;
    while read(d + 12) != 0 {
        let name = base + read(d + 12) as usize;
        // SAFETY: a name the loader read, ending in a 0.
        let dll = unsafe { std::ffi::CStr::from_ptr(name as *const i8) }.to_bytes();
        if dll.eq_ignore_ascii_case(b"KERNEL32.dll") {
            let (names, slots) = (base + read(d) as usize, base + read(d + 16) as usize);
            let mut i = 0;
            loop {
                // SAFETY: the lookup table ends with a 0 entry.
                let entry = unsafe { ((names + i * 8) as *const u64).read() };
                if entry == 0 {
                    break;
                }
                if entry >> 63 == 0 {
                    // SAFETY: an import by name: a hint of 2 bytes, then the name.
                    let symbol = unsafe { std::ffi::CStr::from_ptr((base + entry as usize + 2) as *const i8) }.to_bytes();
                    let which = [&b"HeapAlloc"[..], b"HeapFree", b"HeapReAlloc"].iter().position(|s| *s == symbol);
                    if let Some(k) = which {
                        let slot = (slots + i * 8) as *mut usize;
                        let mut old: PAGE_PROTECTION_FLAGS = 0;
                        // SAFETY: the module's own import slot, made writable for one store.
                        unsafe {
                            REAL[m][k].store(slot.read_volatile(), Relaxed);
                            if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) != 0 {
                                slot.write_volatile(calls[k]);
                                VirtualProtect(slot.cast(), 8, old, &mut old);
                                put += 1;
                            }
                        }
                    }
                }
                i += 1;
            }
        }
        d += 20;
    }
    put
}

/// Starts the watch of the modules and the minute's line.
pub fn start() {
    std::thread::Builder::new()
        .name("gellhorn memsites".into())
        .spawn(|| {
            let at = |f: *const ()| f as usize;
            let calls: [[usize; 3]; WATCHED.len()] = [
                [at(alloc0 as *const ()), at(free0 as *const ()), at(realloc0 as *const ())],
                [at(alloc1 as *const ()), at(free1 as *const ()), at(realloc1 as *const ())],
            ];
            let mut hooked = [false; WATCHED.len()];
            let mut ticks = 0u64;
            loop {
                for (m, name) in WATCHED.iter().enumerate() {
                    if !hooked[m] {
                        // SAFETY: a name ending in a 0.
                        let base = unsafe { GetModuleHandleA(name.as_ptr()) } as usize;
                        if base != 0 {
                            hooked[m] = true;
                            // SAFETY: a loaded image's base.
                            let put = unsafe { hook(base, m, calls[m]) };
                            tracing::info!("gellhorn memsites: {} heap calls of {} watched", put, String::from_utf8_lossy(&name[..name.len() - 1]));
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
                ticks += 1;
                if ticks.is_multiple_of(1200) {
                    report();
                }
            }
        })
        .ok();
}

fn name(f: usize) -> String {
    let symbol = larp_loader::symbol(f as u64);
    if symbol.is_empty() { larp_loader::locate(f) } else { symbol.trim().to_owned() }
}

fn report() {
    let mut live: Vec<(u64, u64, usize)> = SITE
        .iter()
        .enumerate()
        .skip(FIRST_HASHED)
        .filter_map(|(i, s)| {
            let bytes = s.bytes.load(Relaxed);
            (bytes > 0 && bytes < 1 << 50).then(|| (bytes, s.blocks.load(Relaxed), i))
        })
        .collect();
    live.sort_unstable_by_key(|l| std::cmp::Reverse(l.0));
    let mb = |b: &AtomicU64| b.load(Relaxed) >> 20;
    tracing::info!(
        "gellhorn memsites: alive, MB: Rust's blocks of {} KiB and more {} (smaller {} in {} blocks), amdxc64.dll {} (blocks under {} KiB {}), D3D12Core.dll {} ({}); not kept for want of room {}",
        MIN >> 10,
        mb(&BY[0]),
        mb(&SMALL[0]),
        SMALL[1].load(Relaxed),
        mb(&BY[1]),
        MIN >> 10,
        mb(&SITE[1].bytes),
        mb(&BY[2]),
        mb(&SITE[2].bytes),
        mb(&SITE[0].bytes)
    );
    for (rank, &(bytes, blocks, i)) in live.iter().take(40).enumerate() {
        let frames: Vec<usize> = SITE[i].frames.iter().map(|f| f.load(Relaxed)).filter(|&f| f != 0).collect();
        let first: Vec<String> = frames.iter().take(2).map(|&f| name(f)).collect();
        let ours: Vec<String> = frames.iter().map(|&f| name(f)).filter(|n| n.starts_with("larp.exe")).take(4).collect();
        tracing::info!("gellhorn memsites #{rank}: {} MB in {blocks} blocks: {} .. {}", bytes >> 20, first.join(" < "), ours.join(" < "));
    }
}
