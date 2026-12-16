//! Port Gellhorn's look in the game, the launcher's (`launcher/src/look.rs`, `launcher/DESIGN.md`): a printed
//! postcard of a coast at dusk. Its inks and colours, its three faces (Inter for what is read, Geist Mono for what is
//! measured or pressed, Instrument Serif for titles; all under the SIL Open Font License, the licenses beside them in
//! `assets/fonts`), and a canvas the panels are painted on: straight-alpha RGBA, shapes with smoothed edges, and text
//! drawn by GDI in our own faces (private to the process, `AddFontMemResourceEx`), a face Windows has standing in for
//! a text ours cannot write (Chinese, say).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

pub type Rgb = [u8; 3];

/// The eight inks of the pictures, from the night to the sun (the launcher's `mark::INKS`).
pub const INKS: [Rgb; 8] = [
    [0x12, 0x0c, 0x24],
    [0x24, 0x1a, 0x5e],
    [0x4b, 0x2a, 0x8f],
    [0x8e, 0x3a, 0x9d],
    [0xd9, 0x50, 0x8f],
    [0xff, 0x8a, 0x6b],
    [0xff, 0xc9, 0x8a],
    [0xff, 0xef, 0xc2],
];
pub const NIGHT: Rgb = INKS[0];
pub const DEEP: Rgb = INKS[1];
pub const VIOLET: Rgb = INKS[2];
pub const ROSE: Rgb = INKS[4];
pub const CORAL: Rgb = INKS[5];
pub const PEACH: Rgb = INKS[6];
/// Wells, a chosen row's ground.
pub const WELL: Rgb = [0x1e, 0x15, 0x3a];
/// Between rows; an ornament only.
pub const HAIRLINE: Rgb = [0x38, 0x29, 0x63];
/// The edge of what can be pressed.
pub const EDGE: Rgb = [0x7c, 0x6c, 0xb4];
/// Titles, names, what matters most.
pub const CREAM: Rgb = [0xff, 0xf4, 0xd6];
/// Text and values.
pub const LILAC: Rgb = [0xcb, 0xbe, 0xf0];
/// Notes, what is not chosen.
pub const MUTED: Rgb = [0xa8, 0x9b, 0xd1];
/// Where you are, the one thing to press.
pub const PINK: Rgb = [0xff, 0xb2, 0xc6];
/// Text on pink.
pub const PLUM: Rgb = [0x3b, 0x10, 0x3f];
/// Good, done.
pub const TEAL: Rgb = [0x7f, 0xe3, 0xd4];
/// May not be enough.
pub const GOLD: Rgb = [0xff, 0xd0, 0x8a];
/// What went wrong.
pub const FAULT: Rgb = [0xff, 0x80, 0x70];
/// The sun's ramp, for what fills up: rose, coral, peach.
pub const SUNSET: [Rgb; 3] = [ROSE, CORAL, PEACH];

/// A face as GDI knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Sans,
    SansMedium,
    Mono,
    Serif,
}

impl Face {
    fn name(self) -> &'static str {
        match self {
            Face::Sans => "Inter",
            Face::SansMedium => "Inter Medium",
            Face::Mono => "Geist Mono",
            Face::Serif => "Instrument Serif",
        }
    }

    /// Windows' own face for a text ours have no letters for.
    fn stand_in(self, cjk: bool) -> &'static str {
        match (cjk, self) {
            (true, _) => "Microsoft YaHei UI",
            (false, Face::Mono) => "Consolas",
            (false, Face::Serif) => "Georgia",
            (false, _) => "Segoe UI",
        }
    }
}

/// A face at a size (the em, in pixels) with letters spaced apart by `tracking` of the size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub face: Face,
    pub px: f32,
    pub tracking: f32,
}

impl Font {
    pub fn sans(px: f32) -> Font {
        Font { face: Face::Sans, px, tracking: 0.0 }
    }
    pub fn medium(px: f32) -> Font {
        Font { face: Face::SansMedium, px, tracking: 0.0 }
    }
    pub fn mono(px: f32) -> Font {
        Font { face: Face::Mono, px, tracking: 0.0 }
    }
    /// Spaced capitals of the machine, for what is pressed and for small headings (the caller sets the capitals).
    pub fn caps(px: f32) -> Font {
        Font { face: Face::Mono, px, tracking: 0.1 }
    }
    /// The serif, set a little tight as the launcher's titles are.
    pub fn serif(px: f32) -> Font {
        Font { face: Face::Serif, px, tracking: -0.012 }
    }
    /// The height of a capital above the baseline, about.
    pub fn cap(&self) -> f32 {
        self.px * if self.face == Face::Serif { 0.66 } else { 0.72 }
    }
}

