//! The trace of the title's frame (`GELLHORN_TRACE=<start s>,<seconds>`):
//! every wait, signal, sleep and job of the title's threads, and every
//! frame event and present, timed with the performance counter, for the
//! seconds of a window after the process started. Off unless set; off, each
//! instrumented call pays one relaxed load.
//!
//! The title's threads write into one ring of 64-byte slots without a lock
//! and without allocating ([`record`]); a thread of ours drains the ring to
//! `<GELLHORN_OUT>.trace.bin` every 20 ms. A writer never waits: when the
//! drain falls a whole ring behind, the oldest events are lost and counted.
//!
//! The file: a header (`b"GTRC"`, version, the counter's frequency, the
//! title image's base and size, the window's start and end on the counter,
//! the wall clock in Unix nanoseconds and the counter read with it), then
//! records of seven u64: `kind | thread << 32`, `t0`, `t1`, `a`, `b`, `c`,
//! `d`, as [`Kind`] says. The last record is [`Kind::End`].
//! `gellhorn-map` reads it.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering, fence};
use std::time::Duration;

use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

/// What a record is, and what its fields hold (`t0`, `t1`, `a`, `b`, `c`, `d`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A wait on one object: entry, return, the handle, the time-out in ms,
    /// the result, the caller's address.
    Wait = 1,
    /// A wait on several: entry, return, the handle that ended it (the
    /// first when none did), the time-out, `result | count << 32 | all << 48`, 0.
    WaitMany = 2,
    /// `ReleaseSemaphore` or `SetEvent`: the call's entry twice, the
    /// handle, the count (0 for an event), 1 when larp sets the event for a
    /// fence the card reached (else 0), the caller's address.
    Signal = 3,
    /// `Sleep`: entry, return, the ms, the place (offset in the image), 0, 0.
    Sleep = 4,
    /// One job run by a worker: start, end, the job's function, its node,
    /// its result (`al`: done), 0.
    Job = 5,
    /// The title's present (the D3D12.X call's entry): the time twice,
    /// the frame number, the draws since the present before, the
    /// stepper's arm ([`arm`]), 0.
    Present = 7,
    /// A wait for a frame event of larp's clock: entry, return, the kind
    /// (0 origin, 1 vblank, 2 flip), the time-out in ms, the frame, 0.
    FrameWait = 8,
    /// The last record: the drain's end twice, events lost, events written, 0, 0.
    End = 10,
}

const SLOTS: usize = 1 << 19;
const MASK: u64 = SLOTS as u64 - 1;

/// A slot: its sequence (`2 * index + 1` while written, `+ 2` once
/// written) and the record.
#[repr(C, align(64))]
struct Slot {
    seq: AtomicU64,
    words: [AtomicU64; 7],
}

static RING: AtomicPtr<Slot> = AtomicPtr::new(std::ptr::null_mut());
static HEAD: AtomicU64 = AtomicU64::new(0);
static ON: AtomicBool = AtomicBool::new(false);
static IMAGE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// The stepper (`GELLHORN_STEP=<seconds>[,<arms>]`, or `<seconds>,<arm>,<arm>,...`
/// for chosen arms, up to thirty-two): its period on the counter (0 without it),
/// its count of arms, the arms, and the arm now.
static STEP: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(2)];
static ARMS: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
static ARM: AtomicU64 = AtomicU64::new(0);
/// 20 µs on the counter: a wait that short did not block (`gellhorn-map`
/// counts it as running), so the busiest waits leave it out ([`short`]).
static SHORT: AtomicU64 = AtomicU64::new(0);

/// 20 µs on the counter, once [`start`] has run.
#[inline(always)]
pub fn short() -> u64 {
    SHORT.load(Ordering::Relaxed)
}
/// The window on the counter, once [`start`] has read it (0 until then).
static WINDOW: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether events are recorded now.
#[inline(always)]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The performance counter.
#[inline(always)]
pub fn now() -> u64 {
    let mut t = 0i64;
    // SAFETY: writes one i64.
    unsafe { QueryPerformanceCounter(&mut t) };
    t as u64
}

/// The counter while recording, else 0 with no read: for a start time taken
/// on a path that runs with the trace off ([`record`] drops a record whose
/// start is 0).
#[inline(always)]
pub fn stamp() -> u64 {
    if on() { now() } else { 0 }
}

/// The counter's ticks a second.
pub fn frequency() -> u64 {
    let mut f = 0i64;
    // SAFETY: writes one i64.
    unsafe { QueryPerformanceFrequency(&mut f) };
    f.max(1) as u64
}

