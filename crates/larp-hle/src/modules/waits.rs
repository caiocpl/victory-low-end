//! The title's `Sleep`, passed to the host with the call's place in the
//! title noted for the frame's waits (`larp_gpu::framewaits`): its
//! polls sleep where its render thread ends a frame and where one of its
//! pools has run out, and only the place tells those apart.
//!
//! The optional `LARP_WAIT_SPIN_US` setting lets all title-imported non-alertable single-object waits poll briefly
//! before blocking; it has no caller-RVA filter. It is off by default; see the FAQ before enabling it.
//!
//! port-gellhorn: with a trace asked for (`GELLHORN_TRACE`, `gellhorn_pc::trace`), the title's waits on
//! objects, its semaphore releases and event sets are ours too, each timed with its caller, for the
//! frame's critical path: a wait's end follows the last signal of its object.
#![allow(non_snake_case)]

use gellhorn_pc::trace::{self, Kind};

use std::hint::spin_loop;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    WaitForSingleObject as host_wait_for_single_object,
    WaitForSingleObjectEx as host_wait_for_single_object_ex,
};

use crate::{HleModule, hle_export, runtime};

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from(ms: u32, caller: usize) {
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image()
        .and_then(|base| caller.checked_sub(base))
        .unwrap_or(0);
    let t0 = trace::stamp();
    // SAFETY: plain wait.
    larp_gpu::framewaits::title_sleep(place, ms, || unsafe {
        windows_sys::Win32::System::Threading::Sleep(ms)
    });
    if trace::on() {
        trace::record(Kind::Sleep, t0, trace::now(), u64::from(ms), place as u64, 0, 0);
    }
}

/// Maximum spin window accepted from the environment. port-gellhorn: 5 ms,
/// not 200 µs: a Xeon core in a deep C-state takes ~100 µs to wake, and the
/// title's job workers idle half the time with cores to spare.
const MAX_WAIT_SPIN_US: u32 = 5000;

/// The spin window in use (µs): `LARP_WAIT_SPIN_US`, or the current step of
/// `LARP_WAIT_SPIN_AB`.
static SPIN_NOW: AtomicU32 = AtomicU32::new(0);
/// `LARP_WAIT_SPIN_ALERTABLE=1`: alertable waits spin too (an APC queued
/// meanwhile is delivered at the blocking wait, at most a window late).
static SPIN_ALERTABLE: AtomicBool = AtomicBool::new(false);
/// Since the last `LARP_WAIT_SPIN_AB` step: waits, waits a poll satisfied,
/// alertable waits.
static WAIT_STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `LARP_WAIT_SPIN_AB=<µs>,<µs>,...` (port-gellhorn): the spin window steps
/// through the list every 30 s, each step logged with the last one's wait
/// counts, for a same-run A/B of the frame lines.
fn spin_ab() -> Option<Vec<u32>> {
    let list: Vec<u32> = std::env::var("LARP_WAIT_SPIN_AB")
        .ok()?
        .split(',')
        .filter_map(|v| v.trim().parse::<u32>().ok().map(|v| v.min(MAX_WAIT_SPIN_US)))
        .collect();
    (!list.is_empty()).then_some(list)
}

fn start_spin_ab(list: Vec<u32>) {
    std::thread::spawn(move || {
        for (step, &us) in list.iter().cycle().enumerate() {
            let [waits, caught, alertable] = WAIT_STATS.each_ref().map(|s| s.swap(0, Ordering::Relaxed));
            SPIN_NOW.store(us, Ordering::Relaxed);
            tracing::info!(
                "wait spin A/B: {us} µs for the next 30 s (step {step}); the last step's waits {waits}, satisfied \
                 by a poll {caught}, alertable {alertable}"
            );
            std::thread::sleep(Duration::from_secs(30));
        }
    });
}

/// Poll cadence while the title's wait is in its short spin window.
const WAIT_POLL_INTERVAL: Duration = Duration::from_micros(1);

/// Parse the opt-in spin window, keeping malformed values and unset values off.
fn parse_wait_spin_us(raw: Option<&str>) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0)
        .min(MAX_WAIT_SPIN_US)
}

