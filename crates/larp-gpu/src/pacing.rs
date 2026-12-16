//! How evenly the pictures reach the screen (`GELLHORN_PACING=1`; nothing otherwise but one
//! relaxed load at each present).
//!
//! Every Present call of the layer's (the title's frame shown plainly, frame generation's
//! generated pictures and the title's own picture it shows after them) is timed on the
//! performance counter and given the swap chain's number for it (`GetLastPresentCount`). A
//! thread of ours asks the swap chain every millisecond which present last reached the screen
//! and when (`GetFrameStatistics`: its number and the counter at the refresh that showed it),
//! which a refresh of 6 ms or more never outruns; a present whose number is passed without it
//! having been seen was never shown (another took its refresh). Every 5 s a line says: the
//! presents a second by kind, the pictures shown a second, the steps between shown pictures
//! (median, 90th and 99th percentiles, deviation), into a generated picture and into the
//! title's, how often two neighbouring steps differ by half again (the short-long pattern of
//! uneven pacing), the steps between Present calls, how long the calls took, how long from
//! a call to the screen, and the screen's refresh as the statistics count it.
//!
//! The swap chain is held only between presents: [`forget`] lets it go before the host makes
//! its buffers or the swap chain again.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};
use std::time::Duration;

use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};
use windows::core::{HRESULT, Interface};

/// What a present shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// The title's frame, presented as it is (frame generation off or stepping aside).
    Real = 0,
    /// A generated picture.
    Generated = 1,
    /// The title's own picture, shown by frame generation after the generated ones.
    Kept = 2,
}

/// Whether the measurement is on (`GELLHORN_PACING=1`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("GELLHORN_PACING").is_ok_and(|v| v.trim() == "1"))
}

/// Runs `present` (one Present call of `swap_chain`'s, showing a picture of `kind`) and,
/// with the measurement on, notes it; its result is passed on.
pub(crate) fn present(swap_chain: &IDXGISwapChain3, kind: Kind, present: impl FnOnce() -> HRESULT) -> HRESULT {
    if !on() {
        return present();
    }
    let at = gellhorn_pc::trace::now();
    let result = present();
    let took = gellhorn_pc::trace::now().saturating_sub(at);
    // SAFETY: a live swap chain; the caller's present calls are serialized.
    let id = unsafe { swap_chain.GetLastPresentCount() }.unwrap_or(0);
    let mut state = state();
    if state.key != swap_chain.as_raw() as usize {
        // Another swap chain: its numbers start anew.
        state.key = swap_chain.as_raw() as usize;
        state.swap_chain = Some(swap_chain.clone());
        state.sent.clear();
        state.seen = 0;
    }
    state.sent.push_back(Sent { id, kind, at });
    if state.sent.len() > 4096 {
        state.sent.pop_front();
    }
    state.window.call(kind, at, took);
    drop(state);
    static POLLER: Once = Once::new();
    POLLER.call_once(|| {
        let _ = std::thread::Builder::new().name("gellhorn-pacing".into()).spawn(poll);
    });
    result
}

/// The host is about to make the swap chain's buffers, or the swap chain, again: ours is let go.
pub(crate) fn forget() {
    if on() {
        let mut state = state();
        state.swap_chain = None;
        state.key = 0;
        state.sent.clear();
    }
}

struct Sent {
    id: u32,
    kind: Kind,
    at: u64,
}

struct State {
    swap_chain: Option<IDXGISwapChain3>,
    key: usize,
    /// Presents not yet seen on the screen nor passed over, oldest first.
    sent: VecDeque<Sent>,
    /// The number of the last present seen on the screen.
    seen: u32,
    window: Window,
}

static STATE: Mutex<State> =
    Mutex::new(State { swap_chain: None, key: 0, sent: VecDeque::new(), seen: 0, window: Window::new(0) });
