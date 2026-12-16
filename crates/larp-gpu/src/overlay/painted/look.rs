//! The performance panels in Port Gellhorn's look (`super::super::brand`): the small one, a strip of the frame
//! rate and what goes with it, and the medium one, a card of the frames (their rate large, their times as a graph,
//! the slowest of the last minute) and of what the PC spends on them: the processor, the card, and both memories
//! (a PC with 16 GB runs full). Painted on the panels' own thread from the figures taken at the present
//! ([`Snapshot`], [`Stats`]) and the system's own counts, read here and not on the present's path.

use std::sync::Mutex;
use std::time::Instant;

use super::super::brand::{self, Canvas, Font, Rgb};
use super::super::panels::{self, Part};
use crate::hostmem::{Place, Pool};

/// The small panel's figures, taken every half second.
#[derive(Clone)]
pub(super) struct Snapshot {
    /// The title's frame rate, its frame time and the 1 % low's rate.
    pub(super) fps: f64,
    pub(super) frame_ms: f64,
    pub(super) low1_fps: f64,
    /// Frame generation: frames shown for each of the title's (0: off), and whether it is AMD's.
    pub(super) generation: (u32, bool),
    /// The frames a second the screen shows (generated ones included).
    pub(super) screen_fps: f64,
    /// Whether any frame counts yet for the 1 % low.
    pub(super) counted: bool,
    pub(super) height: u32,
}

/// The medium panel's figures taken at the present, four times a second.
#[derive(Clone, Default)]
pub(crate) struct Stats {
    /// The title's last second: its frame rate and frame time (none before a frame was timed).
    pub(crate) fps: Option<f32>,
    pub(crate) frame_ms: f32,
    /// The rate the screen shows at with frame generation, and the generator's name.
    pub(crate) shown: Option<f32>,
    pub(crate) generator: &'static str,
    /// The last frames' times, oldest first.
    pub(crate) times: Vec<f32>,
    /// The last minute's 1 % and 0.1 % lows and its longest frame, as times.
    pub(crate) lows: Option<[f32; 3]>,
    /// The card's busy share in percent over the last second.
    pub(crate) busy: Option<f32>,
    /// Host pipelines: made, loaded, being made, and those with the queued.
    pub(crate) pipelines: [u64; 4],
    pub(crate) height: u32,
}

/// Units at 1080 lines to pixels for a screen `height` high, at the menu's size of the panels.
fn scale(height: u32) -> f32 {
    (height as f32 / 1080.0).max(0.6) * panels::scale()
}

/// The room around a card for its shadow, at 1080 lines.
const SHADOW: f32 = 10.0;

