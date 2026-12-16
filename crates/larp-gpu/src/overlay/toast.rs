//! Port Gellhorn's toast in the middle of the top: the pipelines' progress as the game starts (what
//! `crate::pipeline` shows at the top), and short notes (F11). A small card in our inks with the mark, what is
//! happening, the count, and a bar that fills from rose to peach.
//!
//! The card is painted once per change of what it says (the count every quarter second while pipelines are made);
//! its motion is the blend pass's ([`super::blend`]): it comes in fading and sliding down a little (260 ms, eased
//! out), leaves fading (180 ms), and its bar's fill moves on between counts, so that nothing is painted per frame.
//! Without Windows' animations ([`brand::moves`]) it only fades.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::brand::{self, Canvas, Font};

/// What the toast says.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Says {
    /// `made` of `of` pipelines, read from the shader cache (`loading`) or made; `ready` once all are.
    Shaders { made: u64, of: u64, loading: bool, ready: bool },
    Note(String),
}

const ENTER: Duration = Duration::from_millis(260);
const LEAVE: Duration = Duration::from_millis(180);
/// A count's step of the bar, as long as the pipelines' progress takes between counts: an even fill.
const FILL: Duration = Duration::from_millis(250);
/// How long "ready" and a note stay.
const READY_STAYS: Duration = Duration::from_millis(900);
pub(super) const NOTE_STAYS: Duration = Duration::from_secs(2);
/// How far the card slides down as it comes in, at 1080 lines.
const SLIDE: f32 = 8.0;

/// A value moving from `from` to `to` over `long` from `at`, eased out, or evenly.
#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    at: Instant,
    long: Duration,
    even: bool,
}

impl Tween {
    fn still(v: f32, now: Instant) -> Tween {
        Tween { from: v, to: v, at: now, long: Duration::ZERO, even: true }
    }
    fn value(&self, now: Instant) -> f32 {
        let t = if self.long.is_zero() { 1.0 } else { now.saturating_duration_since(self.at).as_secs_f32() / self.long.as_secs_f32() };
        let t = t.clamp(0.0, 1.0);
        self.from + (self.to - self.from) * if self.even { t } else { brand::ease_out(t) }
    }
    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at) >= self.long
    }
}

struct Toast {
    says: Says,
    /// How much of the card shows: 0 gone, 1 all.
    shows: Tween,
    fill: Tween,
    leaves_at: Option<Instant>,
}

static TOAST: Mutex<Option<Toast>> = Mutex::new(None);

fn target(says: &Says) -> f32 {
    match *says {
        Says::Shaders { ready: true, .. } | Says::Shaders { of: 0, .. } => 1.0,
        Says::Shaders { made, of, .. } => (made as f64 / of as f64).clamp(0.0, 1.0) as f32,
        Says::Note(_) => 0.0,
    }
}

/// The toast says `says` from now on, for `stays` (or until [`ready`]); comes in again if it was leaving.
pub(super) fn say(says: Says, stays: Option<Duration>) {
    let now = Instant::now();
    let mut toast = TOAST.lock().unwrap_or_else(|e| e.into_inner());
    let shows = match toast.as_ref() {
        Some(t) if t.shows.to >= 1.0 => t.shows,
        Some(t) => Tween { from: t.shows.value(now), to: 1.0, at: now, long: ENTER, even: false },
        None => Tween { from: 0.0, to: 1.0, at: now, long: ENTER, even: false },
    };
    let to = target(&says);
    let fill = match toast.as_ref() {
        Some(t) if matches!(t.says, Says::Shaders { .. }) && matches!(says, Says::Shaders { .. }) => {
            Tween { from: t.fill.value(now), to, at: now, long: FILL, even: true }
        }
        _ => Tween::still(to, now),
    };
    *toast = Some(Toast { says, shows, fill, leaves_at: stays.map(|d| now + d) });
}

/// What the toast says now, if it shows.
pub(super) fn says() -> Option<Says> {
    TOAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|t| t.says.clone())
}