static SAID_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The thread that asks the swap chain what reached the screen.
fn poll() {
    let frequency = gellhorn_pc::trace::frequency();
    loop {
        std::thread::sleep(Duration::from_millis(1));
        let mut state = state();
        if let Some(swap_chain) = &state.swap_chain {
            let mut stats = DXGI_FRAME_STATISTICS::default();
            // SAFETY: a live swap chain (held under the lock, let go by `forget`).
            match unsafe { swap_chain.GetFrameStatistics(&mut stats) } {
                Ok(()) if stats.PresentCount != 0 && stats.PresentCount != state.seen => {
                    let id = stats.PresentCount;
                    state.seen = id;
                    // Presents numbered before it and not seen were never shown.
                    let mut kind = None;
                    while let Some(front) = state.sent.front() {
                        if front.id > id {
                            break;
                        }
                        let sent = state.sent.pop_front().expect("a front");
                        if sent.id == id {
                            kind = Some((sent.kind, sent.at));
                        } else {
                            state.window.never[sent.kind as usize] += 1;
                        }
                    }
                    if let Some((kind, at)) = kind {
                        state.window.shown(kind, at, stats.SyncQPCTime as u64, stats.SyncRefreshCount, frequency);
                    }
                }
                Ok(()) => {}
                Err(e) => {
                    state.window.errors += 1;
                    if !SAID_UNAVAILABLE.swap(true, Relaxed) {
                        tracing::info!(error = %e, "pacing: the swap chain's statistics are not available (said once)");
                    }
                }
            }
        }
        let now = gellhorn_pc::trace::now();
        if now.saturating_sub(state.window.since) >= 5 * frequency {
            if let Some(line) = state.window.line(now, frequency) {
                tracing::info!("{line}");
            }
            state.window = Window::new(now);
        }
    }
}

/// The sums of 5 s. Times on the performance counter; steps in its ticks.
struct Window {
    since: u64,
    calls: [u32; 3],
    last_call: Option<u64>,
    call_steps: Vec<u64>,
    call_took: Vec<u64>,
    shown_count: [u32; 3],
    never: [u32; 3],
    /// Steps between shown pictures, ending on a generated one and on the title's.
    into: [Vec<u64>; 2],
    last_shown: Option<(u64, u32)>,
    last_step: Option<u64>,
    pairs: u32,
    uneven: u32,
    to_screen: Vec<u64>,
    /// Counter ticks per refresh, from shown pictures some refreshes apart.
    refresh: Vec<u64>,
    errors: u32,
}

impl Window {
    const fn new(since: u64) -> Window {
        Window {
            since,
            calls: [0; 3],
            last_call: None,
            call_steps: Vec::new(),
            call_took: Vec::new(),
            shown_count: [0; 3],
            never: [0; 3],
            into: [Vec::new(), Vec::new()],
            last_shown: None,
            last_step: None,
            pairs: 0,
            uneven: 0,
            to_screen: Vec::new(),
            refresh: Vec::new(),
            errors: 0,
        }
    }

    fn call(&mut self, kind: Kind, at: u64, took: u64) {
        if self.since == 0 {
            self.since = at;
        }
        self.calls[kind as usize] += 1;
        if let Some(last) = self.last_call.replace(at) {
            self.call_steps.push(at.saturating_sub(last));
        }
        self.call_took.push(took);
    }

    /// A picture of `kind`, whose Present call was made at `called`, reached the screen at
    /// `at`, at refresh number `refresh`.
    fn shown(&mut self, kind: Kind, called: u64, at: u64, refresh: u32, frequency: u64) {
        self.shown_count[kind as usize] += 1;
        self.to_screen.push(at.saturating_sub(called));
        if let Some((before, before_refresh)) = self.last_shown.replace((at, refresh)) {
            let step = at.saturating_sub(before);
            self.into[usize::from(kind != Kind::Generated)].push(step);
            let refreshes = refresh.wrapping_sub(before_refresh);
            if (1..=8).contains(&refreshes) {
                self.refresh.push(step / u64::from(refreshes));
            }
            if let Some(last) = self.last_step.replace(step) {
                self.pairs += 1;
                // Half again as long as its neighbour, and more than a millisecond apart.
                let (short, long) = (last.min(step), last.max(step));
                if long * 2 > short * 3 && long - short > frequency / 1000 {
                    self.uneven += 1;
                }
            }
        }
    }

