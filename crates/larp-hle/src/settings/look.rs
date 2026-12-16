//! The settings menu (F10) in Port Gellhorn's look, the launcher's: the night ground over the whole picture, the mark
//! and the title at the top, the tabs in spaced capitals with a pink line under the one shown, the rows of the tab on
//! the left (ruled, not boxed) and what the row picked does on the right. The rows, their values and what changing them
//! does are the menu's (`super::menu`); this file says which tab and section a row is in and how it all looks.
//!
//! Painted on the processor (`larp_gpu::overlay::brand`: Inter, Geist Mono and Instrument Serif) into a picture the
//! size of the output only when something changes, and blended over the game by each pixel's alpha
//! (`larp_gpu::overlay`): the ground as see-through as the menu's own row says, the text and the controls solid. The
//! layout is that of a 1920 x 1080 reference, scaled and kept in a 16:9 area in the middle. M switches to the classic
//! panel; where GDI writes no letters the classic panel is shown instead.

use std::sync::Arc;

use larp_game::settings::{Page, When};
use larp_gpu::overlay::brand::{self, CREAM, Canvas, DEEP, EDGE, Font, GOLD, HAIRLINE, LILAC, MUTED, NIGHT, PINK, PLUM, TEAL, WELL};

use crate::modules::gameinput::mouse;

use super::State;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

/// Where the cursor is in the new look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked (an index into the tab's rows).
    row: Vec<usize>,
    /// Asking whether to reset the tab's options to their defaults.
    ask_reset: bool,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
}

/// A row of a tab: an option (an index into the state's) or the menu's style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
    Style,
    Console,
    See,
    /// The size of the new look's text.
    Text,
    /// NVIDIA's shader heap.
    Heap,
    /// One of `super::extra::STARTS`.
    Start(usize),
    /// Writes every F10 setting to a shareable `.ini` (`super::share`).
    Export,
    /// Reads such a file, chosen in a dialog, and applies it.
    Import,
    /// Starts the game again (two presses).
    Restart,
    /// Keyboard driving (takes effect after a restart).
    KeyboardDriving,
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

struct Tab {
    name: &'static str,
    sections: Vec<Section>,
}

/// The tested options' places: tab, then its sections and their keys, what a player changes most first. A key that is
/// not an option is passed over; `*style` is the menu's style, `+key` a start option (`super::extra`). What only the
/// layer's own tests need (the console it plays, the memory budgets, the presenter of DLSS's frames) is in the last
/// tab, Advanced.
const LAYOUT: &[(&str, &[(&str, &[&str])])] = &[
    (
        "look.tab.graphics",
        &[
            ("look.section.detail", &["+graphics_preset", "texture_detail", "taa"]),
            ("look.section.upscaler", &["upscaler", "upscaler_mode", "upscaler_sharpening", "scaling_mode"]),
            ("look.section.generation", &["frame_generation", "frame_generator"]),
            ("look.section.latency", &["antilag2", "reflex"]),
            ("look.section.frame_rate", &["frame_rate", "sync_interval"]),
            ("look.section.blur", &["motion_blur", "motion_blur_limit", "motion_blur_scale"]),
        ],
    ),
    (
        "look.tab.hud",
        &[
            (
                "look.section.panels",
                &["+panel_shown", "+perf_overlay", "+panel_corner", "+panel_scale", "+panel_opacity", "+panel_color"],
            ),
            ("look.section.panel_small", &["+panel_small_detail"]),
            ("look.section.radar", &["hud_placement", "hud_scale"]),
            ("look.section.indicators", &["+advisor"]),
        ],
    ),
    (
        "look.tab.display",
        &[
            ("look.section.output", &["+display_mode", "resolution", "+stretch"]),
            ("look.section.image", &["gamma", "exposure"]),
            ("look.section.language", &["language"]),
            ("look.section.menu", &["*see", "*text", "*export", "*import", "*restart"]),
        ],
    ),
    (
        "look.tab.controls",
        &[
            ("look.section.mouse", &["+sensitivity", "+invert_y", "+wheel_invert"]),
            ("look.section.camera", &["first_person", "+vehicle_auto_center"]),
            ("look.section.vehicle", &["*keyboard_driving"]),
            ("look.section.pad", &["+controls", "+prompts", "+ds_triggers"]),
        ],
    ),
    (
        "look.tab.advanced",
        &[
            ("look.section.memory", &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"]),
            ("look.section.compat", &["+fg_backend", "+mfg_unlocker", "*console"]),
        ],
    ),
];

/// The untested options' tabs, by their keys.
const UNTESTED_TABS: [&str; 4] = ["look.tab.quality", "look.tab.shadows", "look.tab.textures", "look.tab.water"];

fn untested_tab(key: &str) -> usize {
    if key.contains("shadow") || key.starts_with("rt_") {
        1
    } else if key.starts_with("water") || key.starts_with("volumetrics") {
        3
    } else if key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("texture")
        || key.contains("mip")
        || key.contains("cull")
        || key.contains("decoration")
    {
        2
    } else {
        0
    }
}

/// The tabs with the options there are, every option in one of them.
fn tabs(s: &State) -> Vec<Tab> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    let mut tabs: Vec<Tab> = LAYOUT
        .iter()
        .map(|(name, sections)| Tab {
            name,
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .filter_map(|&k| {
                            if k == "*style" {
                                return Some(Item::Style);
                            }
                            if k == "*see" {
                                return Some(Item::See);
                            }
                            if k == "*text" {
                                return Some(Item::Text);
                            }
                            if k == "*heap" {
                                return Some(Item::Heap);
                            }
                            if k == "*restart" {
                                return Some(Item::Restart);
                            }
                            if k == "*export" {
                                return Some(Item::Export);
                            }
                            if k == "*import" {
                                return Some(Item::Import);
                            }
                            if k == "*keyboard_driving" {
                                return Some(Item::KeyboardDriving);
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start);
                            }
                            if k == "*console" {
                                return Some(Item::Console);
                            }
                            let o = find(k).filter(|&o| s.opts[o].def.page == Page::Picture)?;
                            placed[o] = true;
                            Some(Item::Opt(o))
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // Tested options this layout does not name: under "Other" in the first tab.
    let other: Vec<Item> = (0..s.opts.len())
        .filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture)
        .map(Item::Opt)
        .collect();
    tabs[0].sections.push(Section { title: "look.section.other", items: other });
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if opt.def.page == Page::Untested {
            untested[untested_tab(opt.def.key)].push(Item::Opt(o));
        }
    }
    for (name, items) in UNTESTED_TABS.iter().zip(untested) {
        tabs.push(Tab { name, sections: vec![Section { title: "look.section.untested", items }] });
    }
    for t in &mut tabs {
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs.retain(|t| !t.sections.is_empty());
    tabs
}

fn rows(tab: &Tab) -> Vec<Item> {
    tab.sections.iter().flat_map(|s| s.items.iter().copied()).collect()
}

fn t(key: &str) -> &str {
    larp_core::i18n::text(key)
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        Item::Opt(o) if s.opts[o].env.is_none() => Some((s.opts[o].def.choices.len() + 1, menu::index(s.opts[o].wanted))),
        Item::Style => Some((2, usize::from(menu::classic(s)))),
        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if !super::extra::fixed(i) => Some((super::extra::STARTS[i].values.len(), super::extra::current(s, i))),
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::Console if !menu::console_fixed() => Some((2, usize::from(menu::series_s(s)))),
        Item::KeyboardDriving => Some((2, usize::from(mouse::keyboard_driving_wanted()))),
        _ => None,
    }
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            if menu::index(s.opts[o].wanted) != to {
                menu::change(s, o, menu::pick(to));
            }
        }
        Item::Style => {
            if (to == 1) != menu::classic(s) {
                menu::switch_style(s);
            }
        }
        Item::Text => menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0)),
        Item::Heap => {
            let mb = super::extra::HEAPS[to];
            let now = super::extra::asked().or(super::extra::heap().flatten());
            if Some(mb) != now && !super::extra::set_heap(mb) {
                s.menu.note = Some(t("look.heap.refused").to_owned());
            }
        }
        Item::Start(i) => {
            if super::extra::current(s, i) != to {
                super::extra::set(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::Console => {
            if (to == 1) != menu::series_s(s) {
                menu::switch_console(s);
            }
        }
        Item::KeyboardDriving => menu::set_keyboard_driving(s, to != 0),
        Item::Restart | Item::Export | Item::Import => {}
    }
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    s.menu.look.row.resize(n, 0);
    s.menu.look.tab = s.menu.look.tab.min(n - 1);
    let tab = s.menu.look.tab;
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row[tab].min(list.len().saturating_sub(1));
    let armed = s.menu.note.as_deref() == Some(t("look.restart.again"));
    s.menu.note = None;
    // Reset the tab? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            for item in &list {
                if let Item::Opt(o) = *item
                    && s.opts[o].env.is_none()
                {
                    menu::change(s, o, None);
                }
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = list.get(at).and_then(|i| values_of(s, i)) else {
            s.menu.look.choosing = None;
            return;
        };
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            set_to(s, list[at], k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[tab] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.look.row[tab] = (at + 1) % list.len();
    } else if act & PREV_PAGE != 0 {
        s.menu.look.tab = (tab + n - 1) % n;
    } else if act & NEXT_PAGE != 0 {
        s.menu.look.tab = (tab + 1) % n;
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask_reset = true;
    } else if act & CONFIRM != 0
        && let Some((n, now)) = list.get(at).and_then(|i| values_of(s, i))
        && n > 2
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match list.get(at) {
            Some(Item::Export) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Some(Item::Import) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Some(Item::Restart) => {
                if act & CONFIRM != 0 {
                    if !armed {
                        s.menu.note = Some(t("look.restart.again").to_owned());
                    } else if !super::extra::restart() {
                        s.menu.note = Some(t("look.restart.failed").to_owned());
                    }
                }
            }
            Some(Item::Style) => {
                if act & RESET == 0 || menu::classic(s) {
                    menu::switch_style(s);
                }
            }
            Some(Item::Text) => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Some(Item::Heap) => {
                if act & RESET == 0 {
                    let now = super::extra::asked().or(super::extra::heap().flatten());
                    let to = match now {
                        Some(1024) if !back => 2048,
                        Some(2048) if back => 1024,
                        Some(mb @ (1024 | 2048)) => mb,
                        _ => if back { 2048 } else { 1024 },
                    };
                    if Some(to) != now && !super::extra::set_heap(to) {
                        s.menu.note = Some(t("look.heap.refused").to_owned());
                    }
                }
            }
            Some(&Item::Start(i)) if super::extra::STARTS[i].key == "graphics_preset" => {
                if act & CONFIRM != 0 {
                    super::extra::toggle_performance_preset(s);
                } else if act & RIGHT != 0 {
                    super::extra::apply_performance_preset(s);
                } else if act & (RESET | LEFT) != 0 {
                    super::extra::restore_performance_preset(s);
                }
            }
            Some(&Item::Start(i)) if super::extra::fixed(i) => {
                s.menu.note = Some(t("look.start.fixed").to_owned());
            }
            Some(&Item::Start(i)) => {
                let n = super::extra::STARTS[i].values.len();
                let now = super::extra::current(s, i);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                super::extra::set(s, i, to);
            }
            Some(Item::See) => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Some(Item::Console) if menu::console_fixed() => {
                s.menu.note = Some(t("look.console.cli").to_owned());
            }
            Some(Item::Console) => {
                if act & RESET == 0 || menu::series_s(s) {
                    menu::switch_console(s);
                }
            }
            Some(Item::KeyboardDriving) => {
                let now = usize::from(mouse::keyboard_driving_wanted());
                let to = if act & RESET != 0 { 0 } else { 1 - now };
                if to != now {
                    menu::set_keyboard_driving(s, to != 0);
                }
            }
            Some(&Item::Opt(o)) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => menu::change(s, o, None),
                None => {
                    let count = s.opts[o].def.choices.len() + 1;
                    let now = menu::index(s.opts[o].wanted);
                    let next = if back { (now + count - 1) % count } else { (now + 1) % count };
                    menu::change(s, o, menu::pick(next));
                }
            },
            None => {}
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}

/// A row's control at the right of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Control {
    /// Off or on, as the launcher's two choices side by side.
    Switch(bool),
    /// One of a list: the value between two arrows (one value: something to press).
    Choice,
}