/// Our faces, made known to GDI once for the process. False if one was refused (the texts then stand in Windows').
pub fn fonts() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        const FILES: [&[u8]; 4] = [
            include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
            include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
            include_bytes!("../../assets/fonts/GeistMono-Regular.ttf"),
            include_bytes!("../../assets/fonts/InstrumentSerif-Regular.ttf"),
        ];
        FILES.iter().all(|file| {
            let mut count = 0u32;
            // SAFETY: the font's bytes live as long as the process; GDI keeps its own copy and writes the count of
            // faces it found (the binding has the pointer const).
            let handle = unsafe {
                windows_sys::Win32::Graphics::Gdi::AddFontMemResourceEx(
                    file.as_ptr().cast(),
                    file.len() as u32,
                    std::ptr::null(),
                    (&raw mut count).cast_const(),
                )
            };
            !handle.is_null() && count > 0
        })
    })
}

/// A text's coverage: its size, where its baseline is from its top, and one byte a pixel.
struct Mask {
    w: u32,
    h: u32,
    ascent: f32,
    width: f32,
    cover: Vec<u8>,
}

/// A memory DC with a 32-bit picture GDI draws text into, white on black, and what it made, per thread.
struct Gdi {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    bits: *mut u8,
    bw: u32,
    bh: u32,
    fonts: HashMap<(&'static str, u32), windows_sys::Win32::Graphics::Gdi::HFONT>,
    masks: HashMap<(Face, u32, i32, String), Rc<Mask>>,
    widths: HashMap<(Face, u32, i32, String), f32>,
}

thread_local! {
    static GDI: RefCell<Option<Gdi>> = const { RefCell::new(None) };
}

impl Drop for Gdi {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject};
        // SAFETY: ours, the DC first so that nothing of ours is selected into a live one.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
        }
    }
}

/// How many times larger text is drawn than asked and then brought down: GDI fits small letters to whole pixels,
/// which spaces them unevenly; drawn large and averaged down they keep their shapes and their places.
const TIMES: u32 = 4;

impl Gdi {
    fn new() -> Option<Gdi> {
        use windows_sys::Win32::Graphics::Gdi::*;
        fonts();
        let (bw, bh) = (4096u32, 640u32);
        // SAFETY: a memory DC and a DIB section of our own, selected into it for the thread's life.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = bw as i32;
            bi.bmiHeader.biHeight = -(bh as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            Some(Gdi { dc, bitmap, bits: bits.cast(), bw, bh, fonts: HashMap::new(), masks: HashMap::new(), widths: HashMap::new() })
        }
    }

    /// Selects `name` at `px` pixels (the em) into the DC.
    fn select(&mut self, name: &'static str, px: u32) {
        use windows_sys::Win32::Graphics::Gdi::*;
        let font = *self.fonts.entry((name, px)).or_insert_with(|| {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: a plain font creation, deleted with the DC.
            unsafe {
                CreateFontW(
                    -(px as i32),
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    u32::from(DEFAULT_CHARSET),
                    u32::from(OUT_TT_PRECIS),
                    u32::from(CLIP_DEFAULT_PRECIS),
                    u32::from(ANTIALIASED_QUALITY),
                    u32::from(VARIABLE_PITCH | FF_SWISS),
                    wide.as_ptr(),
                )
            }
        });
        // SAFETY: our DC and a font of ours.
        unsafe { SelectObject(self.dc, font) };
    }