    /// The line for these 5 s; none when nothing was presented.
    fn line(&mut self, now: u64, frequency: u64) -> Option<String> {
        if self.calls.iter().all(|&n| n == 0) {
            return None;
        }
        let seconds = (now.saturating_sub(self.since) as f64 / frequency as f64).max(1e-3);
        let rate = |n: u32| f64::from(n) / seconds;
        let ms = |ticks: f64| ticks * 1e3 / frequency as f64;
        let [real, generated, kept] = self.calls;
        let shown: u32 = self.shown_count.iter().sum();
        let never: u32 = self.never.iter().sum();
        let mut all: Vec<u64> = self.into.iter().flatten().copied().collect();
        let refresh = median(&mut self.refresh);
        Some(format!(
            "pacing (GELLHORN_PACING): presents {:.1}/s ({:.1} the title's plain, {:.1} generated, {:.1} the title's after \
             generated); shown {:.1}/s, never shown {:.1}/s ({} generated, {} the title's); between shown pictures {}; into a \
             generated one median {:.1} ms, into the title's {:.1} ms; neighbouring steps uneven (one half again the other) \
             {:.0}% of {}; between Present calls {}; a Present call took median {:.2} ms, longest {:.2}; call to screen \
             median {:.1} ms, 90th {:.1}; refresh {:.2} ms ({:.0} Hz){}",
            rate(real + generated + kept),
            rate(real),
            rate(generated),
            rate(kept),
            rate(shown),
            rate(never),
            self.never[Kind::Generated as usize],
            self.never[Kind::Real as usize] + self.never[Kind::Kept as usize],
            spread(&mut all, frequency),
            ms(median(&mut self.into[0])),
            ms(median(&mut self.into[1])),
            100.0 * f64::from(self.uneven) / f64::from(self.pairs.max(1)),
            self.pairs,
            spread(&mut self.call_steps, frequency),
            ms(median(&mut self.call_took)),
            ms(self.call_took.iter().copied().max().unwrap_or(0) as f64),
            ms(median(&mut self.to_screen)),
            ms(percentile(&mut self.to_screen, 0.9)),
            ms(refresh),
            if refresh > 0.0 { frequency as f64 / refresh } else { 0.0 },
            if self.errors > 0 { format!("; statistics refused {} times", self.errors) } else { String::new() },
        ))
    }
}

/// The `share` (0..=1) percentile of `v`, in its unit; 0 for none. Reorders `v`.
fn percentile(v: &mut [u64], share: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let at = ((v.len() - 1) as f64 * share).round() as usize;
    *v.select_nth_unstable(at).1 as f64
}

fn median(v: &mut [u64]) -> f64 {
    percentile(v, 0.5)
}

/// Median, 90th and 99th percentiles and the deviation of steps on the counter, in ms.
fn spread(v: &mut [u64], frequency: u64) -> String {
    let ms = |ticks: f64| ticks * 1e3 / frequency as f64;
    let n = v.len().max(1) as f64;
    let mean = v.iter().sum::<u64>() as f64 / n;
    let deviation = (v.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>() / n).sqrt();
    format!(
        "median {:.1} ms, 90th {:.1}, 99th {:.1}, deviation {:.1}",
        ms(median(v)),
        ms(percentile(v, 0.9)),
        ms(percentile(v, 0.99)),
        ms(deviation)
    )
}

#[cfg(test)]
#[test]
fn the_window_tells_short_long_steps_from_even_ones() {
    let f = 1_000_000; // a counter of microseconds
    // Even: a picture every 16.7 ms, each refresh 16.7 ms.
    let mut even = Window::new(0);
    for i in 0..60u64 {
        let kind = if i % 2 == 0 { Kind::Generated } else { Kind::Kept };
        even.call(kind, i * 16_700, 100);
        even.shown(kind, i * 16_700, i * 16_700 + 20_000, i as u32, f);
    }
    let line = even.line(1_000_000, f).unwrap();
    assert!(line.contains("into a generated one median 16.7 ms, into the title's 16.7 ms"), "{line}");
    assert!(line.contains("uneven (one half again the other) 0% of 58"), "{line}");
    assert!(line.contains("refresh 16.70 ms (60 Hz)"), "{line}");
    // Uneven: a generated picture 4 ms after the title's, then 30 ms to the next title's.
    let mut uneven = Window::new(0);
    let mut at = 0;
    for i in 0..30u32 {
        at += 30_000;
        uneven.shown(Kind::Kept, at, at, 2 * i, f);
        at += 4_000;
        uneven.shown(Kind::Generated, at, at, 2 * i + 1, f);
    }
    uneven.call(Kind::Real, 0, 0);
    let line = uneven.line(1_000_000, f).unwrap();
    assert!(line.contains("into a generated one median 4.0 ms, into the title's 30.0 ms"), "{line}");
    assert!(line.contains("100% of 58"), "{line}");
    // Nothing presented: no line.
    assert!(Window::new(0).line(1_000_000, f).is_none());
}
