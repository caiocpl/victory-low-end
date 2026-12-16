//! The performance panels, painted: the present only notes frame times (here for the small panel, [`frame`]; in
//! `perf`'s sampler for the medium one) and hands their figures over; a thread of its own reads the system's counts
//! and paints the panel in Port Gellhorn's look ([`look`]) into a picture the overlay blends over the output.

mod look;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) use look::Stats;
use look::Snapshot;

/// How often the small panel is painted anew.
const EVERY: Duration = Duration::from_millis(500);
/// What the 1 % low is of.
const MINUTE_MS: f64 = 60_000.0;
/// After the panel opens, frames are not counted for this long (the first frames after a load or
/// a switch are not the game's usual ones).
const WARM_MS: f64 = 2000.0;
/// The shortest while a rate is figured over.
const MIN_RATE_MS: f64 = 100.0;

/// The output's size the panel was last asked for, as `width << 32 | height` (0: not yet).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The frames recorded while the small panel shows.
struct Recorder {
    start: Instant,
    /// The last minute's counted frames: when each ended (ms since `start`) and its time.
    minute: VecDeque<(f64, f32)>,
    /// The presents' count and the time at the last paint, and the title's frames since.
    counts: (u64, f64, u32),
    last_paint: f64,
    /// When the last frame was noted.
    last_frame: Option<Instant>,
}

/// Held while a panel is shown or its size changes: a picture painted for a size left is not shown after.
static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// One of the title's frames reached the host's present, while the small panel shows.
pub(super) fn frame(presents: u64) {
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    // The size is read again under the lock that hiding the panel takes: a present that read it
    // before F9 turned the panel off must not make a record anew.
    if super::perf::size() != super::perf::Size::Small {
        return;
    }
    let r = held.get_or_insert_with(|| Recorder {
        start: Instant::now(),
        minute: VecDeque::new(),
        counts: (presents, 0.0, 0),
        last_paint: -1e9,
        last_frame: None,
    });
    let at = Instant::now();
    let now = at.duration_since(r.start).as_secs_f64() * 1000.0;
    // (The time since the last frame: none at the first.)
    let ms = r.last_frame.replace(at).map_or(0.0, |last| at.duration_since(last).as_secs_f32() * 1000.0);
    r.counts.2 += 1;
    if ms > 0.0 && now >= WARM_MS {
        r.minute.push_back((now, ms));
        while r.minute.front().is_some_and(|f| now - f.0 > MINUTE_MS) {
            r.minute.pop_front();
        }
    }
    // (Not at the first frames: a rate over a few milliseconds is not one.)
    if now - r.last_paint < EVERY.as_secs_f64() * 1000.0 || now - r.counts.1 < MIN_RATE_MS {
        return;
    }
    r.last_paint = now;
    let snapshot = r.snapshot(now, presents);
    paint(Shown::Small(snapshot));
}

/// The medium panel's figures of the moment (`perf`'s sampler, four times a second): painted and shown.
pub(crate) fn medium(mut stats: Stats) {
    stats.height = output().1;
    paint(Shown::Medium(stats));
}

/// F9 or the menu changed the panel's size to `size`: the record goes with the panel.
pub(super) fn sized(size: super::perf::Size) {
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    if size != super::perf::Size::Small {
        *held = None;
    }
    if size == super::perf::Size::Off {
        super::hide_corner();
    }
}

impl Recorder {
    fn snapshot(&mut self, now: f64, presents: u64) -> Snapshot {
        // Rates over the last paint's while.
        let (presents0, at0, frames) = self.counts;
        let secs = ((now - at0) / 1000.0).max(0.001);
        let title = f64::from(frames) / secs;
        let screen = (presents - presents0) as f64 / secs;
        self.counts = (presents, now, 0);
        let lows = super::perf::frame_lows(self.minute.iter().map(|f| f.1));
        let (times, _, amd, streamline) = super::perf::generation();
        Snapshot {
            fps: title,
            frame_ms: if title > 0.0 { 1000.0 / title } else { 0.0 },
            low1_fps: lows.map_or(0.0, |[ms, _, _]| 1000.0 / f64::from(ms)),
            generation: (times, amd),
            // (Through Streamline our presents are the title's: the generated ones are its own.)
            screen_fps: if times > 1 && streamline {
                title * f64::from(times)
            } else if times > 1 {
                screen
            } else {
                title
            },
            counted: lows.is_some(),
            height: output().1,
        }
    }
}

fn output() -> (u32, u32) {
    match OUTPUT.load(Ordering::Relaxed) {
        0 => (1920, 1080),
        v => ((v >> 32) as u32, v as u32),
    }
}

/// What the painting thread is given.
enum Shown {
    Small(Snapshot),
    Medium(Stats),
}

/// Hands `shown` to the painting thread, started the first time.
fn paint(shown: Shown) {
    static TO: OnceLock<Option<Mutex<Sender<Shown>>>> = OnceLock::new();
    let to = TO.get_or_init(|| {
        let (to, from) = std::sync::mpsc::channel::<Shown>();
        std::thread::Builder::new().name("gellhorn-perf-panel".into()).spawn(move || paint_loop(from)).ok().map(|_| Mutex::new(to))
    });
    if let Some(to) = to {
        let _ = to.lock().unwrap_or_else(|e| e.into_inner()).send(shown);
    }
}

fn paint_loop(from: Receiver<Shown>) {
    while let Ok(mut s) = from.recv() {
        // Only the newest.
        while let Ok(newer) = from.try_recv() {
            s = newer;
        }
        let (size, picture) = match &s {
            Shown::Small(s) => (super::perf::Size::Small, look::small(s)),
            Shown::Medium(s) => (super::perf::Size::Medium, look::medium(s)),
        };
        // Under the record's lock, which a change of size takes: a picture made as the panel is
        // hidden is not shown after.
        let _held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
        if super::perf::size() == size {
            super::show_painted_in_corner(shows(Arc::new(picture)));
        }
    }
}

/// A painted picture: its size and straight-alpha pixels.
type Strip = Arc<(u32, u32, Vec<[u8; 4]>)>;

/// A painter for the overlay giving `strip`, if it was painted for that output.
fn shows(strip: Strip) -> super::Painter {
    let painted_for = output();
    Arc::new(move |w, h| {
        OUTPUT.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
        // (Whether it fits is the overlay's to say, once squeezed as the picture is.)
        (h == painted_for.1 && strip.1 > 0).then(|| (strip.0, strip.1, strip.2.clone()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorder with `frames` counted frames in its last minute, as 10 ms ones.
    fn recorder_with(frames: usize) -> Recorder {
        Recorder {
            start: Instant::now(),
            minute: (0..frames).map(|i| (i as f64, 10.0)).collect(),
            counts: (0, 0.0, 0),
            last_paint: -1e9,
            last_frame: None,
        }
    }

    /// The 1 % low is shown from 100 frames and includes the whole slow tail.
    #[test]
    fn low_needs_enough_frames() {
        assert!(!recorder_with(0).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(1).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(99).snapshot(1000.0, 0).counted);
        assert!(recorder_with(100).snapshot(1000.0, 0).counted);
        let mut r = recorder_with(200);
        r.minute[0].1 = 90.0;
        assert_eq!(r.snapshot(2000.0, 0).low1_fps, 20.0);
    }
}