    /// The face that writes every letter of `wide`: ours if it has them all, else Windows' stand-in.
    fn face_for(&mut self, face: Face, wide: &[u16]) -> &'static str {
        use windows_sys::Win32::Graphics::Gdi::GetGlyphIndicesW;
        self.select(face.name(), 32);
        let mut glyphs = vec![0u16; wide.len()];
        // SAFETY: our DC with a font selected; `glyphs` as long as the text.
        let done = unsafe { GetGlyphIndicesW(self.dc, wide.as_ptr(), wide.len() as i32, glyphs.as_mut_ptr(), 1) };
        let missing = done == u32::MAX || wide.iter().zip(&glyphs).any(|(&u, &g)| g == 0xFFFF && u > 0x20);
        if missing {
            let cjk = String::from_utf16_lossy(wide).chars().any(|c| larp_core::i18n::char_width(c) > 1);
            face.stand_in(cjk)
        } else {
            face.name()
        }
    }

    fn key(text: &str, font: Font) -> (Face, u32, i32, String) {
        (font.face, (font.px * 8.0).round() as u32, (font.tracking * 1000.0).round() as i32, text.to_owned())
    }

    /// The text's width at `font`, in pixels.
    fn width(&mut self, text: &str, font: Font) -> f32 {
        let key = Self::key(text, font);
        if let Some(&w) = self.widths.get(&key) {
            return w;
        }
        let w = self.mask(text, font).map_or(0.0, |m| m.width);
        self.widths.insert(key, w);
        w
    }

    /// The text's coverage at `font`, drawn [`TIMES`] as large (less for a text too wide or too tall for the DIB).
    fn mask(&mut self, text: &str, font: Font) -> Option<Rc<Mask>> {
        use windows_sys::Win32::Foundation::SIZE;
        use windows_sys::Win32::Graphics::Gdi::*;
        if text.is_empty() || font.px < 1.0 {
            return None;
        }
        let key = Self::key(text, font);
        if let Some(m) = self.masks.get(&key) {
            return Some(m.clone());
        }
        if self.masks.len() > 3000 {
            self.masks.clear();
            self.widths.clear();
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        let name = self.face_for(font.face, &wide);
        let extent = |g: &mut Gdi, times: u32| {
            let px = (font.px * times as f32).round().max(1.0) as u32;
            g.select(name, px);
            let mut sz = SIZE::default();
            // SAFETY: our DC with the font selected; the text and its length.
            unsafe {
                SetTextCharacterExtra(g.dc, (font.tracking * px as f32).round() as i32);
                GetTextExtentPoint32W(g.dc, wide.as_ptr(), wide.len() as i32, &mut sz);
            }
            sz
        };
        let mut times = TIMES;
        let mut sz = extent(self, times);
        while times > 1 && (sz.cx as u32 + 8 * times > self.bw || sz.cy as u32 + 4 * times > self.bh) {
            times -= 1;
            sz = extent(self, times);
        }
        // SAFETY: a plain struct of numbers; our DC with the font selected fills it.
        let mut tm: TEXTMETRICW = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { GetTextMetricsW(self.dc, &mut tm) };
        // A little room at the right and under the text for what reaches past its own box (italic ends, descenders).
        let (w, h) = (((sz.cx.max(1) as u32).div_ceil(times) + 3).min(self.bw / times), ((sz.cy.max(1) as u32).div_ceil(times) + 2).min(self.bh / times));
        let (lw, lh) = (w * times, h * times);
        // SAFETY: inside the DIB (bw x bh x 4 bytes): `lw` <= bw and `lh` <= bh.
        unsafe {
            for row in 0..lh {
                std::ptr::write_bytes(self.bits.add((row * self.bw * 4) as usize), 0, (lw * 4) as usize);
            }
            TextOutW(self.dc, 0, 0, wide.as_ptr(), wide.len() as i32);
            GdiFlush();
        }
        let mut sum = vec![0u32; (w * h) as usize];
        for row in 0..lh {
            // SAFETY: a row of the DIB inside it.
            let line = unsafe { std::slice::from_raw_parts(self.bits.add((row * self.bw * 4) as usize), (lw * 4) as usize) };
            let out = &mut sum[((row / times) * w) as usize..][..w as usize];
            for (col, p) in line.chunks_exact(4).enumerate() {
                out[col / times as usize] += u32::from(p[0].max(p[1]).max(p[2]));
            }
        }
        let whole = (times * times * 255) as f32;
        // (Thin strokes averaged down look faint: lifted a little.)
        let cover = sum.iter().map(|&v| ((v as f32 / whole).powf(0.85) * 255.0).round() as u8).collect();
        let m = Rc::new(Mask { w, h, ascent: tm.tmAscent as f32 / times as f32, width: sz.cx as f32 / times as f32, cover });
        self.masks.insert(key, m.clone());
        Some(m)
    }
}