/// The pipelines are all made: the toast says so a moment, then leaves; what it says then, if it said pipelines.
pub(super) fn ready() -> Option<Says> {
    let says = match says()? {
        Says::Shaders { of, loading, .. } => Says::Shaders { made: of, of, loading, ready: true },
        Says::Note(_) => {
            leave();
            return None;
        }
    };
    say(says.clone(), Some(READY_STAYS));
    Some(says)
}

/// The toast leaves now.
pub(super) fn leave() {
    if let Some(t) = TOAST.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        t.leaves_at = Some(Instant::now());
    }
}

/// The toast as one present draws it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    /// How solid it is, 0 to 1.
    pub fade: f32,
    /// How far up of its slide it is, in the output's pixels (0 in place).
    pub lift: u32,
    /// The bar's fill, 0 to 1.
    pub fill: f32,
}

/// The toast at `now` on an output `height` lines high, or none once it has left (it is then forgotten).
pub(super) fn frame(height: u32) -> Option<Frame> {
    let now = Instant::now();
    let mut toast = TOAST.lock().unwrap_or_else(|e| e.into_inner());
    let t = toast.as_mut()?;
    if t.leaves_at.is_some_and(|at| now >= at) && t.shows.to > 0.0 {
        t.shows = Tween { from: t.shows.value(now), to: 0.0, at: now, long: LEAVE, even: false };
        t.leaves_at = None;
    }
    if t.shows.to <= 0.0 && t.shows.done(now) {
        *toast = None;
        return None;
    }
    let fade = t.shows.value(now);
    // Only coming in: it leaves where it is.
    let lift = if brand::moves() && t.shows.to > 0.0 { (1.0 - fade) * SLIDE * scale(height) } else { 0.0 };
    Some(Frame { fade, lift: lift.round() as u32, fill: t.fill.value(now) })
}

/// The scale of the toast on an output `height` lines high: 1 at 1080.
fn scale(height: u32) -> f32 {
    (height as f32 / 1080.0).clamp(0.6, 3.0)
}

/// Where the toast's picture stands from the top of an output `height` lines high, in place: its card 28 lines
/// down at 1080.
pub(super) fn top(height: u32) -> u32 {
    ((28.0 - SHADOW) * scale(height)).round() as u32
}

/// The last picture painted: its size and its bar.
static PAINTED: Mutex<Option<((u32, u32), (u32, u32, u32, u32))>> = Mutex::new(None);

/// The bar of the last picture painted in that picture made `size` (the window's squeeze, `super::squeeze`), or
/// none.
pub(super) fn bar(size: (u32, u32)) -> [u32; 4] {
    let Some(((w, h), (x0, y0, x1, y1))) = *PAINTED.lock().unwrap_or_else(|e| e.into_inner()) else { return [0; 4] };
    let sx = |v: u32| (u64::from(v) * u64::from(size.0) / u64::from(w.max(1))) as u32;
    let sy = |v: u32| (u64::from(v) * u64::from(size.1) / u64::from(h.max(1))) as u32;
    [sx(x0), sy(y0), sx(x1), sy(y1)]
}

/// Where the toast's parts go, in its picture's pixels.
pub(super) struct Layout {
    pub w: u32,
    pub h: u32,
    k: f32,
    /// The card, inside the room its shadow takes.
    card: (f32, f32, f32, f32),
    pub bar: Option<(u32, u32, u32, u32)>,
    text_x: f32,
    text_right: f32,
    eyebrow: f32,
    message: f32,
    message_font: Font,
    count_font: Font,
}

/// The room around the card for its shadow, at 1080 lines.
const SHADOW: f32 = 20.0;

fn message(says: &Says) -> String {
    use larp_core::i18n::text;
    match says {
        Says::Shaders { ready: true, .. } => text("toast.shaders.ready").into(),
        Says::Shaders { loading: true, .. } => text("toast.shaders.loading").into(),
        Says::Shaders { .. } => text("toast.shaders.making").into(),
        Says::Note(note) => note.clone(),
    }
}