/// The spin window is fixed at module initialization, before title imports are resolved.
fn wait_spin_us() -> u32 {
    static SPIN_US: OnceLock<u32> = OnceLock::new();
    SPIN_US.get_or_init(|| {
        let raw = std::env::var("LARP_WAIT_SPIN_US").ok();
        let requested = raw
            .as_deref()
            .and_then(|value| value.trim().parse::<u32>().ok());
        let spin_us = parse_wait_spin_us(raw.as_deref());

        if let Some(requested) = requested {
            if requested > MAX_WAIT_SPIN_US {
                tracing::warn!(
                    requested_us = requested,
                    max_us = MAX_WAIT_SPIN_US,
                    "LARP_WAIT_SPIN_US was clamped"
                );
            }
        } else if raw.is_some() {
            tracing::warn!("invalid LARP_WAIT_SPIN_US; wait polling remains disabled");
        }

        if spin_us != 0 {
            tracing::info!(
                spin_us,
                "opt-in title wait polling enabled (non-alertable single-object waits)"
            );
        }
        SPIN_NOW.store(spin_us, Ordering::Relaxed);
        SPIN_ALERTABLE.store(std::env::var("LARP_WAIT_SPIN_ALERTABLE").as_deref() == Ok("1"), Ordering::Relaxed);
        spin_us
    });
    SPIN_NOW.load(Ordering::Relaxed)
}

/// Poll a waitable object briefly before making the requested blocking wait.
///
/// A zero-timeout wait is not a peek: if the object is signaled, the call
/// performs the normal acquisition/auto-reset and that result belongs to
/// the caller. Only WAIT_TIMEOUT is safe to retry. If the object is signaled
/// after the last poll, it remains signaled for the final blocking wait.
///
/// A finite timeout can be extended by the spin window plus one in-flight poll;
/// INFINITE remains infinite because internal WAIT_TIMEOUT results are never returned.
#[inline]
fn wait_with_spin(timeout_ms: u32, spin_us: u32, mut wait: impl FnMut(u32) -> u32) -> u32 {
    if timeout_ms == 0 || spin_us == 0 {
        return wait(timeout_ms);
    }

    let deadline = Instant::now() + Duration::from_micros(u64::from(spin_us));
    let mut first_poll = true;
    loop {
        if !first_poll && Instant::now() >= deadline {
            break;
        }
        first_poll = false;

        let result = wait(0);
        if result != WAIT_TIMEOUT {
            WAIT_STATS[1].fetch_add(1, Ordering::Relaxed);
            return result;
        }

        let now = Instant::now();
        if now >= deadline {
            break;
        }

        let next_poll = now + WAIT_POLL_INTERVAL;
        while {
            let now = Instant::now();
            now < next_poll && now < deadline
        } {
            spin_loop();
        }
    }

    wait(timeout_ms)
}

/// Alertable waits are passed straight through so APC delivery remains exactly
/// the host API's responsibility.
#[inline]
fn wait_ex_with_spin(
    timeout_ms: u32,
    spin_us: u32,
    alertable: i32,
    mut wait: impl FnMut(u32, i32) -> u32,
) -> u32 {
    WAIT_STATS[0].fetch_add(1, Ordering::Relaxed);
    if alertable != 0 {
        WAIT_STATS[2].fetch_add(1, Ordering::Relaxed);
        if !SPIN_ALERTABLE.load(Ordering::Relaxed) {
            return wait(timeout_ms, alertable);
        }
    }

    wait_with_spin(timeout_ms, spin_us, |timeout| wait(timeout, alertable))
}

/// The title's WaitForSingleObject, with the optional poll-before-block
/// path; the caller's address goes to the trace.
#[unsafe(naked)]
extern "system" fn WaitForSingleObject(_handle: HANDLE, _timeout_ms: u32) -> u32 {
    core::arch::naked_asm!("mov r8, [rsp]", "jmp {from}", from = sym wait_from)
}

extern "system" fn wait_from(handle: HANDLE, timeout_ms: u32, caller: usize) -> u32 {
    WAIT_STATS[0].fetch_add(1, Ordering::Relaxed);
    let t0 = trace::stamp();
    let result = wait_with_spin(timeout_ms, wait_spin_us(), |timeout| unsafe {
        host_wait_for_single_object(handle, timeout)
    });
    if trace::on() {
        let r = u64::from(result);
        trace::record(Kind::Wait, t0, trace::now(), handle as u64, u64::from(timeout_ms), r, caller as u64);
    }
    result
}

/// The title's WaitForSingleObjectEx; alertable waits are never polled.
#[unsafe(naked)]
extern "system" fn WaitForSingleObjectEx(_handle: HANDLE, _timeout_ms: u32, _alertable: i32) -> u32 {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym wait_ex_from)
}

extern "system" fn wait_ex_from(handle: HANDLE, timeout_ms: u32, alertable: i32, caller: usize) -> u32 {
    let t0 = trace::stamp();
    let result = wait_ex_with_spin(
        timeout_ms,
        wait_spin_us(),
        alertable,
        |timeout, alertable| unsafe { host_wait_for_single_object_ex(handle, timeout, alertable) },
    );
    if trace::on() {
        let r = u64::from(result);
        trace::record(Kind::Wait, t0, trace::now(), handle as u64, u64::from(timeout_ms), r, caller as u64);
    }
    result
}