fn with_gdi<T>(f: impl FnOnce(&mut Gdi) -> T) -> Option<T> {
    GDI.with(|g| {
        let mut g = g.borrow_mut();
        if g.is_none() {
            *g = Gdi::new();
        }
        g.as_mut().map(f)
    })
}

/// A picture being painted: straight-alpha RGBA, rows top to bottom.
pub struct Canvas {
    pub w: u32,
    pub h: u32,
    px: Vec<[u8; 4]>,
}

/// `t` in [0, 1] eased out (a quintic: fast at first, settling softly).
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(5)
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round().clamp(0.0, 255.0) as u8)
}

/// The colour at `t` along a ramp of evenly spaced stops.
pub fn ramp(stops: &[Rgb], t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (t.floor() as usize).min(stops.len().saturating_sub(2));
    mix(stops[i], stops[(i + 1).min(stops.len() - 1)], t - i as f32)
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas {
        Canvas { w, h, px: vec![[0; 4]; (w * h) as usize] }
    }

    /// The picture as straight-alpha RGBA.
    pub fn pixels(self) -> Vec<[u8; 4]> {
        self.px
    }

    /// The whole picture a ground coloured down its height by `stops`, `a` solid; what was painted goes. Written row by
    /// row, as a full-screen picture's ground should be.
    pub fn ground(&mut self, stops: &[Rgb], a: f32) {
        let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        let h = self.h.max(1) as f32;
        for (y, row) in self.px.chunks_exact_mut(self.w.max(1) as usize).enumerate() {
            let c = ramp(stops, (y as f32 + 0.5) / h);
            row.fill([c[0], c[1], c[2], alpha]);
        }
    }

    /// `top` laid over this picture with its top left at (x, y).
    pub fn lay(&mut self, top: &Canvas, x: i32, y: i32) {
        for (i, p) in top.px.iter().enumerate() {
            if p[3] > 0 {
                let (tx, ty) = ((i as u32 % top.w) as i32, (i as u32 / top.w) as i32);
                self.put(x + tx, y + ty, [p[0], p[1], p[2]], f32::from(p[3]) / 255.0);
            }
        }
    }

    /// `rgb` at `a` over the pixel at (x, y).
    pub fn put(&mut self, x: i32, y: i32, rgb: Rgb, a: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.px[(y as u32 * self.w + x as u32) as usize];
        let under = f32::from(p[3]) / 255.0;
        let out = a + under * (1.0 - a);
        if out <= 0.0 {
            return;
        }
        for i in 0..3 {
            p[i] = ((f32::from(rgb[i]) * a + f32::from(p[i]) * under * (1.0 - a)) / out).round().clamp(0.0, 255.0) as u8;
        }
        p[3] = (out * 255.0).round() as u8;
    }

    /// A rectangle, its edges smoothed where they fall inside a pixel.
    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32) {
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(self.h as i32) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(self.w as i32) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                self.put(x, y, rgb, a * cx * cy);
            }
        }
    }

    /// A line around a rectangle, `t` thick, inside it.
    #[allow(clippy::too_many_arguments)]
    pub fn outline(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, rgb: Rgb, a: f32) {
        self.rect(x0, y0, x1, y0 + t, rgb, a);
        self.rect(x0, y1 - t, x1, y1, rgb, a);
        self.rect(x0, y0 + t, x0 + t, y1 - t, rgb, a);
        self.rect(x1 - t, y0 + t, x1, y1 - t, rgb, a);
    }

    /// A rectangle coloured along its width by `stops`.
    pub fn across(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, stops: &[Rgb], a: f32) {
        let span = (x1 - x0).max(1.0);
        for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(self.w as i32) {
            let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
            let c = ramp(stops, (x as f32 + 0.5 - x0) / span);
            for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(self.h as i32) {
                let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
                self.put(x, y, c, a * cx * cy);
            }
        }
    }

    /// A rectangle coloured along its height by `stops`, at `a(row's place, 0 to 1)`.
    pub fn down(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, stops: &[Rgb], a: impl Fn(f32) -> f32) {
        let span = (y1 - y0).max(1.0);
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(self.h as i32) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            let t = (y as f32 + 0.5 - y0) / span;
            let (c, at) = (ramp(stops, t), a(t));
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(self.w as i32) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                self.put(x, y, c, at * cx * cy);
            }
        }
    }

    /// A shape by its signed distance (negative inside) over its box, smoothed at the edge.
    pub fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, d: impl Fn(f32, f32) -> f32) {
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(self.h as i32) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(self.w as i32) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.put(x, y, rgb, a * cover);
                }
            }
        }
    }

    /// The signed distance to a rectangle with corners rounded by `r`.
    pub fn round_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> impl Fn(f32, f32) -> f32 {
        move |px, py| {
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
            let (qx, qy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
            (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)) - r
        }
    }

    /// A soft shadow of a rectangle, `blur` wide, `a` at its darkest, dropped `drop` down.
    #[allow(clippy::too_many_arguments)]
    pub fn shadow(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, blur: f32, drop: f32, a: f32) {
        let d = Self::round_rect(x0, y0 + drop, x1, y1 + drop, blur * 0.5);
        let (bx0, by0, bx1, by1) = (x0 - blur, y0 + drop - blur, x1 + blur, y1 + drop + blur);
        for y in (by0.floor() as i32).max(0)..(by1.ceil() as i32).min(self.h as i32) {
            for x in (bx0.floor() as i32).max(0)..(bx1.ceil() as i32).min(self.w as i32) {
                let t = (d(x as f32 + 0.5, y as f32 + 0.5) / blur + 0.5).clamp(0.0, 1.0);
                let s = 1.0 - t * t * (3.0 - 2.0 * t);
                self.put(x, y, [0, 0, 0], a * s * s);
            }
        }
    }

    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb, a: f32) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, a, |px, py| (px - cx).hypot(py - cy) - r);
    }

    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32, rgb: Rgb, a: f32) {
        self.shape((cx - r - t, cy - r - t, cx + r + t, cy + r + t), rgb, a, |px, py| ((px - cx).hypot(py - cy) - r).abs() - t / 2.0);
    }

    pub fn capsule(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: Rgb, a: f32) {
        let r = h / 2.0;
        let (ax, bx, cy) = (x + r, x + w - r, y + r);
        self.shape((x, y, x + w, y + h), rgb, a, |px, py| (px - px.clamp(ax, bx)).hypot(py - cy) - r);
    }

    pub fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb, a: f32) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, a, |px, py| {
            let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
            (px - ax - s * dx).hypot(py - ay - s * dy) - r
        });
    }

    /// A chevron pointing left or right, its middle at (x, y), `h` high.
    pub fn chevron(&mut self, x: f32, y: f32, h: f32, right: bool, rgb: Rgb, a: f32) {
        let w = h * 0.42 * if right { 1.0 } else { -1.0 };
        let t = (h * 0.12).max(1.2);
        self.line((x - w / 2.0, y - h / 2.0), (x + w / 2.0, y), t, rgb, a);
        self.line((x + w / 2.0, y), (x - w / 2.0, y + h / 2.0), t, rgb, a);
    }

    /// Port Gellhorn's mark, the launcher's (a sun going down behind a water line, 32 x 32 dots), `size` pixels
    /// square with its top left at (x, y), whole pixels: each pixel takes the dot it falls on, as pixel art is
    /// scaled.
    pub fn mark(&mut self, x: i32, y: i32, size: u32) {
        let dots = mark();
        for py in 0..size {
            for px in 0..size {
                let i = (py * 32 / size.max(1)) * 32 + px * 32 / size.max(1);
                if let Some(ink) = dots[i as usize] {
                    self.put(x + px as i32, y + py as i32, ink, 1.0);
                }
            }
        }
    }

    /// A band printed in the inks, as the launcher's pictures are: `tone(x, y)` (0 to 7, from the night to the sun)
    /// at each dot, the dots `dot` pixels square, between two inks an ordered dither.
    #[allow(clippy::too_many_arguments)]
    pub fn print(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, dot: f32, a: f32, tone: impl Fn(f32, f32) -> f32) {
        let dot = dot.max(1.0);
        let (cols, rows) = (((x1 - x0) / dot).ceil() as usize, ((y1 - y0) / dot).ceil() as usize);
        for r in 0..rows {
            for c in 0..cols {
                let (fx, fy) = ((c as f32 + 0.5) / cols as f32, (r as f32 + 0.5) / rows as f32);
                let ink = INKS[((tone(fx, fy) + bayer(c, r)).max(0.0) as usize).min(7)];
                let (px0, py0) = (x0 + c as f32 * dot, y0 + r as f32 * dot);
                self.rect(px0, py0, (px0 + dot).min(x1), (py0 + dot).min(y1), ink, a);
            }
        }
    }

    /// `text` at `font`, its baseline at `base` and its left at `x`; its width.
    pub fn text(&mut self, x: f32, base: f32, text: &str, font: Font, rgb: Rgb, a: f32) -> f32 {
        let Some(m) = with_gdi(|g| g.mask(text, font)).flatten() else {
            return 0.0;
        };
        let (x0, y0) = (x.round() as i32, (base - m.ascent).round() as i32);
        for yy in 0..m.h {
            for xx in 0..m.w {
                let c = m.cover[(yy * m.w + xx) as usize];
                if c > 0 {
                    self.put(x0 + xx as i32, y0 + yy as i32, rgb, a * f32::from(c) / 255.0);
                }
            }
        }
        m.width
    }

    /// [`Canvas::text`] ending at `right`; where it begins.
    pub fn text_right(&mut self, right: f32, base: f32, text: &str, font: Font, rgb: Rgb, a: f32) -> f32 {
        let x = right - width(text, font);
        self.text(x, base, text, font, rgb, a);
        x
    }

    /// [`Canvas::text`] with its middle at `mid`.
    pub fn text_centred(&mut self, mid: f32, base: f32, text: &str, font: Font, rgb: Rgb, a: f32) {
        self.text(mid - width(text, font) / 2.0, base, text, font, rgb, a);
    }
}