fn count(says: &Says) -> Option<String> {
    match says {
        Says::Shaders { made, of, .. } => Some(format!("{made} / {of}")),
        Says::Note(_) => None,
    }
}

pub(super) fn layout(says: &Says, height: u32) -> Layout {
    let k = scale(height);
    let px = |v: f32| (v * k).round();
    let message_font = Font::medium(px(15.0));
    let count_font = Font::mono(px(13.0));
    let pad = px(18.0);
    let mark = px(36.0);
    let text_x = pad + mark + px(16.0);
    let shaders = matches!(says, Says::Shaders { .. });
    // The widest the count gets, so that the card keeps its width as it counts.
    let count_w = match says {
        Says::Shaders { of, .. } => brand::width(&format!("{of} / {of}"), count_font) + px(20.0),
        Says::Note(_) => 0.0,
    };
    let want = text_x + brand::width(&message(says), message_font) + count_w + pad;
    let card_w = want.clamp(px(if shaders { 460.0 } else { 300.0 }), px(760.0)).round();
    let card_h = px(if shaders { 84.0 } else { 70.0 });
    let m = px(SHADOW);
    let (w, h) = ((card_w + 2.0 * m) as u32, (card_h + 2.0 * m) as u32);
    let card = (m, m, m + card_w, m + card_h);
    let eyebrow = m + px(if shaders { 27.0 } else { 28.0 });
    let message = m + px(if shaders { 50.0 } else { 51.0 });
    let bar = shaders.then(|| {
        let y = (m + card_h - px(20.0)) as u32;
        ((m + text_x) as u32, y, (m + card_w - pad) as u32, y + px(3.0).max(2.0) as u32)
    });
    Layout {
        w,
        h,
        k,
        card,
        bar,
        text_x: m + text_x,
        text_right: m + card_w - pad,
        eyebrow,
        message,
        message_font,
        count_font,
    }
}

/// The toast saying `says`, painted for an output `width` x `height`, its bar filled as `says` has it (the blend
/// pass draws the bar's fill over it as it moves).
pub(super) fn paint(says: &Says, width: u32, height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let l = layout(says, height);
    if l.w > width || l.h * 4 > height {
        return None;
    }
    let k = l.k;
    let px = |v: f32| (v * k).round();
    let mut c = Canvas::new(l.w, l.h);
    let (x0, y0, x1, y1) = l.card;
    c.shadow(x0, y0, x1, y1, px(18.0), px(6.0), 0.55);
    c.down(x0, y0, x1, y1, &[brand::mix(brand::WELL, brand::DEEP, 0.18), brand::NIGHT], |_| 0.96);
    let line = px(1.0).max(1.0);
    c.outline(x0, y0, x1, y1, line, brand::HAIRLINE, 1.0);
    // The top edge lit a little, as paper catching the light.
    c.rect(x0 + line, y0 + line, x1 - line, y0 + 2.0 * line, brand::mix(brand::HAIRLINE, brand::EDGE, 0.45), 0.7);
    // The mark, as large as its room, whole pixels.
    let mark = px(36.0) as u32;
    c.mark((x0 + px(18.0)) as i32, ((y0 + y1) / 2.0 - mark as f32 / 2.0).round() as i32, mark);
    c.text(l.text_x, l.eyebrow, "PORT GELLHORN", Font::caps(px(10.5)), brand::MUTED, 1.0);
    let ready = matches!(says, Says::Shaders { ready: true, .. });
    let count = count(says);
    let count_w = count.as_ref().map_or(0.0, |s| brand::width(s, l.count_font) + px(16.0));
    let room = l.text_right - l.text_x - count_w;
    let said = brand::fitted(&message(says), l.message_font, room);
    c.text(l.text_x, l.message, &said, l.message_font, brand::CREAM, 1.0);
    if let Some(count) = count {
        c.text_right(l.text_right, l.message, &count, l.count_font, if ready { brand::TEAL } else { brand::LILAC }, 1.0);
    }
    if let Some(bar) = l.bar {
        fill_bar(&mut c, bar, target(says));
    }
    *PAINTED.lock().unwrap_or_else(|e| e.into_inner()) = l.bar.map(|bar| ((l.w, l.h), bar));
    Some((l.w, l.h, c.pixels()))
}