/// The title's WaitForMultipleObjects, traced (no caller: its fifth
/// argument's place on the stack is the caller's).
extern "system" fn WaitForMultipleObjects(count: u32, handles: *const HANDLE, all: i32, timeout_ms: u32) -> u32 {
    let t0 = trace::stamp();
    // SAFETY: the title's arguments, passed on.
    let result = unsafe {
        windows_sys::Win32::System::Threading::WaitForMultipleObjects(count, handles, all, timeout_ms)
    };
    if trace::on() && count > 0 && !handles.is_null() {
        let which = result.wrapping_sub(windows_sys::Win32::Foundation::WAIT_OBJECT_0);
        // SAFETY: the title passes `count` handles.
        let handle = unsafe { *handles.add(if which < count { which as usize } else { 0 }) };
        let packed = u64::from(result) | u64::from(count) << 32 | u64::from(all != 0) << 48;
        trace::record(Kind::WaitMany, t0, trace::now(), handle as u64, u64::from(timeout_ms), packed, 0);
    }
    result
}

/// The title's ReleaseSemaphore, its time taken before the release (a
/// waiter it wakes returns after it).
#[unsafe(naked)]
extern "system" fn ReleaseSemaphore(_handle: HANDLE, _count: i32, _previous: *mut i32) -> i32 {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym release_from)
}

extern "system" fn release_from(handle: HANDLE, count: i32, previous: *mut i32, caller: usize) -> i32 {
    let t = trace::stamp();
    // SAFETY: the title's arguments, passed on.
    let ok = unsafe { windows_sys::Win32::System::Threading::ReleaseSemaphore(handle, count, previous) };
    trace::record(Kind::Signal, t, t, handle as u64, count as u64, 0, caller as u64);
    ok
}

/// The title's SetEvent, timed as [`ReleaseSemaphore`].
#[unsafe(naked)]
extern "system" fn SetEvent(_handle: HANDLE) -> i32 {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym set_event_from)
}

extern "system" fn set_event_from(handle: HANDLE, caller: usize) -> i32 {
    let t = trace::stamp();
    // SAFETY: the title's argument, passed on.
    let ok = unsafe { windows_sys::Win32::System::Threading::SetEvent(handle) };
    trace::record(Kind::Signal, t, t, handle as u64, 0, 0, caller as u64);
    ok
}

