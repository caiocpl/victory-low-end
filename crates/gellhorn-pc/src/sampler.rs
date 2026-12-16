//! The sampler of the process's threads, in the trace's window
//! ([`crate::trace`]): every millisecond, each thread (the title's and
//! larp's, but this one) that ran since its last sample (its cycle count
//! moved) is stopped for a copy
//! of its stack, unwound through the images' unwind tables
//! (`larp_loader::thread_frames`), and written as the start of each
//! function on it, top first, with the time on the trace's counter. So the
//! samples fall on the trace's time line, and `gellhorn-map` can count only
//! those inside the stretches that make the frame's critical path.
//!
//! `<GELLHORN_OUT>.samples.bin`: `b"GSMP"`, version, the counter's
//! frequency; then records, each a u32 tag: 1 a sample (thread id u32, time
//! u64, frames u32, the functions u64 each), 2 a thread (id u32, its start
//! u64), 3 a name (function u64, length u16, UTF-8: `module+offset` and the
//! symbol where there is one), the names last; 4 the sample before's top
//! address itself (u64), for the lines inside a function (`gellhorn-map --at`).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

use crate::trace;

/// Starts the sampler if a trace window is set.
pub fn start() {
    let Some((begin, end)) = trace::window() else {
        return;
    };
    let path = trace::out_path("samples.bin");
    std::thread::Builder::new()
        .name("gellhorn sampler".into())
        .spawn(move || {
            if let Err(e) = sample(&path, begin, end) {
                tracing::warn!("gellhorn: the samples could not be written: {e}");
            }
        })
        .ok();
}

struct Watched {
    handle: HANDLE,
    cycles: u64,
}

fn sample(path: &std::path::Path, begin: u64, end: u64) -> std::io::Result<()> {
    let hz = trace::frequency();
    let tick = hz / 1000;
    while trace::now() < begin {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut out = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(path)?);
    out.write_all(b"GSMP")?;
    out.write_all(&1u32.to_le_bytes())?;
    out.write_all(&hz.to_le_bytes())?;
    let mut watched: HashMap<u32, Watched> = HashMap::new();
    // SAFETY: no state.
    let others: HashSet<u32> = HashSet::from([unsafe { GetCurrentThreadId() }]);
    let mut names: HashSet<u64> = HashSet::new();
    let (mut next, mut refresh, mut samples) = (trace::now(), 0u64, 0u64);
    while trace::now() < end {
        if trace::now() >= refresh {
            refresh = trace::now() + hz / 4;
            for id in larp_loader::thread_ids() {
                if watched.contains_key(&id) || others.contains(&id) {
                    continue;
                }
                // SAFETY: a thread of this process, kept open while watched.
                let handle =
                    unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
                if handle.is_null() {
                    continue;
                }
                let start = larp_loader::thread_start(handle) as u64;
                names.insert(start);
                out.write_all(&2u32.to_le_bytes())?;
                out.write_all(&id.to_le_bytes())?;
                out.write_all(&start.to_le_bytes())?;
                watched.insert(id, Watched { handle, cycles: 0 });
            }
        }
        next += tick;
        let now = trace::now();
        if next > now {
            std::thread::sleep(Duration::from_micros((next - now) * 1_000_000 / hz));
        } else {
            next = now; // behind: no catching up
        }
        for (&id, w) in &mut watched {
            let mut cycles = 0u64;
            // SAFETY: an open handle with query rights.
            unsafe { QueryThreadCycleTime(w.handle, &mut cycles) };
            if cycles == w.cycles {
                continue;
            }
            w.cycles = cycles;
            let t = trace::now();
            let frames = larp_loader::thread_frames(w.handle);
            if frames.is_empty() {
                continue;
            }
            out.write_all(&1u32.to_le_bytes())?;
            out.write_all(&id.to_le_bytes())?;
            out.write_all(&t.to_le_bytes())?;
            out.write_all(&(frames.len() as u32).to_le_bytes())?;
            let top = frames[0];
            for pc in frames {
                let key = larp_loader::function_of(pc).0;
                names.insert(key);
                out.write_all(&key.to_le_bytes())?;
            }
            out.write_all(&4u32.to_le_bytes())?;
            out.write_all(&top.to_le_bytes())?;
            samples += 1;
        }
    }
    for (_, w) in watched {
        // SAFETY: opened above.
        unsafe { CloseHandle(w.handle) };
    }
    for key in names {
        let name = format!("{}{}", larp_loader::locate(key as usize), larp_loader::symbol(key));
        out.write_all(&3u32.to_le_bytes())?;
        out.write_all(&key.to_le_bytes())?;
        out.write_all(&(name.len() as u16).to_le_bytes())?;
        out.write_all(name.as_bytes())?;
    }
    out.flush()?;
    tracing::info!(samples, "gellhorn: samples written");
    Ok(())
}