/// The card a panel sits on, `w` x `h` with the shadow's room around it: the menu's colour at the menu's
/// strength, lighter towards its top right, a hairline round it.
fn card(w: f32, h: f32, k: f32) -> Canvas {
    let m = (SHADOW * k).round();
    let mut c = Canvas::new((w + 2.0 * m) as u32, (h + 2.0 * m) as u32);
    let a = panels::opacity();
    if a <= 0.0 {
        return c;
    }
    let (x0, y0, x1, y1) = (m, m, m + w, m + h);
    c.shadow(x0, y0, x1, y1, (12.0 * k).round(), (3.0 * k).round(), 0.45 * a);
    let [tl, tr, bl, br] = panels::background();
    for y in y0 as i32..y1 as i32 {
        let fy = (y as f32 - y0) / (h - 1.0).max(1.0);
        for x in x0 as i32..x1 as i32 {
            let fx = (x as f32 - x0) / (w - 1.0).max(1.0);
            let at = |i: usize| {
                let top = tl[i] + (tr[i] - tl[i]) * fx;
                let bottom = bl[i] + (br[i] - bl[i]) * fx;
                (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8
            };
            c.put(x, y, [at(0), at(1), at(2)], a);
        }
    }
    c.outline(x0, y0, x1, y1, k.round().max(1.0), brand::HAIRLINE, a.max(0.35));
    c
}

/// Text on a panel's ink: with a shadow under it when the card is faint, so that it reads over the game.
fn ink(c: &mut Canvas, x: f32, base: f32, text: &str, font: Font, rgb: Rgb, k: f32) -> f32 {
    if panels::opacity() < 0.5 {
        let d = k.round().max(1.0);
        c.text(x + d, base + d, text, font, [0, 0, 0], 0.8);
    }
    c.text(x, base, text, font, rgb, 1.0)
}

fn ink_right(c: &mut Canvas, right: f32, base: f32, text: &str, font: Font, rgb: Rgb, k: f32) -> f32 {
    let x = right - brand::width(text, font);
    ink(c, x, base, text, font, rgb, k);
    x
}

/// A small label in the machine's spaced capitals.
fn caps(text: &str) -> String {
    text.to_uppercase()
}

/// The small panel: the frame rate (and with frame generation the rate shown), then unless hidden the frame
/// time and the 1 % low, in one strip.
pub(super) fn small(s: &Snapshot) -> (u32, u32, Vec<[u8; 4]>) {
    let k = scale(s.height);
    let px = |v: f32| (v * k).round();
    let (big, label, mid) = (Font::mono(px(19.0)), Font::caps(px(9.0)), Font::mono(px(14.0)));
    let mut parts: Vec<(String, Font, Rgb, f32)> = Vec::new();
    let fps = if s.fps > 0.0 { format!("{:.0}", s.fps) } else { "–".into() };
    parts.push((fps, big, brand::CREAM, 0.0));
    parts.push(("FPS".into(), label, brand::MUTED, px(5.0)));
    if s.generation.0 > 1 {
        parts.push((format!("{:.0}", s.screen_fps), big, brand::TEAL, px(14.0)));
        parts.push(("FG".into(), label, brand::MUTED, px(5.0)));
    }
    if panels::shows(Part::SmallDetail) {
        parts.push((format!("{:.1}", s.frame_ms), mid, brand::LILAC, px(14.0)));
        parts.push(("MS".into(), label, brand::MUTED, px(4.0)));
        if s.counted {
            parts.push(("1%".into(), label, brand::MUTED, px(14.0)));
            parts.push((format!("{:.0}", s.low1_fps), mid, brand::LILAC, px(5.0)));
        }
    }
    let pad = px(12.0);
    let h = px(34.0);
    let base = (h / 2.0 + px(19.0) * 0.36).round();
    let w = pad * 2.0 + parts.iter().map(|(t, f, _, gap)| gap + brand::width(t, *f)).sum::<f32>();
    let w = w.ceil();
    let mut on = Canvas::new(w as u32, h as u32);
    let mut x = pad;
    for (i, (t, f, rgb, gap)) in parts.iter().enumerate() {
        if *gap >= px(14.0) && i > 0 {
            // A hairline between the groups (a little left of the middle: spaced capitals end in their spacing).
            let lx = (x + gap * 0.42).round();
            on.rect(lx, px(10.0), lx + k.round().max(1.0), h - px(10.0), brand::HAIRLINE, 1.0);
        }
        x += gap;
        x += ink(&mut on, x, base, t, *f, *rgb, k);
    }
    let mut c = card(w, h, k);
    let m = (SHADOW * k).round() as i32;
    c.lay(&on, m, m);
    (c.w, c.h, c.pixels())
}

/// The system's counts the medium panel reads as it is painted.
struct System {
    /// The process's share of all the processors over the last while, in percent.
    cpu: Option<f32>,
    /// The PC's memory in use and its whole.
    ram: Option<(u64, u64)>,
    /// The process's committed private memory.
    commit: u64,
    /// The card's own memory and the PC's shared with it: budget, use (`crate::host::Host::video_memory_groups`).
    vram: Option<[[u64; 4]; 2]>,
    /// The use the layer aims to stay under (`crate::cardmem`).
    target: Option<u64>,
    /// The card's memory by the layer's pools ([`pools`]), and what they name of it.
    pools: (Vec<(String, u64, Rgb)>, u64),
}

fn cpu() -> Option<f32> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    static BEFORE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let (mut a, mut b, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: our own process and four structures of ours.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    let (now, spent) = (Instant::now(), ticks(kernel) + ticks(user));
    let before = BEFORE.lock().unwrap_or_else(|e| e.into_inner()).replace((now, spent));
    let (then, spent_then) = before?;
    let wall = now.duration_since(then).as_secs_f64() * 1e7;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    (wall > 0.0).then(|| ((spent.saturating_sub(spent_then)) as f64 / wall / cores * 100.0).clamp(0.0, 100.0) as f32)
}

fn ram() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure of ours.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then(|| (m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys))
}

fn system() -> System {
    let vram = crate::host::host().and_then(|h| h.video_memory_groups());
    System {
        cpu: cpu(),
        ram: ram(),
        commit: crate::host::private_bytes(),
        target: vram.map(|g| crate::cardmem::figures().map_or(g[0][0], |f| f.target())),
        pools: pools(vram.map_or(0, |g| g[0][1])),
        vram,
    }
}