/// The bar's track and its fill to `fill`, the sunset along the whole bar: the blend pass draws the same.
fn fill_bar(c: &mut Canvas, (x0, y0, x1, y1): (u32, u32, u32, u32), fill: f32) {
    let wide = (x1 - x0) as f32;
    for x in x0..x1 {
        let along = (x - x0) as f32;
        let edge = (fill * wide - along).clamp(0.0, 1.0);
        let colour = brand::mix(brand::HAIRLINE, brand::ramp(&brand::SUNSET, (along + 0.5) / wide), edge);
        for y in y0..y1 {
            c.put(x as i32, y as i32, colour, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_in_eased_and_leaves_faster() {
        let now = Instant::now();
        let enter = Tween { from: 0.0, to: 1.0, at: now, long: ENTER, even: false };
        assert!(enter.value(now + ENTER / 4) > 0.6, "eased out: most of the way early");
        assert_eq!(enter.value(now + ENTER), 1.0);
        assert!(LEAVE < ENTER);
        let fill = Tween { from: 0.2, to: 0.4, at: now, long: FILL, even: true };
        assert!((fill.value(now + FILL / 2) - 0.3).abs() < 1e-4, "the bar fills evenly");
    }

    #[test]
    fn the_bar_ends_where_the_card_does() {
        let says = Says::Shaders { made: 3, of: 10, loading: false, ready: false };
        for height in [720, 1080, 1440, 2160] {
            let l = layout(&says, height);
            let (x0, y0, x1, y1) = l.bar.expect("a bar");
            assert!(x0 < x1 && y0 < y1 && x1 <= l.w && y1 <= l.h, "{height}");
            assert!((x1 as f32) <= l.card.2 && (y1 as f32) < l.card.3, "inside the card at {height}");
        }
    }

    /// The toast's pictures over a stand-in frame, at 1920 x 1080 and 2560 x 1440, into `GELLHORN_SHOTS` (a folder):
    /// `cargo test -p larp-gpu toast_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn toast_pictures() {
        let Some(dir) = std::env::var_os("GELLHORN_SHOTS").map(std::path::PathBuf::from) else { return };
        let cases = [
            ("making", Says::Shaders { made: 1042, of: 2884, loading: false, ready: false }),
            ("loading", Says::Shaders { made: 18310, of: 21877, loading: true, ready: false }),
            ("ready", Says::Shaders { made: 2884, of: 2884, loading: false, ready: true }),
            ("note", Says::Note("Frame generation: On (F11)".into())),
        ];
        for (w, h) in [(1920u32, 1080u32), (2560, 1440)] {
            for (name, says) in &cases {
                let (tw, th, px) = paint(says, w, h).expect("painted");
                let mut frame = brand::backdrop(w, h);
                brand::lay(&mut frame, w, &px, tw, ((w - tw) / 2, top(h)));
                // The top of the frame, where the toast is.
                let crop = (h / 4) as usize * w as usize;
                brand::write_png(&dir.join(format!("toast-{name}-{w}x{h}.png")), w, h / 4, &frame[..crop]);
                // The toast alone, three times as large, for its details.
                let (x0, y0) = ((w - tw) / 2, top(h));
                let zoom: Vec<[u8; 4]> = (0..th * 3)
                    .flat_map(|y| (0..tw * 3).map(move |x| (x, y)))
                    .map(|(x, y)| frame[((y0 + y / 3) * w + x0 + x / 3) as usize])
                    .collect();
                brand::write_png(&dir.join(format!("toast-{name}-{w}x{h}-zoom.png")), tw * 3, th * 3, &zoom);
            }
        }
    }
}