pub(crate) fn module() -> HleModule {
    let mut exports = vec![hle_export!(Sleep)];
    // Do not install wait hooks at all unless explicitly enabled. The default
    // path therefore adds no per-wait branch or atomic read.
    let ab = spin_ab();
    let traced = trace::requested();
    if wait_spin_us() != 0 || ab.is_some() || traced {
        exports.push(hle_export!(WaitForSingleObject));
        exports.push(hle_export!(WaitForSingleObjectEx));
    }
    if traced {
        exports.push(hle_export!(WaitForMultipleObjects));
        exports.push(hle_export!(ReleaseSemaphore));
        exports.push(hle_export!(SetEvent));
    }
    if let Some(list) = ab {
        start_spin_ab(list);
    }

    HleModule {
        name: "waits",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"],
        exports,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, ReleaseMutex, SetEvent,
    };

    #[test]
    fn spin_setting_is_off_by_default_and_bounded() {
        assert_eq!(parse_wait_spin_us(None), 0);
        assert_eq!(parse_wait_spin_us(Some("0")), 0);
        assert_eq!(parse_wait_spin_us(Some(" 50 ")), 50);
        assert_eq!(parse_wait_spin_us(Some("200")), 200);
        assert_eq!(parse_wait_spin_us(Some("5001")), MAX_WAIT_SPIN_US);
        assert_eq!(parse_wait_spin_us(Some("not-a-number")), 0);
    }

    #[test]
    fn signaled_poll_result_is_returned_without_a_second_wait() {
        let mut calls = Vec::new();
        let result = wait_with_spin(100, 50, |timeout| {
            calls.push(timeout);
            WAIT_OBJECT_0
        });

        assert_eq!(result, WAIT_OBJECT_0);
        assert_eq!(calls, [0]);
    }

    #[test]
    fn zero_timeout_is_not_extended_by_the_spin_window() {
        let mut calls = Vec::new();
        let result = wait_with_spin(0, 50, |timeout| {
            calls.push(timeout);
            WAIT_TIMEOUT
        });

        assert_eq!(result, WAIT_TIMEOUT);
        assert_eq!(calls, [0]);
    }

    #[test]
    fn disabled_spin_uses_the_original_timeout_once() {
        let mut calls = Vec::new();
        let result = wait_with_spin(17, 0, |timeout| {
            calls.push(timeout);
            WAIT_TIMEOUT
        });

        assert_eq!(result, WAIT_TIMEOUT);
        assert_eq!(calls, [17]);
    }

    #[test]
    fn final_wait_keeps_the_callers_original_timeout() {
        for original_timeout in [17, u32::MAX] {
            let mut calls = Vec::new();
            let result = wait_with_spin(original_timeout, 1, |timeout| {
                calls.push(timeout);
                if timeout == 0 {
                    WAIT_TIMEOUT
                } else {
                    WAIT_OBJECT_0
                }
            });

            assert_eq!(result, WAIT_OBJECT_0);
            assert_eq!(calls.first(), Some(&0));
            assert_eq!(calls.last(), Some(&original_timeout));
        }
    }

    #[test]
    fn non_timeout_statuses_are_returned_without_retrying() {
        for status in [0x80, u32::MAX] {
            let mut calls = 0;
            let result = wait_with_spin(17, 50, |_| {
                calls += 1;
                status
            });

            assert_eq!(result, status);
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn alertable_waits_bypass_polling() {
        let mut calls = Vec::new();
        let result = wait_ex_with_spin(17, 50, 1, |timeout, alertable| {
            calls.push((timeout, alertable));
            WAIT_TIMEOUT
        });

        assert_eq!(result, WAIT_TIMEOUT);
        assert_eq!(calls, [(17, 1)]);
    }

    #[test]
    fn auto_reset_event_poll_consumes_the_signal_exactly_once() {
        // SAFETY: create and close an event owned by this test.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        assert!(!event.is_null());
        // SAFETY: event is valid and owned by this test.
        assert_ne!(unsafe { SetEvent(event) }, 0);

        let result = wait_ex_with_spin(u32::MAX, 50, 0, |timeout, alertable| unsafe {
            host_wait_for_single_object_ex(event, timeout, alertable)
        });
        assert_eq!(result, WAIT_OBJECT_0);

        // The successful poll was the caller's wait and consumed the auto-reset
        // signal; it must not be consumed a second time.
        // SAFETY: event remains valid until CloseHandle below.
        assert_eq!(
            unsafe { host_wait_for_single_object(event, 0) },
            WAIT_TIMEOUT
        );
        // SAFETY: close the handle created above.
        assert_ne!(unsafe { CloseHandle(event) }, 0);
    }

    #[test]
    fn abandoned_mutex_result_is_returned_and_ownership_is_granted_once() {
        // SAFETY: create and close a mutex owned by this test.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, std::ptr::null()) };
        assert!(!mutex.is_null());

        let mutex_handle = mutex as usize;
        let owner = std::thread::spawn(move || {
            // SAFETY: the parent keeps the mutex handle open until this thread joins.
            assert_eq!(
                unsafe { host_wait_for_single_object(mutex_handle as HANDLE, u32::MAX) },
                WAIT_OBJECT_0
            );
            // Exiting while owning the mutex deliberately makes it abandoned.
        });
        owner.join().expect("mutex owner thread");

        let mut calls = Vec::new();
        let result = wait_ex_with_spin(1_000, 50, 0, |timeout, alertable| {
            calls.push(timeout);
            // SAFETY: the mutex remains valid and is not owned by another thread.
            unsafe { host_wait_for_single_object_ex(mutex, timeout, alertable) }
        });

        assert_eq!(result, 0x80); // WAIT_ABANDONED_0
        assert_eq!(calls, [0]);
        // SAFETY: WAIT_ABANDONED granted ownership to this thread.
        assert_ne!(unsafe { ReleaseMutex(mutex) }, 0);
        // SAFETY: close the mutex created above.
        assert_ne!(unsafe { CloseHandle(mutex) }, 0);
    }

    #[test]
    fn signal_after_the_spin_window_is_seen_by_the_final_wait() {
        // SAFETY: create an event shared with the signaling test thread.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        assert!(!event.is_null());

        let signal_handle = event as usize;
        let signaler = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            // SAFETY: the parent keeps the event alive until this thread joins.
            assert_ne!(unsafe { SetEvent(signal_handle as HANDLE) }, 0);
        });

        let result = wait_ex_with_spin(1_000, 50, 0, |timeout, alertable| unsafe {
            host_wait_for_single_object_ex(event, timeout, alertable)
        });
        assert_eq!(result, WAIT_OBJECT_0);
        signaler.join().expect("event signaler thread");

        // SAFETY: close the handle created above after the signaler has joined.
        assert_ne!(unsafe { CloseHandle(event) }, 0);
    }
}