/// A pool's colour, told apart from the others' on the night ground.
fn colour(pool: Pool) -> Rgb {
    match pool {
        Pool::Streamed => [104, 170, 255],
        Pool::Textures => [255, 154, 110],
        Pool::Copies => [110, 214, 150],
        Pool::FedHeap => brand::GOLD,
        Pool::Geometry => [184, 140, 255],
        Pool::RayTracing => [255, 112, 150],
        Pool::Bind => [96, 214, 224],
        Pool::FrameGen => [244, 150, 220],
        Pool::Sharpen => [170, 236, 190],
        Pool::Upload => [200, 210, 120],
        Pool::ReadBack => [214, 176, 140],
        Pool::Diagnostics => brand::MUTED,
        Pool::AliasPool => [236, 236, 150],
    }
}

/// The free space of the layer's heaps, the pools too small for a line together, and the card's memory no
/// pool names.
const FREE: Rgb = [92, 104, 150];
const OTHER: Rgb = [136, 128, 170];
const UNNAMED: Rgb = [70, 60, 112];

/// A pool with less than this on the card has no line of its own, nor have those past the largest
/// [`POOL_LINES`].
const LINE_LEAST: u64 = 64 << 20;
const POOL_LINES: usize = 3;

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.1} GB", gb(bytes)) } else { format!("{} MB", bytes >> 20) }
}

/// The card's memory by the layer's pools, largest first, with the free space of its heaps and what no pool
/// names (from `used`), each with its colour.
fn pools(used: u64) -> (Vec<(String, u64, Rgb)>, u64) {
    let a = crate::hostmem::now();
    let mut parts: Vec<(String, u64, Rgb)> =
        a.largest(Place::Card).into_iter().map(|(p, bytes)| (p.name().to_owned(), bytes, colour(p))).collect();
    if a.free[Place::Card as usize] > 0 {
        parts.push((larp_core::i18n::text("perf.heaps_free").to_owned(), a.free[Place::Card as usize], FREE));
    }
    let named = a.total(Place::Card);
    let unnamed = used.saturating_sub(named);
    if unnamed > 0 {
        parts.push((larp_core::i18n::text("perf.unnamed_vram").to_owned(), unnamed, UNNAMED));
    }
    parts.sort_by_key(|p| std::cmp::Reverse(p.1));
    (parts, named)
}

/// A meter's line: its label, its value at the right, and under them a bar of `parts` (shares of the whole
/// width, stacked) on a track, with marks at the shares in `marks`. The baseline of the next line's place.
#[allow(clippy::too_many_arguments)]
fn meter(
    c: &mut Canvas,
    (x0, x1): (f32, f32),
    base: f32,
    k: f32,
    label: &str,
    value: &str,
    value_rgb: Rgb,
    parts: &[(f32, Rgb)],
    marks: &[f32],
) {
    let px = |v: f32| (v * k).round();
    ink(c, x0, base, &caps(label), Font::caps(px(11.0)), brand::MUTED, k);
    ink_right(c, x1, base, value, Font::mono(px(13.5)), value_rgb, k);
    let (y0, y1) = (base + px(7.0), base + px(7.0) + px(4.0).max(2.0));
    c.rect(x0, y0, x1, y1, brand::HAIRLINE, 1.0);
    let wide = x1 - x0;
    let mut at = x0;
    for &(share, rgb) in parts {
        let to = (at + share.clamp(0.0, 1.0) * wide).min(x1);
        c.rect(at, y0, to, y1, rgb, 1.0);
        at = to;
    }
    for &mark in marks.iter().filter(|m| (0.0..1.0).contains(*m)) {
        let x = (x0 + mark * wide).round();
        c.rect(x, y0 - px(2.0), x + k.round().max(1.0), y1 + px(2.0), brand::CREAM, 0.9);
    }
}

/// The medium panel.
pub(super) fn medium(s: &Stats) -> (u32, u32, Vec<[u8; 4]>) {
    medium_with(s, system())
}