/// A line of the list as it is laid out.
#[derive(Clone)]
enum Line {
    Heading(String),
    /// `later`: a change takes effect at the next start; `pending`: one waits for it.
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool, later: bool },
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it.
#[derive(Clone)]
struct View {
    title: String,
    tabs: Vec<String>,
    /// The tabs before this one are the tested options'; the untested ones stand apart after them.
    tested: usize,
    tab: usize,
    lines: Vec<Line>,
    picked: usize,
    help_title: String,
    help_text: String,
    options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub(super) choosing: Option<usize>,
    /// Notes under the help: what the warning part says (before a tab), then plain help.
    notes: Vec<String>,
    foot_note: Option<String>,
    pad: bool,
    ask_reset: bool,
    see: u8,
    /// The text's own scale (letters and button prompts, not the layout).
    text: f32,
    words: Words,
}

/// The look's own words in the language shown.
#[derive(Clone)]
struct Words {
    eyebrow: String,
    options: String,
    buttons: [(String, char); 5],
    reset_title: String,
    reset_text: String,
    yes: String,
    no: String,
    /// Off and on as the two choices of a switch say them.
    off_on: (String, String),
    /// How a note says that a change takes effect while the game runs (good news, in teal).
    live: [String; 2],
    /// A row's mark that its change takes effect at the next start.
    later: String,
    /// The foot's note while changes wait for the next start.
    pending: String,
}

fn upper(text: &str, chinese: bool) -> String {
    if chinese { text.to_owned() } else { text.to_uppercase() }
}

/// The sizes of the new look's text: kept value, message key, scale (as Darner's).
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

fn text_size(s: &State) -> (&'static str, &'static str, f32) {
    let kept = menu::value(s, "text");
    TEXTS.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(TEXTS[0])
}

/// The text size kept in the menu's file, by its name (`small` when none).
pub(super) fn text_name(s: &State) -> &'static str {
    text_size(s).0
}

/// The names of the text sizes, the default first.
pub(super) fn text_names() -> Vec<&'static str> {
    TEXTS.iter().map(|t| t.0).collect()
}

fn heap_name(mb: Option<u32>) -> String {
    match mb {
        Some(mb) => format!("{mb} MiB"),
        None => format!("512 MiB ({})", t("look.heap.driver_default")),
    }
}

fn console_name(series_s: bool) -> &'static str {
    if series_s { "Xbox Series S" } else { "Xbox Series X" }
}

/// Whether a start option takes effect at once (`super::extra::set`) rather than at the next start.
fn start_now(key: &str) -> bool {
    matches!(key, "display_mode" | "graphics_preset") || key.starts_with("panel_")
}