/// The width of `text` at `font`, in pixels.
pub fn width(text: &str, font: Font) -> f32 {
    with_gdi(|g| g.width(text, font)).unwrap_or(0.0)
}

/// `text` cut with "…" to fit `room`.
pub fn fitted(text: &str, font: Font, room: f32) -> String {
    if width(text, font) <= room {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    for n in (0..chars.len()).rev() {
        let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "…";
        if width(&cut, font) <= room {
            return cut;
        }
    }
    String::new()
}

/// `text` broken into lines no wider than `room` (between words, or between any two characters of Chinese).
pub fn wrap(text: &str, font: Font, room: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let cjk = text.chars().any(|c| larp_core::i18n::char_width(c) > 1);
    let pieces: Vec<String> =
        if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
    for p in pieces {
        let next = format!("{line}{p}");
        if !line.is_empty() && width(next.trim_end(), font) > room {
            lines.push(line.trim_end().to_owned());
            line = p;
        } else {
            line = next;
        }
    }
    if !line.trim().is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    lines
}

/// 0 to 1, the threshold of an ordered dither at a dot: 8 by 8, as in a printed picture.
fn bayer(x: usize, y: usize) -> f32 {
    let (mut value, mut x, mut y) = (0, x, y);
    for _ in 0..3 {
        value = value * 4 + [[0, 2], [3, 1]][y % 2][x % 2];
        (x, y) = (x / 2, y / 2);
    }
    value as f32 / 64.0
}

/// The mark's dots, row by row (none at its cut corners), as the launcher draws its icon.
fn mark() -> &'static [Option<Rgb>; 1024] {
    static MARK: OnceLock<[Option<Rgb>; 1024]> = OnceLock::new();
    MARK.get_or_init(|| {
        std::array::from_fn(|i| {
            let (x, y) = (i % 32, i / 32);
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 17.5);
            let corner = (x == 0 || x == 31) && !(2..30).contains(&y) || (y == 0 || y == 31) && !(2..30).contains(&x);
            let sun = y < 20 && dx * dx + dy * dy < 72.0;
            let tone = if sun {
                7.0 - (y as f32 - 9.0) * 0.17
            } else if y < 20 {
                1.2 + y as f32 * 0.14
            } else if y % 3 == 2 && (dx.abs() < 12.0 - (y - 20) as f32 * 0.7) {
                5.2
            } else {
                0.0
            };
            (!corner).then(|| INKS[((tone + bayer(x, y)) as usize).min(7)])
        })
    })
}