fn medium_with(s: &Stats, sys: System) -> (u32, u32, Vec<[u8; 4]>) {
    use larp_core::i18n::{format, text};
    let k = scale(s.height);
    let px = |v: f32| (v * k).round();
    let (w, pad) = (px(320.0), px(16.0));
    let (x0, x1) = (pad, w - pad);
    // Painted on a tall picture first: the card is made as high as what was painted.
    let mut on = Canvas::new(w as u32, px(900.0) as u32);
    let c = &mut on;
    let label = Font::caps(px(11.0));
    // Whose, and the key.
    let mut b = pad + px(9.0);
    ink(c, x0, b, "PORT GELLHORN", label, brand::MUTED, k);
    ink_right(c, x1, b, "F9", label, brand::EDGE, k);
    // The rate, large, and the frame time.
    b += px(42.0);
    let rate = s.fps.map_or("–".to_owned(), |f| format!("{f:.0}"));
    let after = ink(c, x0, b, &rate, Font::mono(px(40.0)), brand::CREAM, k);
    ink(c, x0 + after + px(7.0), b, "FPS", Font::caps(px(11.0)), brand::MUTED, k);
    if s.fps.is_some() {
        let ms = ink_right(c, x1, b, "MS", Font::caps(px(11.0)), brand::MUTED, k);
        ink_right(c, ms - px(5.0), b, &format!("{:.1}", s.frame_ms), Font::mono(px(18.0)), brand::LILAC, k);
    }
    // With frame generation: what the screen shows.
    if let Some(shown) = s.shown {
        b += px(22.0);
        let fg = ink(c, x0, b, "FG", label, brand::TEAL, k);
        let line = format!("{} · {}", format("perf.on_screen", &[&format!("{shown:.0}")]), s.generator);
        ink(c, x0 + fg + px(8.0), b, &line, Font::sans(px(13.0)), brand::LILAC, k);
    }
    // The frames' times, a bar each, newest at the right; the top of the graph the longest (at least a frame at
    // 24 fps), with lines at 60 and 30 fps; a frame half again as long as the median is a hitch.
    let (gy0, gy1) = (b + px(14.0), b + px(14.0) + px(54.0));
    c.rect(x0, gy0, x1, gy1, brand::WELL, 0.75);
    let longest = s.times.iter().copied().fold(0.0f32, f32::max);
    let top = (longest * 1.08).max(1000.0 / 24.0);
    let mut sorted = s.times.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let graph_h = gy1 - gy0;
    let guides = [(30, 1000.0 / 30.0), (60, 1000.0 / 60.0)].map(|(fps, ms)| (fps, (gy1 - ms / top * graph_h).round()));
    let slots = 120.0;
    let slot = (x1 - x0) / slots;
    let n = s.times.len();
    for (i, &ms) in s.times.iter().enumerate() {
        let x = x1 - (n - i) as f32 * slot;
        let rgb = if i + 1 == n {
            brand::CREAM
        } else if ms > 1.5 * median {
            brand::GOLD
        } else {
            brand::mix(brand::EDGE, brand::LILAC, 0.35)
        };
        let y = gy1 - (ms / top).clamp(0.02, 1.0) * graph_h;
        c.rect(x + slot * 0.15, y, x + slot * 0.85, gy1, rgb, 0.95);
    }
    // The lines at 30 and 60 fps over the bars, each named at its left on the graph's ground (60 not where its
    // name would cover 30's).
    let line = k.round().max(1.0);
    let mut named: Option<f32> = None;
    for (fps, y) in guides {
        let mut x = x0;
        while x < x1 {
            c.rect(x, y, (x + px(3.0)).min(x1), y + line, brand::CREAM, 0.35);
            x += px(6.0);
        }
        if named.is_some_and(|at| (at - y).abs() < px(16.0)) {
            continue;
        }
        named = Some(y);
        let name = fps.to_string();
        let font = Font::caps(px(10.0));
        c.rect(x0, y - px(5.0), x0 + brand::width(&name, font) + px(6.0), y + px(6.0), brand::WELL, 1.0);
        c.text(x0 + px(3.0), y + px(3.0), &name, font, brand::MUTED, 1.0);
    }
    b = gy1;
    // The last minute's slowest frames.
    let third = (x1 - x0) / 3.0;
    let lows = s.lows;
    for (i, (key, value)) in [
        ("perf.1pct_low", lows.map(|l| format!("{:.0}", 1000.0 / l[0]))),
        ("perf.01pct_low", lows.map(|l| format!("{:.0}", 1000.0 / l[1]))),
        ("perf.longest", lows.map(|l| format!("{:.1} ms", l[2]))),
    ]
    .into_iter()
    .enumerate()
    {
        let x = x0 + third * i as f32;
        ink(c, x, b + px(22.0), &caps(text(key)), Font::caps(px(11.0)), brand::MUTED, k);
        let rgb = if i == 2 { brand::LILAC } else { brand::CREAM };
        ink(c, x, b + px(41.0), value.as_deref().unwrap_or("–"), Font::mono(px(16.0)), rgb, k);
    }
    b += px(41.0) + px(14.0);
    c.rect(x0, b, x1, b + k.round().max(1.0), brand::HAIRLINE, 1.0);
    // What the PC spends.
    let warn = |share: f64, full: f64| if share > full { brand::FAULT } else if share > 0.9 * full { brand::GOLD } else { brand::LILAC };
    let percent = |v: Option<f32>| v.map_or("–".to_owned(), |v| format!("{v:.0}%"));
    let fill = brand::mix(brand::EDGE, brand::LILAC, 0.55);
    b += px(24.0);
    meter(c, (x0, x1), b, k, "CPU", &percent(sys.cpu), brand::LILAC, &[(sys.cpu.unwrap_or(0.0) / 100.0, fill)], &[]);
    b += px(32.0);
    meter(c, (x0, x1), b, k, "GPU", &percent(s.busy), brand::LILAC, &[(s.busy.unwrap_or(0.0) / 100.0, fill)], &[]);
    if let Some((used, total)) = sys.ram {
        b += px(32.0);
        let share = used as f32 / total.max(1) as f32;
        let rgb = warn(share as f64, 1.0);
        let value = format!("{:.1} / {:.1} GB", gb(used), gb(total));
        meter(c, (x0, x1), b, k, "RAM", &value, rgb, &[(share, if rgb == brand::LILAC { fill } else { rgb })], &[]);
    }
    if let (Some(g), Some(target)) = (sys.vram, sys.target) {
        let [budget, used] = [g[0][0], g[0][1]];
        let (parts, named) = sys.pools;
        let whole = budget.max(used).max(named).max(1) as f32;
        let stacked: Vec<(f32, Rgb)> = parts.iter().map(|p| (p.1 as f32 / whole, p.2)).collect();
        let marks = [target as f32 / whole, budget as f32 / whole];
        let rgb = if used > budget { brand::FAULT } else if used > target { brand::GOLD } else { brand::LILAC };
        b += px(32.0);
        meter(c, (x0, x1), b, k, "VRAM", &format!("{:.1} / {:.1} GB", gb(used), gb(budget)), rgb, &stacked, &marks);
        // The largest pools of a line's size, a line each, the others together.
        let (mut lines, rest): (Vec<_>, Vec<_>) = parts.into_iter().enumerate().partition(|(i, p)| *i < POOL_LINES && p.1 >= LINE_LEAST);
        let rest: u64 = rest.iter().map(|(_, p)| p.1).sum();
        if rest > 0 {
            lines.push((POOL_LINES, (text("perf.smaller_pools").to_owned(), rest, OTHER)));
        }
        b += px(6.0);
        for (_, (name, bytes, rgb)) in &lines {
            b += px(18.0);
            c.rect(x0, b - px(7.0), x0 + px(7.0), b, *rgb, 1.0);
            let vx = ink_right(c, x1, b, &size(*bytes), Font::mono(px(12.5)), brand::LILAC, k);
            let font = Font::sans(px(13.0));
            let name = brand::fitted(name, font, vx - x0 - px(13.0) - px(8.0));
            ink(c, x0 + px(13.0), b, &name, font, brand::MUTED, k);
        }
        if g[1][1] >= 1 << 29 {
            b += px(30.0);
            let share = g[1][1] as f32 / g[1][0].max(1) as f32;
            let value = format!("{:.1} / {:.1} GB", gb(g[1][1]), gb(g[1][0]));
            meter(c, (x0, x1), b, k, text("perf.shared"), &value, warn(share as f64, 1.0), &[(share, fill)], &[]);
        }
    }
    // The quieter figures.
    b += px(22.0);
    c.rect(x0, b, x1, b + k.round().max(1.0), brand::HAIRLINE, 1.0);
    let [made, loaded, making, waiting] = s.pipelines;
    let quiet = [
        (text("perf.shaders"), (made + loaded).to_string()),
        (text("perf.game"), format!("{:.1} GB", gb(sys.commit))),
    ];
    for (i, (name, value)) in quiet.iter().enumerate() {
        let x = x0 + third * i as f32;
        ink(c, x, b + px(20.0), &caps(name), Font::caps(px(11.0)), brand::MUTED, k);
        ink(c, x, b + px(37.0), value, Font::mono(px(13.5)), brand::LILAC, k);
    }
    b += px(37.0);
    if waiting > 0 {
        b += px(20.0);
        let now = format("perf.compiling_detail", &[&making, &waiting.saturating_sub(making)]);
        let after = ink(c, x0, b, &caps(text("perf.compiling")), Font::caps(px(11.0)), brand::GOLD, k);
        ink(c, x0 + after + px(6.0), b, &now, Font::sans(px(12.5)), brand::GOLD, k);
    }
    let h = (b + pad).ceil();
    let mut card = card(w, h, k);
    let m = (SHADOW * k).round() as i32;
    card.lay(&on, m, m);
    (card.w, card.h, card.pixels())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panels over a stand-in frame in their corner, at 1920 x 1080 and 2560 x 1440, into `GELLHORN_SHOTS` (a
    /// folder): `cargo test -p larp-gpu perf_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn perf_pictures() {
        let Some(dir) = std::env::var_os("GELLHORN_SHOTS").map(std::path::PathBuf::from) else { return };
        for (w, h) in [(1920u32, 1080u32), (2560, 1440)] {
            let times: Vec<f32> = (0..120).map(|i| 33.0 + ((i * 37 % 11) as f32 - 5.0) * 0.6 + if i % 41 == 7 { 30.0 } else { 0.0 }).collect();
            let stats = Stats {
                fps: Some(30.2),
                frame_ms: 33.1,
                shown: Some(60.4),
                generator: "FSR",
                times,
                lows: Some([41.6, 58.0, 71.3]),
                busy: Some(97.0),
                pipelines: [2884, 21877, 4, 40],
                height: h,
            };
            let small_shot = Snapshot {
                fps: 30.2,
                frame_ms: 33.1,
                low1_fps: 24.0,
                generation: (2, true),
                screen_fps: 60.4,
                counted: true,
                height: h,
            };
            const GB: u64 = 1 << 30;
            let sys = System {
                cpu: Some(38.0),
                ram: Some((14 * GB + GB / 2, 16 * GB - GB / 8)),
                commit: 9 * GB + GB / 5,
                vram: Some([[7 * GB + GB * 3 / 4, 6 * GB + GB / 3, 0, 0], [8 * GB, GB, 0, 0]]),
                target: Some(7 * GB),
                pools: (
                    vec![
                        ("streamed textures".into(), 2 * GB + GB / 3, colour(Pool::Streamed)),
                        ("fed graphics heap".into(), GB + GB / 5, colour(Pool::FedHeap)),
                        ("texture objects".into(), GB, colour(Pool::Textures)),
                        ("named by no pool".into(), GB * 3 / 4, UNNAMED),
                        ("title memory copies".into(), GB / 2, colour(Pool::Copies)),
                        ("geometry pieces".into(), GB / 4, colour(Pool::Geometry)),
                        ("ray tracing".into(), GB / 5, colour(Pool::RayTracing)),
                        ("heaps' free space".into(), GB / 6, FREE),
                        ("frame generation".into(), GB / 10, colour(Pool::FrameGen)),
                        ("sharpening".into(), 40 << 20, colour(Pool::Sharpen)),
                    ],
                    6 * GB,
                ),
            };
            for (name, (pw, ph, px)) in [("medium", medium_with(&stats, sys)), ("small", small(&small_shot))] {
                let mut frame = brand::backdrop(w, h);
                let at = panels::place((pw, ph), (w, h), (14 * h).div_ceil(941));
                brand::lay(&mut frame, w, &px, pw, at);
                // The corner where it is, and the panel alone three times as large.
                let (cw, ch) = ((pw + 2 * at.0 + 40).min(w), (ph + 2 * at.1 + 40).min(h));
                let crop: Vec<[u8; 4]> = (0..ch).flat_map(|y| (0..cw).map(move |x| (x, y))).map(|(x, y)| frame[(y * w + x) as usize]).collect();
                brand::write_png(&dir.join(format!("perf-{name}-{w}x{h}.png")), cw, ch, &crop);
                if w == 1920 {
                    let zoom: Vec<[u8; 4]> = (0..ph * 2)
                        .flat_map(|y| (0..pw * 2).map(move |x| (x, y)))
                        .map(|(x, y)| frame[((at.1 + y / 2) * w + at.0 + x / 2) as usize])
                        .collect();
                    brand::write_png(&dir.join(format!("perf-{name}-{w}x{h}-zoom.png")), pw * 2, ph * 2, &zoom);
                }
            }
        }
    }
}
