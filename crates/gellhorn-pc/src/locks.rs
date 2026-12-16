//! larp's own waits, for the trace ([`crate::trace`]): its locks, condition
//! variables and parked threads (Rust's std on Windows) all block in
//! `WaitOnAddress` and are woken through `WakeByAddressSingle` or
//! `WakeByAddressAll`. With a trace asked for, larp.exe's import slots of
//! the three point at ours, which record a wait or a signal on the address
//! as the title's waits on handles are recorded: the frame's path then
//! follows a contended lock to the thread that let it go.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

use crate::trace::{self, Kind};

type WaitFn = unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32;
type WakeFn = unsafe extern "system" fn(*const c_void);

/// The real `WaitOnAddress`, `WakeByAddressSingle`, `WakeByAddressAll`.
static REAL: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// Points larp.exe's import slots of the three at ours when a trace is asked for.
pub fn install() {
    if !trace::requested() {
        return;
    }
    let names: [&[u8]; 3] = [b"WaitOnAddress\0", b"WakeByAddressSingle\0", b"WakeByAddressAll\0"];
    let ours = [wait as *const () as usize, wake_single as *const () as usize, wake_all as *const () as usize];
    let kernelbase: Vec<u16> = "kernelbase.dll\0".encode_utf16().collect();
    // SAFETY: loaded system modules; larp.exe's own headers, mapped.
    unsafe {
        let module = GetModuleHandleW(kernelbase.as_ptr());
        for (real, name) in REAL.iter().zip(names) {
            // What the loader put in the slots: the export, forwarders followed.
            real.store(GetProcAddress(module, name.as_ptr()).map_or(0, |f| f as usize), Ordering::Relaxed);
        }
        let exe = GetModuleHandleW(std::ptr::null()) as usize;
        let optional = exe + *((exe + 0x3c) as *const u32) as usize + 24;
        // PE32+: the data directories at +112; the import address table is the 13th.
        let (rva, size) = (*((optional + 112 + 12 * 8) as *const u32), *((optional + 112 + 12 * 8 + 4) as *const u32));
        let mut patched = 0;
        for slot in (exe + rva as usize..exe + (rva + size) as usize).step_by(8) {
            let value = *(slot as *const usize);
            if let Some(i) = REAL.iter().position(|r| value != 0 && r.load(Ordering::Relaxed) == value)
                && larp_loader::patch(slot, &value.to_le_bytes(), &ours[i].to_le_bytes()).is_ok()
            {
                patched += 1;
            }
        }
        tracing::info!(patched, "gellhorn: larp's own waits are traced");
    }
}

extern "system" fn wait(address: *const c_void, compare: *const c_void, size: usize, ms: u32) -> i32 {
    // SAFETY: set before the slot pointed here.
    let real: WaitFn = unsafe { std::mem::transmute::<usize, WaitFn>(REAL[0].load(Ordering::Relaxed)) };
    let t0 = trace::stamp();
    // SAFETY: the caller's arguments, passed on.
    let result = unsafe { real(address, compare, size, ms) };
    // Most return at once (the value had changed): those are left out.
    if t0 != 0 {
        let t1 = trace::now();
        if t1 - t0 >= trace::short() {
            trace::record(Kind::Wait, t0, t1, address as u64, u64::from(ms), result as u64, 0);
        }
    }
    result
}

/// A wake, timed before the call: the waiter it wakes returns after it.
fn wake(which: usize, address: *const c_void) {
    let t = trace::stamp();
    // SAFETY: set before the slot pointed here.
    let real: WakeFn = unsafe { std::mem::transmute::<usize, WakeFn>(REAL[which].load(Ordering::Relaxed)) };
    // SAFETY: the caller's argument, passed on.
    unsafe { real(address) };
    trace::record(Kind::Signal, t, t, address as u64, which as u64, 0, 0);
}

extern "system" fn wake_single(address: *const c_void) {
    wake(1, address);
}

extern "system" fn wake_all(address: *const c_void) {
    wake(2, address);
}