fn view(s: &State) -> View {
    let chinese = larp_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let style_words = [t("look.menu_style.new").to_owned(), t("look.menu_style.classic").to_owned()];
    let console_words = [console_name(false).to_owned(), console_name(true).to_owned()];
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    for section in &tabs[tab].sections {
        lines.push(Line::Heading(upper(t(section.title), chinese)));
        for item in &section.items {
            if n == at {
                picked = lines.len();
            }
            n += 1;
            lines.push(match *item {
                Item::Style => Line::Row {
                    label: t("look.menu_style.label").to_owned(),
                    value: style_words[usize::from(menu::classic(s))].clone(),
                    values: style_words.to_vec(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::Export => Line::Row {
                    label: t("look.share.export.label").to_owned(),
                    value: t("look.share.export.value").to_owned(),
                    values: vec![t("look.share.export.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::Import => Line::Row {
                    label: t("look.share.import.label").to_owned(),
                    value: t("look.share.import.value").to_owned(),
                    values: vec![t("look.share.import.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::Restart => Line::Row {
                    label: t("look.restart.label").to_owned(),
                    value: t("look.restart.value").to_owned(),
                    values: vec![t("look.restart.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::KeyboardDriving => {
                    let on = mouse::keyboard_driving_wanted();
                    let pending = on != crate::vehicle::keyboard_driving();
                    pending_any |= pending;
                    Line::Row {
                        label: t("controls.keyboard_driving.label").to_owned(),
                        value: t(if on { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
                        values: vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()],
                        control: Control::Switch(on),
                        dim: false,
                        pending,
                        later: true,
                    }
                }
                Item::Text => Line::Row {
                    label: t("look.text.label").to_owned(),
                    value: t(text_size(s).1).to_owned(),
                    values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::Heap => {
                    let read = super::extra::heap();
                    let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
                    pending_any |= pending;
                    let shown = super::extra::asked().map(Some).or(read);
                    Line::Row {
                        label: t("look.heap.label").to_owned(),
                        value: shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name),
                        values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                        control: Control::Choice,
                        dim: read.is_none(),
                        pending,
                        later: true,
                    }
                }
                Item::Start(i) => {
                    let o = &super::extra::STARTS[i];
                    let at = super::extra::current(s, i);
                    let fixed = super::extra::fixed(i);
                    let values: Vec<String> = o.values.iter().map(|v| super::extra::name(v.1).to_owned()).collect();
                    let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
                    Line::Row {
                        label: t(&format!("look.start.{}.label", o.key)).to_owned(),
                        value: values[at].clone(),
                        control: if off_on { Control::Switch(o.values[at].0 == "1") } else { Control::Choice },
                        values,
                        dim: fixed,
                        pending: false,
                        later: !start_now(o.key),
                    }
                }
                Item::See => Line::Row {
                    label: t("look.see.label").to_owned(),
                    value: format!("{} %", menu::see(s)),
                    values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                    later: false,
                },
                Item::Console => {
                    let chosen = menu::series_s(s);
                    let running = crate::console::current() == crate::console::Console::SeriesS;
                    let pending = !menu::console_fixed() && chosen != running;
                    pending_any |= pending;
                    Line::Row {
                        label: t("look.console.label").to_owned(),
                        value: console_words[usize::from(chosen)].clone(),
                        values: console_words.to_vec(),
                        control: Control::Choice,
                        dim: menu::console_fixed(),
                        pending,
                        later: true,
                    }
                }
                Item::Opt(o) => {
                    let opt = &s.opts[o];
                    let label = menu::setting_label(opt.def).to_owned();
                    match &opt.env {
                        Some((text, _)) => Line::Row {
                            label,
                            value: text.clone(),
                            values: vec![text.clone()],
                            control: Control::Choice,
                            dim: true,
                            pending: false,
                            later: false,
                        },
                        None => {
                            let values: Vec<String> = std::iter::once(opt.display_text(None))
                                .chain((0..opt.def.choices.len()).map(|i| opt.display_text(Some(i))))
                                .collect();
                            let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
                            let control = match opt.wanted {
                                Some(i) if texts == ["off", "on"] => Control::Switch(i == 1),
                                _ => Control::Choice,
                            };
                            let later = matches!(opt.when(s.live), When::Start(_));
                            let pending = opt.wanted != opt.running && later;
                            pending_any |= pending;
                            let values: Vec<String> = values.into_iter().enumerate().map(|(j, v)| with_size(s, opt, j.checked_sub(1), v)).collect();
                            let value = with_size(s, opt, opt.wanted, opt.display_text(opt.wanted));
                            Line::Row { label, value, values, control, dim: unused(s, opt), pending, later }
                        }
                    }
                }
            });
        }
    }
    let (help_title, help_text, options, mut notes) = match list.get(at) {
        Some(Item::Style) => (
            t("look.menu_style.label").to_owned(),
            t("look.menu_style.about").to_owned(),
            vec![(style_words[0].clone(), !menu::classic(s)), (style_words[1].clone(), menu::classic(s))],
            Vec::new(),
        ),
        Some(Item::Export) => (
            t("look.share.export.label").to_owned(),
            larp_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Import) => (
            t("look.share.import.label").to_owned(),
            t("look.share.import.about").to_owned(),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Restart) => (
            t("look.restart.label").to_owned(),
            t("look.restart.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::KeyboardDriving) => (
            t("controls.keyboard_driving.label").to_owned(),
            t("controls.about.keyboard_driving").to_owned(),
            vec![
                (t("menu.choice.off").to_owned(), !mouse::keyboard_driving_wanted()),
                (t("menu.choice.on").to_owned(), mouse::keyboard_driving_wanted()),
            ],
            vec![t("look.console.next").to_owned()],
        ),
        Some(Item::Text) => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Some(Item::Heap) => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", larp_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Some(&Item::Start(i)) => {
            let o = &super::extra::STARTS[i];
            let at = super::extra::current(s, i);
            let mut notes = if start_now(o.key) { Vec::new() } else { vec![t("look.console.next").to_owned()] };
            if super::extra::fixed(i) {
                notes.push(larp_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            (
                t(&format!("look.start.{}.label", o.key)).to_owned(),
                t(&format!("look.start.{}.about", o.key)).to_owned(),
                o.values.iter().enumerate().map(|(j, v)| (super::extra::name(v.1).to_owned(), j == at)).collect(),
                notes,
            )
        }
        Some(Item::See) => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Some(Item::Console) => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let mut notes = vec![t("look.console.next").to_owned()];
            if menu::console_fixed() {
                notes.push(t("look.console.cli").to_owned());
            }
            notes.push(format!("\t{}", larp_core::i18n::format("menu.status.this_run", &[&console_name(running)])));
            (
                t("look.console.label").to_owned(),
                t("look.console.about").to_owned(),
                vec![(console_words[0].clone(), !chosen), (console_words[1].clone(), chosen)],
                notes,
            )
        }
        Some(&Item::Opt(o)) => {
            let opt = &s.opts[o];
            // The default named for whose it is: the game's or Port Gellhorn's.
            let layer = opt.def.target.layer_default().is_some();
            let short = larp_core::i18n::text(if layer { "menu.value.default" } else { "menu.value.title" });
            let shown = opt.display_text(None);
            let whose = t(if layer { "look.default.layer_name" } else { "look.default.title_name" });
            // "Default (Port Gellhorn): DLSS ...", the value known after a colon.
            let detail = shown.strip_prefix(short).map(str::trim).and_then(|d| d.strip_prefix('(')).and_then(|d| d.strip_suffix(')'));
            let default_text = match detail {
                Some(d) if !d.is_empty() => format!("{whose}: {d}"),
                _ => whose.to_owned(),
            };
            let mut options = vec![(with_size(s, opt, None, default_text), opt.wanted.is_none())];
            options.extend((0..opt.def.choices.len()).map(|i| (with_size(s, opt, Some(i), opt.display_text(Some(i))), opt.wanted == Some(i))));
            let mut notes = Vec::new();
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => notes.push(larp_core::i18n::format("menu.effect.env", &[&var, text])),
                _ => {
                    let when = opt.when(s.live);
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        larp_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
                    } else {
                        super::ours_status(opt.def.target)
                    };
                    // What a change does and when, then plain help after a tab.
                    notes.push(format!("{}\t{running}", super::file::when_localized(when)));
                }
            }
            if matches!(opt.def.key, "scaling_mode" | "upscaler_mode") {
                if unused(s, opt) {
                    notes.push(t(if opt.def.key == "scaling_mode" { "look.res.unused_upscaler" } else { "look.res.needs_upscaler" }).to_owned());
                }
                let (w, h) = output_size(s);
                notes.push(format!("\t{}", larp_core::i18n::format("look.res.output", &[&format!("{w} × {h}")])));
            }
            if opt.env.is_none() {
                // What the first value, the default, is.
                let key = if opt.def.target.layer_default().is_some() { "look.default.layer" } else { "look.default.title" };
                notes.push(format!("\t{}", t(key)));
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            (menu::setting_label(opt.def).to_owned(), menu::setting_about(opt.def).to_owned(), options, notes)
        }
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    if tabs[tab].sections.iter().any(|s| s.title == "look.section.untested") {
        notes.push(format!("\t{}", t("menu.page_about.untested")));
    }
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    View {
        title: upper(t("look.title"), chinese),
        tested: tabs.iter().take_while(|t_| !UNTESTED_TABS.contains(&t_.name)).count(),
        tabs: tabs.iter().map(|t_| upper(t(t_.name), chinese)).collect(),
        tab,
        lines,
        picked,
        help_title: upper(&help_title, chinese),
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        pad: s.menu.look.pad,
        ask_reset: s.menu.look.ask_reset,
        see: menu::see(s),
        text: text_size(s).2,
        words: Words {
            eyebrow: "PORT GELLHORN".to_owned(),
            options: upper(t("look.options"), chinese),
            buttons: [
                (upper(t("look.foot.reset_all"), chinese), 'Y'),
                (upper(t("look.foot.reset_default"), chinese), 'X'),
                (upper(t("look.foot.switch_tab"), chinese), 'T'),
                (upper(t("look.foot.select"), chinese), 'A'),
                (upper(t("look.foot.back"), chinese), 'B'),
            ],
            reset_title: upper(t("look.reset.title"), chinese),
            reset_text: t("look.reset.text").to_owned(),
            yes: upper(t("look.reset.yes"), chinese),
            no: upper(t("look.reset.no"), chinese),
            off_on: (upper(t("menu.choice.off"), chinese), upper(t("menu.choice.on"), chinese)),
            live: [t("menu.effect.now").to_owned(), t("menu.effect.reset").to_owned()],
            later: upper(t("look.tag.next_start"), chinese),
            pending: t("look.pending_restart").to_owned(),
        },
    }
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a super::Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

/// The value an option has in the file (the environment's first), if any.
fn value_of(opt: &super::Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output size chosen (at the next start), else the console's default.
fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(value_of) {
        Some(v) => larp_game::settings::size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

/// Whether DLSS or FSR upscales (the default is the layer's DLSS or FSR).
fn upscaler_on(s: &State) -> bool {
    opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| v != 0.0)
}

/// Whether the option does nothing as the others stand.
fn unused(s: &State, opt: &super::Opt) -> bool {
    match opt.def.key {
        "scaling_mode" => upscaler_on(s),
        "upscaler_mode" => !upscaler_on(s),
        _ => false,
    }
}

/// The render size of a value of the render scale or of the upscaler's mode,
/// after its name: "2/3 · 1280 × 720".
fn with_size(s: &State, opt: &super::Opt, pick: Option<usize>, text: String) -> String {
    let (w, h) = output_size(s);
    let size = match opt.def.key {
        "scaling_mode" => {
            let i = match pick {
                Some(i) => Some(i),
                None => opt.title.map(|v| v as usize),
            };
            i.and_then(|i| opt.def.choices.get(i)).and_then(|c| {
                let (a, b) = c.text.split_once('/')?;
                let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
                Some(((w as f64 * a / b).round() as u32, (h as f64 * a / b).round() as u32))
            })
        }
        "upscaler_mode" => {
            let r = match &opt.env {
                Some((_, v)) => *v,
                None => pick.map_or(0.5, |i| opt.def.choices[i].value),
            };
            let side = |x: u32| (((x as f64 * r) / 16.0).round() as u32 * 16).max(16);
            Some((side(w), side(h)))
        }
        _ => None,
    };
    match size {
        Some((a, b)) => format!("{text} · {a} × {b}"),
        None => text,
    }
}

/// Shows the menu as it stands in the new look, from the next present on.
/// False if it cannot be (the caller shows the classic panel).
pub(super) fn show(s: &State) -> bool {
    // Without GDI's letters nothing could be read: the classic panel instead.
    if s.opts.is_empty() || brand::width("Settings", Font::sans(12.0)) <= 0.0 {
        return false;
    }
    let v = view(s);
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint(&v, w, h)));
    true
}

// ---------------------------------------------------------------- painting

/// The reference's measures (1920 x 1080) scaled into the picture: `k` reference pixels to one, the 16:9 area's
/// corner, and the text's own scale ([`TEXTS`]).
#[derive(Clone, Copy)]
struct Geo {
    k: f32,
    ox: f32,
    oy: f32,
    text: f32,
}

impl Geo {
    fn x(&self, v: f32) -> f32 {
        (self.ox + v * self.k).round()
    }
    fn y(&self, v: f32) -> f32 {
        (self.oy + v * self.k).round()
    }
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }
    /// A size of text: the reference's, with the picture and the text's own scale.
    fn f(&self, v: f32) -> f32 {
        (v * self.k * self.text).max(9.0)
    }
    /// A length that grows with the text, as a key's box does.
    fn st(&self, v: f32) -> f32 {
        v * self.k * self.text
    }
    /// A hairline: a whole pixel, more on a large picture.
    fn hair(&self) -> f32 {
        self.k.round().max(1.0)
    }
}

/// The page's measures in the reference: one left edge for the mark, the title, the tabs and the list, the list's
/// right, where the help begins, and the right edge.
const EDGE_L: f32 = 96.0;
const LIST_R: f32 = 1000.0;
const HELP_L: f32 = 1120.0;
const EDGE_R: f32 = 1824.0;
/// The list's top and bottom, a row's height and a section title's (with what is before it).
const LIST_TOP: f32 = 288.0;
const LIST_BOTTOM: f32 = 948.0;
const ROW: f32 = 56.0;
const HEAD: f32 = 56.0;
const HEAD_GAP: f32 = 20.0;
/// The hairline over the foot and the foot's middle.
const FOOT_RULE: f32 = 994.0;
const FOOT: f32 = 1032.0;

/// The baseline that sets text of `font` in the middle of `mid`.
fn base(mid: f32, font: Font) -> f32 {
    (mid + font.cap() / 2.0).round()
}

#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Good,
    Doubt,
}

/// The launcher's signs, `size` high, their middle at `mid`: a check for good news, an exclamation mark for doubt.
fn sign(c: &mut Canvas, x: f32, mid: f32, size: f32, sign: Sign) {
    let t = (size * 0.15).max(1.5);
    match sign {
        Sign::Good => {
            let (a, b, e) = ((x, mid + size * 0.04), (x + size * 0.34, mid + size * 0.38), (x + size * 0.9, mid - size * 0.42));
            c.line(a, b, t, TEAL, 1.0);
            c.line(b, e, t, TEAL, 1.0);
        }
        Sign::Doubt => {
            let cx = x + size * 0.3;
            c.line((cx, mid - size * 0.5), (cx, mid + size * 0.14), t, GOLD, 1.0);
            c.disc(cx, mid + size * 0.42, t * 0.62, GOLD, 1.0);
        }
    }
}

/// A key as the launcher shows one: its name in spaced capitals in a thin box, its middle at `mid` and its right at
/// `right`. Where it begins.
fn key_box(c: &mut Canvas, g: Geo, right: f32, mid: f32, name: &str) -> f32 {
    let f = Font::caps(g.f(12.0));
    let pad = g.st(8.0).round();
    let (w, h) = ((brand::width(name, f) + 2.0 * pad).round(), g.st(24.0).round());
    let (x0, y0) = ((right - w).round(), (mid - h / 2.0).round());
    c.outline(x0, y0, x0 + w, y0 + h, g.hair(), EDGE, 1.0);
    c.text(x0 + pad, base(mid, f), name, f, LILAC, 1.0);
    x0
}

/// The width [`key_box`] takes for `name`.
fn key_width(g: Geo, name: &str) -> f32 {
    (brand::width(name, Font::caps(g.f(12.0))) + 2.0 * g.st(8.0).round()).round()
}

/// A pad's button: its letter in a ring, ending at `right`. Where it begins.
fn pad_button(c: &mut Canvas, g: Geo, right: f32, mid: f32, letter: char) -> f32 {
    let r = g.st(12.0).round();
    let cx = right - r;
    c.ring(cx, mid, r - g.hair(), g.hair() * 1.5, EDGE, 1.0);
    let f = Font::mono(g.f(13.0));
    c.text_centred(cx, base(mid, f), &letter.to_string(), f, LILAC, 1.0);
    right - 2.0 * r
}

/// A button of the foot: its key at `right`, what it does before it in spaced capitals. Where it begins.
fn foot_button(c: &mut Canvas, g: Geo, right: f32, mid: f32, word: &str, key: char, pad: bool) -> f32 {
    let x = if key == 'T' {
        key_box(c, g, right, mid, if pad { "LB / RB" } else { "Q / E" })
    } else if pad {
        pad_button(c, g, right, mid, key)
    } else {
        key_box(c, g, right, mid, match key {
            'A' => "ENTER",
            'X' => "SPACE",
            'Y' => "F",
            _ => "ESC",
        })
    };
    let f = Font::caps(g.f(12.0));
    c.text_right(x - g.s(10.0).round(), base(mid, f), word, f, MUTED, 1.0)
}

/// The mark, the eyebrow and the title.
fn paint_head(c: &mut Canvas, g: Geo, v: &View) {
    // The mark at a whole multiple of its 32 dots, as the launcher shows it.
    let size = 32 * (g.k.round().max(1.0) as u32);
    let (mx, my) = (g.x(EDGE_L), g.y(60.0));
    c.mark(mx as i32, my as i32, size);
    let eyebrow = Font::caps(g.f(13.0));
    let mid = my + size as f32 / 2.0;
    c.text(mx + size as f32 + g.s(14.0).round(), base(mid, eyebrow), &v.words.eyebrow, eyebrow, MUTED, 1.0);
    c.text_right(g.x(EDGE_R), base(mid, eyebrow), "F10", eyebrow, MUTED, 1.0);
    c.text(g.x(EDGE_L) - g.s(3.0).round(), g.y(164.0), &v.title, Font::serif(g.f(66.0)), CREAM, 1.0);
}

/// The tabs, in spaced capitals between their keys, the one shown in cream with the pink line under it, the untested
/// ones apart after a tick. A row longer than its room slides to keep the one shown in sight.
fn paint_tabs(c: &mut Canvas, g: Geo, v: &View) {
    let f = Font::caps(g.f(14.0));
    let rule = g.y(246.0);
    let tbase = g.y(226.0);
    let mid = tbase - (f.cap() / 2.0).round();
    c.rect(g.x(EDGE_L), rule, g.x(EDGE_R), rule + g.hair(), HAIRLINE, 1.0);
    let (key_l, key_r) = if v.pad { ("LB", "RB") } else { ("Q", "E") };
    let gap = g.s(34.0).round();
    let left = g.x(EDGE_L);
    key_box(c, g, left + key_width(g, key_l), mid, key_l);
    let room0 = left + key_width(g, key_l) + g.s(26.0).round();
    let room1 = g.x(EDGE_R) - key_width(g, key_r) - g.s(26.0).round();
    let widths: Vec<f32> = v.tabs.iter().map(|n| brand::width(n, f)).collect();
    let mut starts = Vec::with_capacity(widths.len());
    let mut x = 0.0;
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            x += if i == v.tested { gap * 2.0 } else { gap };
        }
        starts.push(x);
        x += w;
    }
    let (total, room) = (x, room1 - room0);
    let want = starts[v.tab] + widths[v.tab] + if v.tab + 1 < widths.len() { gap } else { 0.0 };
    let shift = (want - room).clamp(0.0, (total - room).max(0.0)).min(starts[v.tab]).round();
    let (mut hidden_l, mut hidden_r, mut end) = (false, false, room0);
    for (i, name) in v.tabs.iter().enumerate() {
        let x0 = room0 + starts[i] - shift;
        let x1 = x0 + widths[i];
        if x0 < room0 - 0.5 {
            hidden_l = true;
            continue;
        }
        if x1 > room1 + 0.5 {
            hidden_r = true;
            continue;
        }
        if i == v.tested && i > 0 {
            let tick = (x0 - gap).round();
            c.rect(tick, mid - g.s(9.0), tick + g.hair(), mid + g.s(9.0), EDGE, 1.0);
        }
        let on = i == v.tab;
        c.text(x0, tbase, name, f, if on { CREAM } else if i >= v.tested { MUTED } else { LILAC }, 1.0);
        if on {
            c.rect(x0, rule - g.hair(), x1 - f.px * f.tracking, rule + g.hair(), PINK, 1.0);
        }
        end = x1;
    }
    let ch = g.s(11.0);
    if hidden_l {
        c.chevron(room0 - g.s(13.0), mid, ch, false, MUTED, 1.0);
    }
    if hidden_r {
        c.chevron(room1 + g.s(13.0), mid, ch, true, MUTED, 1.0);
    }
    let right = if hidden_r { g.x(EDGE_R) } else { end + g.s(26.0).round() + key_width(g, key_r) };
    key_box(c, g, right, mid, key_r);
}

/// The list: section titles in the serif, the rows ruled by hairlines, the one picked on the well with the pink line
/// at its left. A long list scrolls to keep the row picked (and its section's title) in sight.
fn paint_list(c: &mut Canvas, g: Geo, v: &View) {
    let mut ys: Vec<(f32, f32)> = Vec::with_capacity(v.lines.len());
    let mut y = LIST_TOP;
    for (i, l) in v.lines.iter().enumerate() {
        let h = match l {
            Line::Heading(_) => HEAD + if i > 0 { HEAD_GAP } else { 0.0 },
            Line::Row { .. } => ROW,
        };
        ys.push((y, y + h));
        y += h;
    }
    let content_end = y;
    let mut scroll: f32 = 0.0;
    if let Some(&(_, end)) = ys.get(v.picked) {
        let at = v.picked;
        let first = if at > 0 && matches!(v.lines[at - 1], Line::Heading(_)) { at - 1 } else { at };
        if end > LIST_BOTTOM {
            scroll = end - LIST_BOTTOM;
        }
        if ys[first].0 - scroll < LIST_TOP {
            scroll = ys[first].0 - LIST_TOP;
        }
    }
    scroll = scroll.clamp(0.0, (content_end - LIST_BOTTOM).max(0.0));
    let heading = Font::serif(g.f(28.0));
    let label_f = Font::sans(g.f(19.0));
    let value_f = Font::medium(g.f(18.0));
    let count_f = Font::mono(g.f(13.0));
    let tag_f = Font::caps(g.f(11.0));
    let (x0, x1) = (g.x(EDGE_L), g.x(LIST_R));
    let right = g.x(LIST_R - 22.0);
    let mut counter = (0, 0);
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        if matches!(l, Line::Row { .. }) {
            counter.1 += 1;
            if i == v.picked {
                counter.0 = counter.1;
            }
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < LIST_TOP - 0.5 || y1 > LIST_BOTTOM + 0.5 {
            continue;
        }
        // A section's title is not left at the foot without its first row.
        if matches!(l, Line::Heading(_)) && ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > LIST_BOTTOM + 0.5) {
            continue;
        }
        let (py0, py1) = (g.y(y0), g.y(y1));
        let mid = ((py0 + py1) / 2.0).round();
        let Line::Row { label, value, values, control, dim, pending, later } = l else {
            if let Line::Heading(title) = l {
                c.text(x0, g.y(y1 - 14.0), title, heading, CREAM, 1.0);
            }
            continue;
        };
        let picked = i == v.picked;
        if picked {
            c.rect(x0, py0, x1, py1, WELL, 1.0);
            c.rect(x0, py0, x0 + g.s(3.0).round().max(2.0), py1, PINK, 1.0);
        } else {
            c.rect(x0, py1 - g.hair(), x1, py1, HAIRLINE, 1.0);
        }
        // The control, from the right: where it begins.
        let ink = if *dim { MUTED } else if picked { CREAM } else { LILAC };
        let ctl_left = match *control {
            Control::Switch(on) => {
                let f = Font::caps(g.f(12.0));
                let (off_w, on_w) = (brand::width(&v.words.off_on.0, f), brand::width(&v.words.off_on.1, f));
                let cell = (off_w.max(on_w) + 2.0 * g.st(12.0)).round();
                let h = g.st(30.0).round();
                let top = (mid - h / 2.0).round();
                for (k, word) in [&v.words.off_on.0, &v.words.off_on.1].into_iter().enumerate() {
                    let cx0 = right - cell * (2 - k) as f32;
                    let chosen = (k == 1) == on;
                    let a = if *dim { 0.6 } else { 1.0 };
                    if chosen {
                        c.rect(cx0, top, cx0 + cell, top + h, DEEP, a);
                        c.outline(cx0, top, cx0 + cell, top + h, g.hair(), CREAM, a);
                    }
                    c.text_centred(cx0 + cell / 2.0 + f.px * f.tracking / 2.0, base(mid, f), word, f, if chosen { CREAM } else { MUTED }, a);
                }
                right - 2.0 * cell
            }
            Control::Choice if values.len() > 1 => {
                let label_w = brand::width(label, label_f).min(g.s(420.0));
                let tag_w = if *later { brand::width(&v.words.later, tag_f) + g.s(16.0) } else { 0.0 };
                let room = ((right - g.s(22.0)) - (x0 + g.s(24.0) + label_w + tag_w + g.s(48.0))).max(g.s(180.0));
                let shown = brand::fitted(value, value_f, room);
                let ch = g.s(13.0);
                let arrows = if picked { PINK } else if *dim { HAIRLINE } else { EDGE };
                c.chevron(right - ch * 0.25, mid, ch, true, arrows, 1.0);
                let vx = c.text_right(right - g.s(22.0).round(), base(mid, value_f), &shown, value_f, ink, 1.0);
                c.chevron(vx - g.s(16.0), mid, ch, false, arrows, 1.0);
                let mut left = vx - g.s(16.0) - ch;
                if picked && let Some(n) = values.iter().position(|x| x == value) {
                    left = c.text_right(left - g.s(10.0), base(mid, count_f), &format!("{}/{}", n + 1, values.len()), count_f, MUTED, 1.0);
                }
                left
            }
            Control::Choice if *dim => c.text_right(right, base(mid, value_f), value, value_f, MUTED, 1.0),
            Control::Choice => {
                // Something to press: its name in a box, filled pink where the cursor is.
                let f = Font::caps(g.f(12.0));
                let pad = g.st(14.0).round();
                let (w, h) = ((brand::width(value, f) + 2.0 * pad).round(), g.st(30.0).round());
                let (bx, by) = ((right - w).round(), (mid - h / 2.0).round());
                if picked {
                    c.rect(bx, by, bx + w, by + h, PINK, 1.0);
                } else {
                    c.outline(bx, by, bx + w, by + h, g.hair(), EDGE, 1.0);
                }
                c.text(bx + pad, base(mid, f), value, f, if picked { PLUM } else { CREAM }, 1.0);
                bx
            }
        };
        // The label, and after it the mark of what waits for the next start, where there is room.
        let lx = x0 + g.s(24.0).round();
        let tag_w = brand::width(&v.words.later, tag_f);
        let show_tag = *later && lx + g.s(120.0) + tag_w + g.s(28.0) < ctl_left;
        let room = ctl_left - lx - g.s(24.0) - if show_tag { tag_w + g.s(14.0) } else { 0.0 };
        let shown = brand::fitted(label, label_f, room);
        let lw = c.text(lx, base(mid, label_f), &shown, label_f, if *dim { MUTED } else { CREAM }, 1.0);
        if show_tag {
            let tx = lx + lw + g.s(14.0).round();
            let tag_ink = if *pending { GOLD } else { MUTED };
            if *pending {
                c.disc(tx + g.s(3.0), mid, g.s(3.0), GOLD, 1.0);
            }
            c.text(tx + if *pending { g.s(12.0).round() } else { 0.0 }, base(mid, tag_f), &v.words.later, tag_f, tag_ink, 1.0);
        }
    }
    // Where the row picked is in the list, under it: "17 / 24".
    if counter.0 > 0 {
        let cy = g.y(LIST_BOTTOM + 28.0);
        let here = counter.0.to_string();
        let w = c.text(x0, cy, &here, count_f, CREAM, 1.0);
        c.text(x0 + w, cy, &format!(" / {}", counter.1), count_f, MUTED, 1.0);
    }
    // More above or below: a thin bar at the list's right, as long as the part shown.
    let whole = content_end - LIST_TOP;
    if whole > LIST_BOTTOM - LIST_TOP + 0.5 {
        let (bx0, bx1) = (g.x(LIST_R + 12.0), g.x(LIST_R + 12.0) + g.s(2.0).round().max(1.0));
        c.rect(bx0, g.y(LIST_TOP), bx1, g.y(LIST_BOTTOM), HAIRLINE, 1.0);
        let t0 = LIST_TOP + (LIST_BOTTOM - LIST_TOP) * (scroll / whole);
        let t1 = (t0 + (LIST_BOTTOM - LIST_TOP) * ((LIST_BOTTOM - LIST_TOP) / whole)).min(LIST_BOTTOM);
        c.rect(bx0, g.y(t0), bx1, g.y(t1), EDGE, 1.0);
    }
}

/// The help on the right: the row's title in the serif, what it does, when a change takes effect (a check when at
/// once, an exclamation mark when it waits or something else is to know), then its values, the one it has with the
/// launcher's edge.
fn paint_help(c: &mut Canvas, g: Geo, v: &View) {
    let (hx0, hx1) = (g.x(HELP_L), g.x(EDGE_R));
    let measure = g.s(660.0);
    let title_f = Font::serif(g.f(38.0));
    let mut hy = g.y(LIST_TOP + HEAD - 14.0);
    for (n, l) in brand::wrap(&v.help_title, title_f, hx1 - hx0).iter().enumerate() {
        if n > 0 {
            hy += g.st(38.0).round();
        }
        c.text(hx0, hy, l, title_f, CREAM, 1.0);
    }
    hy += g.s(18.0).round();
    c.rect(hx0, hy, hx1, hy + g.hair(), HAIRLINE, 1.0);
    let text_f = Font::sans(g.f(18.0));
    let lead = g.st(28.0).round();
    hy += g.s(14.0).round();
    for l in brand::wrap(&v.help_text, text_f, measure) {
        hy += lead;
        c.text(hx0, hy, &l, text_f, LILAC, 1.0);
    }
    let note_f = Font::sans(g.f(16.0));
    let note_lead = g.st(24.0).round();
    let limit = g.y(LIST_BOTTOM);
    if !v.notes.is_empty() {
        hy += g.s(12.0).round();
        for note in &v.notes {
            // The warning part before a tab, with its sign, then plain help.
            let (warn, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
            if !warn.is_empty() {
                let good = v.words.live.iter().any(|l| l == warn);
                let (s, ink) = if good { (Sign::Good, TEAL) } else { (Sign::Doubt, GOLD) };
                let indent = g.st(24.0).round();
                for (n, l) in brand::wrap(warn, note_f, measure - indent).iter().enumerate() {
                    hy += note_lead;
                    if hy > limit {
                        return;
                    }
                    if n == 0 {
                        sign(c, hx0 + g.s(1.0), hy - (note_f.cap() / 2.0).round(), g.st(13.0), s);
                    }
                    c.text(hx0 + indent, hy, l, note_f, ink, 1.0);
                }
            }
            for l in brand::wrap(plain, note_f, measure) {
                hy += note_lead;
                if hy > limit {
                    return;
                }
                c.text(hx0, hy, &l, note_f, MUTED, 1.0);
            }
        }
    }
    if v.options.len() > 1 {
        let caps = Font::caps(g.f(12.0));
        hy += g.s(30.0).round();
        if hy > limit - g.s(60.0) {
            return;
        }
        c.text(hx0, hy, &v.words.options, caps, MUTED, 1.0);
        hy += g.s(12.0).round();
        let step = g.st(38.0).round();
        let fits = (((limit - hy) / step).floor() as usize).max(1);
        let focus = v.choosing.or_else(|| v.options.iter().position(|o| o.1)).unwrap_or(0);
        let first = focus.saturating_sub(fits / 2).min(v.options.len().saturating_sub(fits));
        let option_f = Font::sans(g.f(17.0));
        for (n, (o, current)) in v.options.iter().enumerate().skip(first).take(fits) {
            let (y0, y1) = (hy, hy + step - g.s(4.0).round());
            let mid = ((y0 + y1) / 2.0).round();
            if *current {
                c.rect(hx0, y0, hx1, y1, DEEP, 1.0);
                c.outline(hx0, y0, hx1, y1, g.hair(), CREAM, 1.0);
            } else if v.choosing == Some(n) {
                c.rect(hx0, y0, hx1, y1, WELL, 1.0);
            }
            if v.choosing == Some(n) {
                c.rect(hx0, y0, hx0 + g.s(3.0).round().max(2.0), y1, PINK, 1.0);
            }
            let shown = brand::fitted(o, option_f, hx1 - hx0 - g.s(40.0));
            c.text(hx0 + g.s(16.0).round(), base(mid, option_f), &shown, option_f, if *current { CREAM } else { LILAC }, 1.0);
            hy += step;
        }
        if v.options.len() > fits {
            let f = Font::mono(g.f(12.0));
            let shown = format!("{}–{} / {}", first + 1, (first + fits).min(v.options.len()), v.options.len());
            c.text_right(hx1, hy + g.s(16.0).round(), &shown, f, MUTED, 1.0);
        }
    }
}

/// The picture of `v` for an output `w` x `h`.
fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(w, h);
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let g = Geo { k, ox: (w as f32 - 1920.0 * k) / 2.0, oy: (h as f32 - 1080.0 * k) / 2.0, text: v.text };
    // The night over all of it, a little deeper at the foot, as see-through as the menu's row says.
    c.ground(&[NIGHT, brand::mix(NIGHT, DEEP, 0.55)], 1.0 - f32::from(v.see) / 100.0);
    paint_head(&mut c, g, v);
    paint_tabs(&mut c, g, v);
    paint_list(&mut c, g, v);
    paint_help(&mut c, g, v);

    // The foot: a hairline, what the menu says at the left, the buttons at the right (the question's own instead).
    let mid = g.y(FOOT);
    c.rect(g.x(EDGE_L), g.y(FOOT_RULE), g.x(EDGE_R), g.y(FOOT_RULE) + g.hair(), HAIRLINE, 1.0);
    let mut right = g.x(EDGE_R);
    for (word, key) in v.words.buttons.iter().rev().filter(|_| !v.ask_reset) {
        right = foot_button(&mut c, g, right, mid, word, *key, v.pad) - g.s(30.0).round();
    }
    if let Some(note) = v.foot_note.as_ref().filter(|_| !v.ask_reset) {
        let f = Font::sans(g.f(16.0));
        let waits = *note == v.words.pending;
        let x = g.x(EDGE_L) + if waits { g.st(24.0).round() } else { 0.0 };
        let shown = brand::fitted(note, f, right - x - g.s(24.0));
        if waits {
            sign(&mut c, g.x(EDGE_L) + g.s(1.0), mid, g.st(13.0), Sign::Doubt);
        }
        c.text(x, base(mid, f), &shown, f, if waits { GOLD } else { LILAC }, 1.0);
    }

    // Reset the tab? Over all of it.
    if v.ask_reset {
        c.rect(0.0, 0.0, w as f32, h as f32, NIGHT, 0.94);
        let big = Font::serif(g.f(64.0));
        let mut yy = g.y(430.0);
        for l in brand::wrap(&v.words.reset_title, big, g.s(960.0)) {
            c.text(g.x(480.0), yy, &l, big, CREAM, 1.0);
            yy += g.st(64.0).round();
        }
        let rule = yy - g.st(64.0).round() + g.s(30.0).round();
        c.rect(g.x(480.0), rule, g.x(1440.0), rule + g.hair(), HAIRLINE, 1.0);
        let f = Font::sans(g.f(19.0));
        let mut ty = rule + g.s(12.0).round();
        for l in brand::wrap(&v.words.reset_text, f, g.s(640.0)) {
            ty += g.st(30.0).round();
            c.text(g.x(480.0), ty, &l, f, LILAC, 1.0);
        }
        let right = foot_button(&mut c, g, g.x(EDGE_R), mid, &v.words.no, 'B', v.pad) - g.s(30.0).round();
        foot_button(&mut c, g, right, mid, &v.words.yes, 'A', v.pad);
    }
    Some((w, h, c.pixels()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untested_tabs() {
        assert_eq!(untested_tab("shadow_soft_shadows"), 1);
        assert_eq!(untested_tab("rt_local_shadows"), 1);
        assert_eq!(untested_tab("water_quality"), 3);
        assert_eq!(untested_tab("tex_lod_scale_hd"), 2);
        assert_eq!(untested_tab("lighting_quality"), 0);
    }

    #[test]
    fn controls_tab_includes_keyboard_driving_toggle() {
        let controls = LAYOUT
            .iter()
            .find(|(tab, _)| *tab == "look.tab.controls")
            .expect("controls tab");
        assert!(
            controls
                .1
                .iter()
                .any(|(_, items)| items.contains(&"*keyboard_driving"))
        );
    }

    /// Every tested option of the title is named in the layout once, so that none falls under "Other".
    #[test]
    fn every_tested_option_has_its_place() {
        for setting in larp_game::settings::SETTINGS.iter().filter(|s| s.page == Page::Picture) {
            let places = LAYOUT.iter().flat_map(|(_, sections)| sections.iter()).filter(|(_, keys)| keys.contains(&setting.key)).count();
            assert_eq!(places, 1, "{} is in {places} places", setting.key);
        }
    }

    fn row(label: &str, value: &str, values: &[&str], control: Control) -> Line {
        Line::Row {
            label: label.into(),
            value: value.into(),
            values: values.iter().map(|&v| v.into()).collect(),
            control,
            dim: false,
            pending: false,
            later: false,
        }
    }

    /// `line` (a row) with its marks: unused, waiting for the next start, taking effect only then.
    fn marked(line: Line, dim: bool, pending: bool, later: bool) -> Line {
        match line {
            Line::Row { label, value, values, control, .. } => Line::Row { label, value, values, control, dim, pending, later },
            heading => heading,
        }
    }

    fn words() -> Words {
        Words {
            eyebrow: "PORT GELLHORN".into(),
            options: "OPTIONS".into(),
            buttons: [('Y', "RESET ALL"), ('X', "RESET TO DEFAULT"), ('T', "SWITCH TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
            reset_title: "RESET SETTINGS TO DEFAULT?".into(),
            reset_text: "The settings in this tab will be set back to their defaults.".into(),
            yes: "YES".into(),
            no: "NO".into(),
            off_on: ("OFF".into(), "ON".into()),
            live: ["Takes effect at once.".into(), "Takes effect at once: the game rebuilds what it draws with.".into()],
            later: "NEXT START".into(),
            pending: "Some changes apply when the game restarts.".into(),
        }
    }

    const TABS: [&str; 9] = ["GRAPHICS", "HUD AND STATS", "DISPLAY", "CONTROLS", "ADVANCED", "QUALITY", "SHADOWS", "TEXTURES", "WATER AND VOLUMETRICS"];

    /// The Graphics tab as a player finds it, the upscaler picked.
    fn graphics() -> View {
        let modes = ["Default (Port Gellhorn)", "Native", "Ultra quality", "Quality", "Balanced", "Performance", "Ultra performance", "Potato"];
        View {
            title: "SETTINGS".into(),
            tabs: TABS.map(String::from).to_vec(),
            tested: 5,
            tab: 0,
            lines: vec![
                Line::Heading("DETAIL".into()),
                row("Performance preset", "Apply", &["Apply", "Restore"], Control::Choice),
                row("Texture detail", "1 level down", &["Default (Port Gellhorn)", "Full", "1 level down", "2 levels down", "3 levels down"], Control::Choice),
                row("Temporal anti-aliasing", "Default (Game)", &["Default (Game)", "0", "1", "2"], Control::Choice),
                Line::Heading("UPSCALER".into()),
                row("Upscaler", "AMD FSR", &["Default (Port Gellhorn)", "Off", "NVIDIA DLSS", "AMD FSR", "DittoSR"], Control::Choice),
                row("Upscaler mode", "Performance · 1280 × 720", &modes, Control::Choice),
                row("Upscaler sharpening", "0.3", &["Default", "off", "0.1", "0.2", "0.3"], Control::Choice),
                marked(row("Render scale (game's)", "2/3 · 1707 × 960", &["a", "2/3 · 1707 × 960"], Control::Choice), true, false, false),
                Line::Heading("FRAME GENERATION".into()),
                row("Frame generation", "2x", &["Default", "off", "2x", "3x"], Control::Choice),
                row("Frame generator", "AMD FSR", &["Default", "NVIDIA DLSS", "AMD FSR"], Control::Choice),
                Line::Heading("LATENCY".into()),
                row("AMD Anti-Lag 2", "on", &["off", "on"], Control::Switch(true)),
                row("NVIDIA Reflex", "off", &["off", "on"], Control::Switch(false)),
                Line::Heading("FRAME RATE".into()),
                row("Frame-rate cap", "60", &["Default", "30", "40", "60", "120"], Control::Choice),
            ],
            picked: 5,
            help_title: "UPSCALER".into(),
            help_text: "What upscales the picture: NVIDIA DLSS, AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1) or DittoSR, in place of the game's own, which renders at two thirds of the output size (off).".into(),
            options: ["Default (Port Gellhorn): AMD FSR", "Off", "NVIDIA DLSS", "AMD FSR", "DittoSR"].iter().enumerate().map(|(i, o)| ((*o).into(), i == 3)).collect(),
            choosing: None,
            notes: vec![
                "Takes effect at once: the game rebuilds what it draws with.\tPort Gellhorn: FSR 3.1 upscales.".into(),
                "\tDefault: the value Port Gellhorn picks (shown in brackets).".into(),
            ],
            foot_note: None,
            pad: false,
            ask_reset: false,
            see: menu::SEE_DEFAULT,
            text: 1.0,
            words: words(),
        }
    }

    /// The Advanced tab with a change that waits for the next start, its list open.
    fn advanced() -> View {
        let later = |label: &str, value: &str, values: &[&str], pending: bool| marked(row(label, value, values, Control::Choice), false, pending, true);
        let switch = |label: &str| marked(row(label, "off", &["off", "on"], Control::Switch(false)), false, false, true);
        View {
            tab: 4,
            lines: vec![
                Line::Heading("MEMORY BUDGETS".into()),
                later("Streaming budget", "Default", &["Default", "2000 MB", "3000 MB"], false),
                later("Card budget", "Default", &["Default", "4096 MB", "6144 MB"], false),
                later("NVIDIA shader heap", "2048 MiB", &["1024 MiB", "2048 MiB"], true),
                switch("NVAPI CPU-Visible VRAM (CVV)"),
                Line::Heading("COMPATIBILITY MODS".into()),
                later("Frame generation presenter", "Port Gellhorn (own pacing)", &["Port Gellhorn (own pacing)", "Streamline"], false),
                switch("Multi-frame generation unlocker"),
                later("Console", "Xbox Series X", &["Xbox Series X", "Xbox Series S"], false),
            ],
            picked: 3,
            help_title: "NVIDIA SHADER HEAP".into(),
            help_text: "The driver's memory for compiled shaders. At its default of 512 MiB the game can stop with a lost device; 1024 or 2048 MiB avoids it.".into(),
            options: vec![("1024 MiB".into(), true), ("2048 MiB".into(), false)],
            choosing: Some(1),
            notes: vec![
                "Changing it asks Windows for Administrator rights and takes effect at the next start.".into(),
                "\tAsked: 2048 MiB. Restart the game to use it.".into(),
            ],
            foot_note: Some(words().pending),
            pad: true,
            ..graphics()
        }
    }

    #[test]
    fn paints() {
        for v in [graphics(), advanced(), View { ask_reset: true, ..graphics() }] {
            let (w, h, px) = paint(&v, 1280, 720).expect("painted");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] == 255));
        }
        // The ground is whole by default: the game does not cross the text.
        let (_, _, px) = paint(&graphics(), 1280, 720).unwrap();
        assert!(px.iter().all(|p| p[3] == 255));
    }

    /// Pictures of the menu over a stand-in for the game, in the folder `GELLHORN_SHOTS` names.
    #[test]
    #[ignore = "writes pictures; run with GELLHORN_SHOTS"]
    fn menu_pictures() {
        let Some(dir) = std::env::var_os("GELLHORN_SHOTS").map(std::path::PathBuf::from) else { return };
        let large = View { text: 1.25, ..graphics() };
        let reset = View { ask_reset: true, ..graphics() };
        for (name, v) in [("graphics", graphics()), ("advanced", advanced()), ("large-text", large), ("reset", reset)] {
            for (w, h) in [(1920, 1080), (2560, 1440)] {
                let (_, _, px) = paint(&v, w, h).unwrap();
                let mut under = brand::backdrop(w, h);
                brand::lay(&mut under, w, &px, w, (0, 0));
                brand::write_png(&dir.join(format!("menu-{name}-{w}x{h}.png")), w, h, &under);
                // The menu alone, as a picture over black and its coverage, to lay over a real frame.
                let over_black = px.iter().map(|&[r, g, b, a]| [r, g, b].map(|c| (c as u32 * a as u32 / 255) as u8)).map(|[r, g, b]| [r, g, b, 255]);
                brand::write_png(&dir.join(format!("menu-{name}-{w}x{h}-black.png")), w, h, &over_black.collect::<Vec<_>>());
                let alpha: Vec<_> = px.iter().map(|&[.., a]| [a, a, a, 255]).collect();
                brand::write_png(&dir.join(format!("menu-{name}-{w}x{h}-alpha.png")), w, h, &alpha);
            }
        }
    }
}