/// The window on the counter, `(start, end)`, if one is set.
pub fn window() -> Option<(u64, u64)> {
    let start = WINDOW[0].load(Ordering::Acquire);
    (start != 0).then(|| (start, WINDOW[1].load(Ordering::Acquire)))
}

/// The stepper's arm now: 0, every change of ours on, without a stepper;
/// with one, each arm a set of changes turned off by its readers, so one
/// boot measures them all against each other, in the same scene.
#[inline(always)]
pub fn arm() -> u64 {
    ARM.load(Ordering::Relaxed)
}

/// At each present (`t`, a [`stamp`]): with a stepper, the arm moves on every
/// period from the trace window's start, and keeps the last after it.
pub fn step(t: u64) {
    let period = STEP[0].load(Ordering::Relaxed);
    let begin = WINDOW[0].load(Ordering::Relaxed);
    if period == 0 || t < begin || t == 0 {
        return;
    }
    let arm = ARMS[((t - begin) / period % STEP[1].load(Ordering::Relaxed)) as usize].load(Ordering::Relaxed);
    if ARM.swap(arm, Ordering::Relaxed) != arm {
        tracing::info!(arm, "gellhorn: stepper arm");
    }
}

/// Whether `GELLHORN_TRACE` asks for a trace (read before anything starts:
/// what is installed only for the trace looks here).
pub fn requested() -> bool {
    parse(std::env::var("GELLHORN_TRACE").ok().as_deref()).is_some()
}

/// `<start s>,<seconds>`: both positive, the start at most an hour.
fn parse(raw: Option<&str>) -> Option<(f64, f64)> {
    let (start, length) = raw?.split_once(',')?;
    let (start, length) = (start.trim().parse::<f64>().ok()?, length.trim().parse::<f64>().ok()?);
    ((0.0..=3600.0).contains(&start) && length > 0.0 && length <= 600.0).then_some((start, length))
}

/// The title image's place, for the readers of the trace.
pub fn set_image(base: usize, size: usize) {
    IMAGE[0].store(base as u64, Ordering::Relaxed);
    IMAGE[1].store(size as u64, Ordering::Relaxed);
}

/// The title image's base and size (0 before [`set_image`]).
pub fn image() -> (u64, u64) {
    (IMAGE[0].load(Ordering::Relaxed), IMAGE[1].load(Ordering::Relaxed))
}

/// Where the instruments write: `<GELLHORN_OUT>.<what>`, `gellhorn.<what>`
/// in the working folder without it.
pub fn out_path(what: &str) -> std::path::PathBuf {
    let prefix = std::env::var("GELLHORN_OUT").unwrap_or_else(|_| "gellhorn".into());
    format!("{prefix}.{what}").into()
}

/// One event of this thread; none for a start of 0 (a [`stamp`] taken
/// before the window opened).
#[inline]
pub fn record(kind: Kind, t0: u64, t1: u64, a: u64, b: u64, c: u64, d: u64) {
    if !on() || t0 == 0 {
        return;
    }
    let ring = RING.load(Ordering::Acquire);
    if ring.is_null() {
        return;
    }
    // SAFETY: no state.
    let thread = u64::from(unsafe { GetCurrentThreadId() });
    let index = HEAD.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the ring is SLOTS slots, leaked, never freed.
    let slot = unsafe { &*ring.add((index & MASK) as usize) };
    slot.seq.store(2 * index + 1, Ordering::Relaxed);
    fence(Ordering::Release);
    for (word, value) in slot.words.iter().zip([kind as u64 | thread << 32, t0, t1, a, b, c, d]) {
        word.store(value, Ordering::Relaxed);
    }
    slot.seq.store(2 * index + 2, Ordering::Release);
}