/// Whether Windows is set to show motion ("Show animations in Windows"); read once.
pub fn moves() -> bool {
    static MOVES: OnceLock<bool> = OnceLock::new();
    *MOVES.get_or_init(|| {
        use windows::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
        let mut on = windows::core::BOOL(1);
        // SAFETY: a query into a BOOL of ours.
        let read = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))
        };
        read.is_err() || on.as_bool()
    })
}

/// Writes `px` (`w` x `h`, straight RGBA) over a backdrop as a PNG at `path` (stored, not compressed): the panels'
/// pictures for a look outside the game (tests, here and in the settings menu's crate).
#[doc(hidden)]
pub fn write_png(path: &std::path::Path, w: u32, h: u32, px: &[[u8; 4]]) {
    fn crc(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    let mut raw = Vec::with_capacity(((w * 3 + 1) * h) as usize);
    for row in px.chunks_exact(w as usize) {
        raw.push(0);
        for p in row {
            raw.extend_from_slice(&p[..3]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(block) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + u32::from(v)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    std::fs::write(path, out).expect("picture written");
}

/// A stand-in for the game's picture under a panel, `w` x `h`: a dusk sky over a city, bright and busy enough to
/// show how a panel reads over a frame; `pictures` lays a panel's pixels over it at (x, y).
#[doc(hidden)]
pub fn backdrop(w: u32, h: u32) -> Vec<[u8; 4]> {
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let sky = ramp(&[[40, 60, 110], [190, 120, 140], [250, 200, 150]], fy * 1.4);
            let building = ((fx * 23.0).sin() * 0.5 + 0.5) * 0.25 + 0.55 < fy && ((fx * 61.0).floor() as i32) % 3 != 0;
            let c = if building { mix([30, 30, 44], [80, 70, 90], ((x / 7 + y / 11) % 5) as f32 / 8.0) } else { sky };
            px.push([c[0], c[1], c[2], 255]);
        }
    }
    px
}

/// `top` (straight RGBA, `tw` wide) laid over `under` (`w` wide) at (x, y).
#[doc(hidden)]
pub fn lay(under: &mut [[u8; 4]], w: u32, top: &[[u8; 4]], tw: u32, (x, y): (u32, u32)) {
    for (row, line) in top.chunks_exact(tw as usize).enumerate() {
        for (col, p) in line.iter().enumerate() {
            let at = ((y as usize + row) * w as usize) + x as usize + col;
            if at >= under.len() || x as usize + col >= w as usize {
                continue;
            }
            let a = f32::from(p[3]) / 255.0;
            let d = &mut under[at];
            for i in 0..3 {
                d[i] = (f32::from(p[i]) * a + f32::from(d[i]) * (1.0 - a)).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_faces_are_known_to_gdi() {
        assert!(fonts());
        let names = with_gdi(|g| {
            [Face::Sans, Face::SansMedium, Face::Mono, Face::Serif].map(|f| {
                g.select(f.name(), 20);
                let mut name = [0u16; 64];
                // SAFETY: our DC with a font selected; the buffer and its length.
                let n = unsafe { windows_sys::Win32::Graphics::Gdi::GetTextFaceW(g.dc, name.len() as i32, name.as_mut_ptr()) };
                String::from_utf16_lossy(&name[..n.max(0) as usize]).trim_end_matches('\0').to_owned()
            })
        })
        .expect("a DC");
        assert_eq!(names, ["Inter", "Inter Medium", "Geist Mono", "Instrument Serif"]);
    }

    #[test]
    fn a_text_ours_cannot_write_stands_in_windows_face() {
        let faces = with_gdi(|g| {
            let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
            (g.face_for(Face::Sans, &wide("Settings")), g.face_for(Face::Sans, &wide("设置")))
        })
        .expect("a DC");
        assert_eq!(faces, ("Inter", "Microsoft YaHei UI"));
    }

    #[test]
    fn text_is_drawn_and_measured() {
        let mut c = Canvas::new(200, 40);
        let w = c.text(4.0, 28.0, "Port Gellhorn", Font::sans(16.0), CREAM, 1.0);
        assert!(w > 60.0 && w < 160.0, "{w}");
        assert!(c.pixels().iter().any(|p| p[3] > 200));
    }
}