/// Reads `GELLHORN_TRACE` and, if set, makes the ring and starts the
/// drain: recording from `start` seconds after now for `seconds`.
pub fn start() {
    let Some((start, length)) = parse(std::env::var("GELLHORN_TRACE").ok().as_deref()) else {
        return;
    };
    let hz = frequency();
    SHORT.store(hz / 50_000, Ordering::Relaxed);
    let begin = now() + (start * hz as f64) as u64;
    let end = begin + (length * hz as f64) as u64;
    WINDOW[1].store(end, Ordering::Release);
    WINDOW[0].store(begin, Ordering::Release);
    if let Some((seconds, arms)) = std::env::var("GELLHORN_STEP").ok().and_then(|v| {
        let n: Vec<u64> = v.split(',').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
        let arms: Vec<u64> = match n.len() {
            1 | 2 => (0..n.get(1).copied().unwrap_or(2).min(8)).collect(),
            _ => n[1..].iter().copied().take(ARMS.len()).collect(),
        };
        Some((n[0], arms))
    }) && seconds > 0
        && arms.len() > 1
    {
        for (slot, &arm) in ARMS.iter().zip(&arms) {
            slot.store(arm, Ordering::Relaxed);
        }
        STEP[1].store(arms.len() as u64, Ordering::Relaxed);
        STEP[0].store(seconds * hz, Ordering::Relaxed);
        tracing::info!(seconds, ?arms, "gellhorn: stepper set (GELLHORN_STEP)");
    }
    let slots: Vec<Slot> = (0..SLOTS as u64)
        .map(|i| Slot { seq: AtomicU64::new(2 * i), words: Default::default() })
        .collect();
    RING.store(Box::leak(slots.into_boxed_slice()).as_mut_ptr(), Ordering::Release);
    let path = out_path("trace.bin");
    tracing::info!(start, length, path = %path.display(), "gellhorn: trace window set (GELLHORN_TRACE)");
    std::thread::Builder::new()
        .name("gellhorn trace".into())
        .spawn(move || {
            if let Err(e) = drain(&path, begin, end, hz) {
                tracing::warn!("gellhorn: the trace could not be written: {e}");
            }
        })
        .ok();
}

fn wait_until(t: u64, hz: u64) {
    loop {
        let n = now();
        if n >= t {
            return;
        }
        std::thread::sleep(Duration::from_micros(((t - n) * 1_000_000 / hz).clamp(100, 50_000)));
    }
}

fn drain(path: &std::path::Path, begin: u64, end: u64, hz: u64) -> std::io::Result<()> {
    wait_until(begin, hz);
    let mut out = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(path)?);
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (base, size) = image();
    out.write_all(b"GTRC")?;
    out.write_all(&1u32.to_le_bytes())?;
    for v in [hz, base, size, begin, end, unix.as_nanos() as u64, now()] {
        out.write_all(&v.to_le_bytes())?;
    }
    let ring = RING.load(Ordering::Acquire);
    let mut tail = HEAD.load(Ordering::Relaxed);
    let (mut lost, mut written) = (0u64, 0u64);
    ON.store(true, Ordering::Release);
    tracing::info!("gellhorn: trace on");
    let (mut closing, mut passes) = (false, 0u32);
    loop {
        if !closing && now() >= end {
            ON.store(false, Ordering::Release);
            closing = true;
            // Writers that read `on` just before finish their slot.
            std::thread::sleep(Duration::from_millis(20));
        }
        let head = HEAD.load(Ordering::Acquire);
        if head - tail > SLOTS as u64 {
            lost += head - tail - SLOTS as u64;
            tail = head - SLOTS as u64;
        }
        while tail < head {
            // SAFETY: as in `record`.
            let slot = unsafe { &*ring.add((tail & MASK) as usize) };
            let seq = slot.seq.load(Ordering::Acquire);
            if seq < 2 * tail + 2 {
                break; // still being written: next pass
            }
            let words: [u64; 7] = std::array::from_fn(|i| slot.words[i].load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            if seq != 2 * tail + 2 || slot.seq.load(Ordering::Relaxed) != seq {
                lost += 1; // overwritten by a writer a ring ahead
            } else {
                for w in words {
                    out.write_all(&w.to_le_bytes())?;
                }
                written += 1;
            }
            tail += 1;
        }
        if closing {
            passes += 1;
            // A slot still unwritten after a second belongs to a writer that
            // is gone; what follows it is lost.
            if tail >= HEAD.load(Ordering::Acquire) || passes > 50 {
                lost += HEAD.load(Ordering::Acquire).saturating_sub(tail);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let t = now();
    for w in [Kind::End as u64, t, t, lost, written, 0, 0] {
        out.write_all(&w.to_le_bytes())?;
    }
    out.flush()?;
    tracing::info!(written, lost, "gellhorn: trace off and written");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_setting() {
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some("120,20")), Some((120.0, 20.0)));
        assert_eq!(parse(Some(" 90.5 , 5 ")), Some((90.5, 5.0)));
        assert_eq!(parse(Some("120")), None);
        assert_eq!(parse(Some("-1,5")), None);
        assert_eq!(parse(Some("10,0")), None);
    }
}
