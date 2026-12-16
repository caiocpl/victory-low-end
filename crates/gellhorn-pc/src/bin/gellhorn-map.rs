//! `gellhorn-map <prefix> [--log <larp log>] [--target <ms>]`: reads one
//! boot's `<prefix>.trace.bin` and `<prefix>.samples.bin` (`gellhorn_pc`'s
//! trace and sampler) and prints the frame's four numbers, its critical
//! path on the processor and what lies on it; writes `<prefix>.frames.csv`,
//! a line per frame.
//!
//! The critical path of a frame: from its present back to the present
//! before, on the presenting thread; on any thread, back from a moment to
//! the end of its last wait before it (the thread ran in between: `run`);
//! then to the signal that ended that wait, on the thread that signalled it
//! (the time between is `wake`), or, for a wait no title thread ended, on
//! the same thread before the wait: the card's fence (`card`), a sleep loop
//! (`poll`, by its place), a frame event of the pacing clock (`pacing`), or
//! a wait whose signal is not in the trace (`unresolved`). A wait under
//! 20 µs did not block and counts as running. The stretches tile the frame:
//! their sum is the time between the presents. The CPU path is `run` plus
//! `wake`.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const WAIT: u64 = 1;
const WAIT_MANY: u64 = 2;
const SIGNAL: u64 = 3;
const SLEEP: u64 = 4;
const JOB: u64 = 5;
const PRESENT: u64 = 7;
const FRAME_WAIT: u64 = 8;
const END: u64 = 10;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Block {
    Wait(u64),
    Sleep(u64),
    Frame(u64),
}

#[derive(Clone, Copy)]
struct Blocked {
    t0: u64,
    t1: u64,
    what: Block,
}

struct Job {
    t0: u64,
    t1: u64,
    function: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Part {
    Run,
    Wake,
    Card,
    Poll,
    Pacing,
    Unresolved,
}
const PARTS: [Part; 6] = [Part::Run, Part::Wake, Part::Card, Part::Poll, Part::Pacing, Part::Unresolved];

struct Stretch {
    thread: u32,
    a: u64,
    b: u64,
    part: Part,
    /// The wait's object or place, for the blocked parts.
    what: u64,
}

struct Trace {
    hz: f64,
    base: u64,
    size: u64,
    begin: u64,
    end: u64,
    unix_ns: u64,
    unix_at: u64,
    blocks: HashMap<u32, Vec<Blocked>>,
    /// Per object: (time, thread, from the card).
    signals: HashMap<u64, Vec<(u64, u32, bool)>>,
    /// Time, thread, frame, draws, the stepper's arm.
    presents: Vec<(u64, u32, u64, u64, u64)>,
    jobs: HashMap<u32, Vec<Job>>,
    lost: u64,
    short_waits: u64,
}

fn read_trace(path: &str) -> Trace {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert!(&b[..4] == b"GTRC", "{path}: not a trace");
    let h = |i: usize| u64_at(&b, 8 + 8 * i);
    let mut t = Trace {
        hz: h(0) as f64,
        base: h(1),
        size: h(2),
        begin: h(3),
        end: h(4),
        unix_ns: h(5),
        unix_at: h(6),
        blocks: HashMap::new(),
        signals: HashMap::new(),
        presents: Vec::new(),
        jobs: HashMap::new(),
        lost: 0,
        short_waits: 0,
    };
    let short = (t.hz * 20e-6) as u64;
    let mut sleeps: HashMap<u32, Vec<Blocked>> = HashMap::new();
    for r in b[64..].chunks_exact(56) {
        let w: [u64; 7] = std::array::from_fn(|i| u64_at(r, 8 * i));
        let (kind, thread) = (w[0] & 0xff, (w[0] >> 32) as u32);
        let (t0, t1, a, _b, c, _d) = (w[1], w[2], w[3], w[4], w[5], w[6]);
        match kind {
            WAIT | WAIT_MANY => {
                if t1 - t0 < short {
                    t.short_waits += 1;
                } else {
                    t.blocks.entry(thread).or_default().push(Blocked { t0, t1, what: Block::Wait(a) });
                }
            }
            SIGNAL => t.signals.entry(a).or_default().push((t0, thread, c == 1)),
            SLEEP => sleeps.entry(thread).or_default().push(Blocked { t0, t1, what: Block::Sleep(w[4]) }),
            FRAME_WAIT => t.blocks.entry(thread).or_default().push(Blocked { t0, t1, what: Block::Frame(a) }),
            PRESENT => t.presents.push((t0, thread, a, w[4], c)),
            JOB => t.jobs.entry(thread).or_default().push(Job { t0, t1, function: a }),
            END => t.lost = a,
            _ => {}
        }
    }
    // A sleep loop is one block: sleeps of one place on one thread less than
    // 100 µs apart.
    let gap = (t.hz * 100e-6) as u64;
    for (thread, mut list) in sleeps {
        list.sort_by_key(|s| s.t0);
        let mut merged: Vec<Blocked> = Vec::new();
        for s in list {
            match merged.last_mut() {
                Some(m) if m.what == s.what && s.t0 <= m.t1 + gap => m.t1 = m.t1.max(s.t1),
                _ => merged.push(s),
            }
        }
        t.blocks.entry(thread).or_default().extend(merged);
    }
    for list in t.blocks.values_mut() {
        list.sort_by_key(|b| b.t1);
    }
    for list in t.signals.values_mut() {
        list.sort_by_key(|s| s.0);
    }
    for list in t.jobs.values_mut() {
        list.sort_by_key(|j| j.t0);
    }
    t.presents.sort_by_key(|p| p.0);
    t
}

impl Trace {
    fn ms(&self, ticks: u64) -> f64 {
        ticks as f64 * 1e3 / self.hz
    }

    /// The last signal of `object` in `[t0, t1]` from a thread other than
    /// `thread`.
    fn waker(&self, object: u64, t0: u64, t1: u64, thread: u32) -> Option<(u64, u32, bool)> {
        let list = self.signals.get(&object)?;
        let end = list.partition_point(|s| s.0 <= t1);
        list[..end].iter().rev().take_while(|s| s.0 >= t0).find(|s| s.1 != thread).copied()
    }

    /// The frame's stretches, back from `t` on `thread` to `stop`.
    fn walk(&self, mut thread: u32, mut t: u64, stop: u64) -> Vec<Stretch> {
        let mut out = Vec::new();
        let empty = Vec::new();
        for _ in 0..1_000_000 {
            if t <= stop {
                break;
            }
            let blocks = self.blocks.get(&thread).unwrap_or(&empty);
            let i = blocks.partition_point(|b| b.t1 <= t);
            let Some(b) = i.checked_sub(1).map(|i| blocks[i]).filter(|b| b.t1 > stop) else {
                out.push(Stretch { thread, a: stop, b: t, part: Part::Run, what: 0 });
                break;
            };
            if t > b.t1 {
                out.push(Stretch { thread, a: b.t1, b: t, part: Part::Run, what: 0 });
            }
            let from = b.t0.max(stop);
            let mut blocked = |part, what| out.push(Stretch { thread, a: from, b: b.t1, part, what });
            match b.what {
                Block::Wait(object) => match self.waker(object, b.t0, b.t1, thread) {
                    Some((_, _, true)) => blocked(Part::Card, object),
                    Some((at, by, false)) => {
                        out.push(Stretch { thread, a: at.max(stop), b: b.t1, part: Part::Wake, what: object });
                        thread = by;
                        t = at;
                        continue;
                    }
                    None => blocked(Part::Unresolved, object),
                },
                Block::Sleep(place) => blocked(Part::Poll, place),
                Block::Frame(kind) => blocked(Part::Pacing, kind),
            }
            t = b.t0;
        }
        out
    }
}

struct Samples {
    /// Per thread, by time: the functions on the stack, top first.
    by_thread: HashMap<u32, Vec<(u64, Vec<u64>)>>,
    starts: HashMap<u32, u64>,
    names: HashMap<u64, String>,
    /// larp.exe's base in the process (0 when no sample fell in it).
    larp: u64,
    /// Each sample's top address itself, by thread and time (record 4).
    tops: HashMap<(u32, u64), u64>,
}

fn read_samples(path: &str) -> Samples {
    let mut s =
        Samples { by_thread: HashMap::new(), starts: HashMap::new(), names: HashMap::new(), larp: 0, tops: HashMap::new() };
    let mut last = (0u32, 0u64);
    let Ok(b) = std::fs::read(path) else {
        eprintln!("{path}: no samples");
        return s;
    };
    let mut at = 16;
    while at + 4 <= b.len() {
        let tag = u32_at(&b, at);
        at += 4;
        // A record cut by the file's end (the run stopped while the sampler
        // wrote) ends the read.
        match tag {
            1 if at + 16 <= b.len() && at + 16 + 8 * u32_at(&b, at + 12) as usize <= b.len() => {
                let (thread, t, n) = (u32_at(&b, at), u64_at(&b, at + 4), u32_at(&b, at + 12) as usize);
                at += 16;
                let keys = (0..n).map(|i| u64_at(&b, at + 8 * i)).collect();
                at += 8 * n;
                s.by_thread.entry(thread).or_default().push((t, keys));
                last = (thread, t);
            }
            4 if at + 8 <= b.len() => {
                s.tops.insert(last, u64_at(&b, at));
                at += 8;
            }
            2 if at + 12 <= b.len() => {
                s.starts.insert(u32_at(&b, at), u64_at(&b, at + 4));
                at += 12;
            }
            3 if at + 10 <= b.len() && at + 10 + usize::from(u16::from_le_bytes([b[at + 8], b[at + 9]])) <= b.len() => {
                let key = u64_at(&b, at);
                let len = usize::from(u16::from_le_bytes([b[at + 8], b[at + 9]]));
                s.names.insert(key, String::from_utf8_lossy(&b[at + 10..at + 10 + len]).into_owned());
                at += 10 + len;
            }
            _ => break,
        }
    }
    for list in s.by_thread.values_mut() {
        list.sort_by_key(|x| x.0);
    }
    // larp's functions by name, and where larp.exe lay in the process.
    for (&key, name) in &mut s.names {
        let Some(offset) = name.strip_prefix("larp.exe+0x").and_then(|h| u64::from_str_radix(h.trim(), 16).ok()) else {
            continue;
        };
        s.larp = key - offset;
        if let Some(symbol) = larp_symbol(offset) {
            write!(name, " {symbol}").ok();
        }
    }
    s
}

/// The symbol at `offset` in the `larp.exe` beside this program (the build
/// that ran; the sampler has no PDB beside the copy it runs), from its PDB:
/// larp's functions and statics (a lock's name).
fn larp_symbol(offset: u64) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SYMBOL_INFOW, SYMOPT_UNDNAME, SymFromAddrW, SymInitializeW, SymLoadModuleExW, SymSetOptions,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const BASE: u64 = 0x1_4000_0000;
    const NAME: usize = 256;
    static LOADED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: dbghelp on this process, from the main thread only; `exe` ends in a 0.
    let loaded = *LOADED.get_or_init(|| unsafe {
        let Ok(exe) = std::env::current_exe() else { return false };
        let exe: Vec<u16> = exe.with_file_name("larp.exe").as_os_str().encode_wide().chain([0]).collect();
        SymSetOptions(SYMOPT_UNDNAME);
        let p = GetCurrentProcess();
        SymInitializeW(p, std::ptr::null(), 0) != 0
            && SymLoadModuleExW(p, std::ptr::null_mut(), exe.as_ptr(), std::ptr::null(), BASE, 0, std::ptr::null(), 0) != 0
    });
    if !loaded || offset >= 0x1000_0000 {
        return None;
    }
    let mut buffer = [0u64; (size_of::<SYMBOL_INFOW>() + NAME * 2).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<SYMBOL_INFOW>();
    let mut displacement = 0u64;
    // SAFETY: `info` is a zeroed SYMBOL_INFOW with NAME characters of room after it.
    unsafe {
        (*info).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
        (*info).MaxNameLen = NAME as u32;
        if SymFromAddrW(GetCurrentProcess(), BASE + offset, &mut displacement, info) == 0 || displacement > 0x1000 {
            return None;
        }
        let len = ((*info).NameLen as usize).min(NAME - 1);
        let symbol = String::from_utf16_lossy(std::slice::from_raw_parts((*info).Name.as_ptr(), len));
        Some(if displacement == 0 { symbol } else { format!("{symbol}+{displacement:#x}") })
    }
}

/// The source line of `offset` in the `larp.exe` beside this program, from
/// its PDB (loaded by [`larp_symbol`], called first; a line far into a large
/// function has no symbol from it, and is found here all the same).
fn larp_line(offset: u64) -> Option<String> {
    use windows_sys::Win32::System::Diagnostics::Debug::{IMAGEHLP_LINEW64, SymGetLineFromAddrW64};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const BASE: u64 = 0x1_4000_0000;
    let _ = larp_symbol(offset);
    // SAFETY: a zeroed IMAGEHLP_LINEW64 with its size set; dbghelp's file name lives while the module stays loaded.
    // (larp's PDB has no inline sites: inlined code gets the line of its call.)
    unsafe {
        let mut line: IMAGEHLP_LINEW64 = std::mem::zeroed();
        line.SizeOfStruct = size_of::<IMAGEHLP_LINEW64>() as u32;
        let mut displacement = 0u32;
        if SymGetLineFromAddrW64(GetCurrentProcess(), BASE + offset, &mut displacement, &mut line) == 0 || line.FileName.is_null() {
            return None;
        }
        let mut n = 0;
        while *line.FileName.add(n) != 0 {
            n += 1;
        }
        let file = String::from_utf16_lossy(std::slice::from_raw_parts(line.FileName, n));
        let file = file.rsplit(['\\', '/']).next().unwrap_or(&file).to_string();
        Some(format!("{file}:{}", line.LineNumber))
    }
}

/// The card's work and the draws, from the larp log's lines in the window.
fn card_from_log(path: &str, t: &Trace) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let from = t.unix_ns as i128 + ((t.begin as i128 - t.unix_at as i128) as f64 * 1e9 / t.hz) as i128;
    let to = from + ((t.end - t.begin) as f64 * 1e9 / t.hz) as i128;
    let (mut graphics, mut compute, mut idle, mut busy) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for line in text.lines() {
        let Some(ns) = line.get(..27).and_then(unix_of) else { continue };
        if ns < from || ns > to {
            continue;
        }
        if let Some(rest) = line.split("per frame over").nth(1).filter(|_| line.contains("the card's time by what ran")) {
            let num = |key: &str| rest.split(key).nth(1)?.split_whitespace().next()?.parse::<f64>().ok();
            graphics.extend(num("graphics queue "));
            compute.extend(num("compute queue "));
            // The queue's stretches with no list running: waiting for a submission or a copy.
            idle.extend(num("): between lists "));
        }
        if let Some(rest) = line.split("the card about ").nth(1).filter(|_| line.contains(" draws/frame;")) {
            busy.extend(rest.split('%').next().and_then(|v| v.trim().parse::<f64>().ok()));
        }
    }
    let mean = |v: &Vec<f64>| if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 };
    Some(format!(
        "card work {:.2} ms a frame on the graphics queue ({:.2} timed, less {:.2} between lists: waiting for a submission or a copy), {:.2} on compute ({} card-time lines; LARP_CARD_TIMES), card busy {:.0} % by larp's count ({} frame lines)",
        mean(&graphics) - mean(&idle),
        mean(&graphics),
        mean(&idle),
        mean(&compute),
        graphics.len(),
        mean(&busy),
        busy.len()
    ))
}

/// `2026-12-07T02:51:44.640628Z` as Unix nanoseconds.
fn unix_of(s: &str) -> Option<i128> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, sec, us) = (n(11..13)?, n(14..16)?, n(17..19)?, n(20..26)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86400 + h * 3600 + mi * 60 + sec) as i128) * 1_000_000_000 + us as i128 * 1000)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(prefix) = args.first() else {
        eprintln!("gellhorn-map <prefix> [--log <larp log>] [--target <ms>] [--who <function name text> [--on-path]] [--at <function name text>] [--thread <id>]");
        std::process::exit(2);
    };
    // `--names <offset> ...`: the function and line of offsets in larp.exe (hex, as `memsites` logs them).
    if prefix == "--names" {
        for offset in &args[1..] {
            let at = u64::from_str_radix(offset.trim_start_matches("0x"), 16).unwrap_or(0);
            println!("{offset} {} {}", larp_symbol(at).unwrap_or_default(), larp_line(at).unwrap_or_default());
        }
        return;
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let target: f64 = flag("--target").and_then(|v| v.parse().ok()).unwrap_or(1000.0 / 30.0);
    let t = read_trace(&format!("{prefix}.trace.bin"));
    let s = read_samples(&format!("{prefix}.samples.bin"));
    let title = |k: u64| k >= t.base && k < t.base + t.size;
    let name = |k: u64| -> String {
        if title(k) {
            format!("title+{:#x}", k - t.base)
        } else {
            s.names.get(&k).cloned().unwrap_or_else(|| format!("{k:#x}"))
        }
    };
    let mut report = String::new();
    let r = &mut report;
    let window = t.ms(t.end - t.begin) / 1e3;
    writeln!(r, "window {window:.1} s; events lost {}; waits under 20 us {}", t.lost, t.short_waits).ok();

    // Frames: present to present.
    let presents = &t.presents;
    if presents.len() < 3 {
        writeln!(r, "fewer than 3 presents in the window: no frames").ok();
        print!("{report}");
        return;
    }
    let workers: HashSet<u32> = t.jobs.keys().copied().collect();
    let mut csv = String::from("frame,start_ms,present_ms,base_ms,cpu_path_ms,run_ms,wake_ms,card_ms,poll_ms,pacing_ms,unresolved_ms,draws\n");
    let mut parts_sum: HashMap<Part, f64> = HashMap::new();
    let mut base_ms = Vec::new();
    let mut by_arm: HashMap<u64, Vec<f64>> = HashMap::new();
    let mut cpu_ms = Vec::new();
    let mut run_by_thread: HashMap<u32, f64> = HashMap::new();
    // Per part and object or place: ms, and times the path met it.
    let mut blocked_by: HashMap<(Part, u64), (f64, u64)> = HashMap::new();
    let mut path: Vec<Stretch> = Vec::new();
    for pair in presents.windows(2) {
        let (start, end, thread) = (pair[0].0, pair[1].0, pair[1].1);
        let stretches = t.walk(thread, end, start);
        let mut parts: HashMap<Part, f64> = HashMap::new();
        for st in &stretches {
            let ms = t.ms(st.b - st.a);
            *parts.entry(st.part).or_default() += ms;
            match st.part {
                Part::Run => *run_by_thread.entry(st.thread).or_default() += ms,
                p => {
                    let e = blocked_by.entry((p, st.what)).or_default();
                    e.0 += ms;
                    e.1 += 1;
                }
            }
        }
        // `--path <frame>`: that frame's walk, oldest first, by thread.
        if flag("--path").and_then(|f| f.parse::<u64>().ok()) == Some(pair[1].2) {
            let mut list: Vec<&Stretch> = stretches.iter().collect();
            list.sort_by_key(|st| st.a);
            writeln!(r, "\n== frame {}'s path, ms after the present before it: thread, part, ms, object or place", pair[1].2).ok();
            for st in list {
                writeln!(r, "  {:7.2} {:6} {:?} {:6.3} {}", t.ms(st.a - start), st.thread, st.part, t.ms(st.b - st.a), name(st.what)).ok();
            }
        }
        let p = |part| parts.get(&part).copied().unwrap_or(0.0);
        let cpu = p(Part::Run) + p(Part::Wake);
        let base = t.ms(end - start);
        writeln!(
            csv,
            "{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{}",
            pair[1].2,
            t.ms(start - t.begin),
            t.ms(end - t.begin),
            base,
            cpu,
            p(Part::Run),
            p(Part::Wake),
            p(Part::Card),
            p(Part::Poll),
            p(Part::Pacing),
            p(Part::Unresolved),
            pair[1].3
        )
        .ok();
        for part in PARTS {
            *parts_sum.entry(part).or_default() += p(part);
        }
        base_ms.push(base);
        cpu_ms.push(cpu);
        by_arm.entry(pair[1].4).or_default().push(base);
        path.extend(stretches);
    }
    let frames = base_ms.len() as f64;
    let mut sorted = base_ms.clone();
    sorted.sort_by(f64::total_cmp);
    let mut cpu_sorted = cpu_ms.clone();
    cpu_sorted.sort_by(f64::total_cmp);
    let off = base_ms.iter().filter(|&&m| (m - target).abs() > 2.0).count();
    let over100 = base_ms.iter().filter(|&&m| m > 100.0).count();
    let draws: f64 = presents[1..].iter().map(|p| p.3 as f64).sum::<f64>() / frames;
    writeln!(r, "\n== the four numbers ({} frames)", base_ms.len()).ok();
    writeln!(
        r,
        "base frame: median {:.2} ms, mean {:.2}, 99th {:.2} (1% low {:.1} fps), longest {:.1}; {:.1} fps",
        percentile(&sorted, 0.5),
        base_ms.iter().sum::<f64>() / frames,
        percentile(&sorted, 0.99),
        1000.0 / percentile(&sorted, 0.99),
        sorted.last().unwrap(),
        1000.0 * frames / base_ms.iter().sum::<f64>()
    )
    .ok();
    writeln!(
        r,
        "frames off a {target:.2} ms target by more than 2 ms: {off} ({:.1} %); over 100 ms: {over100}",
        100.0 * off as f64 / frames
    )
    .ok();
    writeln!(
        r,
        "CPU path: median {:.2} ms, mean {:.2}, 90th {:.2}",
        percentile(&cpu_sorted, 0.5),
        cpu_ms.iter().sum::<f64>() / frames,
        percentile(&cpu_sorted, 0.9)
    )
    .ok();
    // The stepper's arms (GELLHORN_STEP), each against the others in one boot.
    if by_arm.len() > 1 {
        let mut arms: Vec<_> = by_arm.iter_mut().collect();
        arms.sort_by_key(|a| *a.0);
        for (arm, list) in arms {
            list.sort_by(f64::total_cmp);
            writeln!(
                r,
                "arm {arm}: {} frames, median {:.2} ms, 90th {:.2}, {:.1} fps",
                list.len(),
                percentile(list, 0.5),
                percentile(list, 0.9),
                1000.0 * list.len() as f64 / list.iter().sum::<f64>()
            )
            .ok();
        }
    }
    let parts_line: Vec<String> = PARTS
        .iter()
        .map(|p| format!("{p:?} {:.2}", parts_sum.get(p).copied().unwrap_or(0.0) / frames))
        .collect();
    writeln!(r, "the frame's parts, ms a frame: {}", parts_line.join(", ")).ok();
    writeln!(r, "draws {draws:.0} a frame").ok();
    if let Some(log) = flag("--log") {
        writeln!(r, "{}", card_from_log(&log, &t).unwrap_or_else(|| format!("{log}: not read"))).ok();
    }

    // Who runs on the path.
    writeln!(r, "\n== threads on the path, ms a frame of `run`").ok();
    let mut threads: Vec<_> = run_by_thread.iter().collect();
    threads.sort_by(|a, b| b.1.total_cmp(a.1));
    // A thread's time blocked in the window, and each object's waits summed
    // over all threads: how much the threads stand still, and where.
    let mut waits: HashMap<u64, (f64, u64)> = HashMap::new();
    let blocked_ms = |thread: u32| {
        t.blocks.get(&thread).map_or(0.0, |list| {
            list.iter().map(|b| t.ms(b.t1.min(t.end).saturating_sub(b.t0.max(t.begin)))).sum::<f64>()
        })
    };
    let on_path: HashSet<u32> = threads.iter().take(16).map(|x| *x.0).collect();
    for (thread, list) in &t.blocks {
        if !on_path.contains(thread) {
            continue;
        }
        for b in list {
            if let Block::Wait(object) = b.what {
                let e = waits.entry(object).or_default();
                e.0 += t.ms(b.t1 - b.t0);
                e.1 += 1;
            }
        }
    }
    writeln!(r, "(ms a frame on the path; busy: ms a frame the thread ran, not blocked in a traced wait)").ok();
    for &(&thread, &ms) in threads.iter().take(16) {
        let start = s.starts.get(&thread).map_or("?".into(), |&a| name(a));
        let role = if workers.contains(&thread) { "job worker" } else { "" };
        let busy = (window * 1e3 - blocked_ms(thread)) / frames;
        writeln!(r, "  {:6.2}  busy {busy:5.2}  thread {thread} start {start} {role}", ms / frames).ok();
    }
    // `--spans`: each frame, the path's threads' time run inside it (not
    // blocked in a traced wait): how evenly the threads that share the
    // frame's work share it.
    if args.iter().any(|a| a == "--spans") {
        // The title's own threads but its job workers.
        let ids: Vec<u32> = threads
            .iter()
            .take(16)
            .map(|x| *x.0)
            .filter(|id| !workers.contains(id) && s.starts.get(id).is_some_and(|&a| title(a)))
            .collect();
        let run_in = |thread: u32, a: u64, b: u64| {
            let blocked: u64 = t.blocks.get(&thread).map_or(0, |list| {
                list.iter().map(|k| k.t1.min(b).saturating_sub(k.t0.max(a))).sum()
            });
            t.ms((b - a).saturating_sub(blocked))
        };
        let (mut most, mut mean) = (Vec::new(), Vec::new());
        // The functions on the stacks of the frame's longest thread (of
        // those that run under 90 % of the frame: the others wait where the
        // trace does not see it) against those of the other such threads.
        let (mut long_fns, mut other_fns): (HashMap<u64, u64>, HashMap<u64, u64>) = (HashMap::new(), HashMap::new());
        let (mut long_n, mut other_n) = (0u64, 0u64);
        // `--when <text>`: when in the frame (2 ms rows) the samples with
        // <text> on the stack fell, on the longest thread and on the others.
        let when = flag("--when");
        let (mut when_long, mut when_other): (Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new());
        writeln!(r, "\n== the path's threads' time run inside each frame (ms; one frame in 200 shown), the most and the mean of those over 10 ms").ok();
        for (i, pair) in presents.windows(2).enumerate() {
            let mut runs: Vec<(u32, f64)> = ids.iter().map(|&id| (id, run_in(id, pair[0].0, pair[1].0))).collect();
            runs.sort_by(|a, b| b.1.total_cmp(&a.1));
            let frame_ms = t.ms(pair[1].0 - pair[0].0);
            let shared: Vec<(u32, f64)> = runs.iter().copied().filter(|&(_, ms)| ms > 10.0 && ms < 0.9 * frame_ms).collect();
            if let Some(&(long, top)) = shared.first() {
                most.push(top);
                mean.push(shared.iter().map(|x| x.1).sum::<f64>() / shared.len() as f64);
                for &(id, _) in &shared {
                    let list = s.by_thread.get(&id).map_or(&[][..], Vec::as_slice);
                    let from = list.partition_point(|x| x.0 < pair[0].0);
                    for (at, keys) in &list[from..] {
                        if *at >= pair[1].0 {
                            break;
                        }
                        if let Some(what) = &when
                            && keys.iter().any(|&k| name(k).contains(what.as_str()))
                        {
                            let bin = (t.ms(at - pair[0].0) / 2.0) as usize;
                            let row = if id == long { &mut when_long } else { &mut when_other };
                            if row.len() <= bin {
                                row.resize(bin + 1, 0);
                            }
                            row[bin] += 1;
                        }
                        let (map, n) = if id == long { (&mut long_fns, &mut long_n) } else { (&mut other_fns, &mut other_n) };
                        *n += 1;
                        let mut seen = keys.clone();
                        seen.sort_unstable();
                        seen.dedup();
                        for k in seen {
                            *map.entry(k).or_default() += 1;
                        }
                    }
                }
            }
            if i % 200 == 0 {
                let line: Vec<String> = runs.iter().map(|(id, ms)| format!("{id}:{ms:.1}")).collect();
                writeln!(r, "  frame {} ({:.1} ms): {}", pair[1].2, t.ms(pair[1].0 - pair[0].0), line.join(" ")).ok();
            }
        }
        most.sort_by(f64::total_cmp);
        mean.sort_by(f64::total_cmp);
        writeln!(r, "  the most: median {:.2} ms; the mean of those over 10 ms: median {:.2} ms", percentile(&most, 0.5), percentile(&mean, 0.5)).ok();
        let share = |c: Option<&u64>, n: u64| 100.0 * c.copied().unwrap_or(0) as f64 / n.max(1) as f64;
        let mut diff: Vec<(u64, f64, f64)> =
            long_fns.iter().map(|(&k, c)| (k, share(Some(c), long_n), share(other_fns.get(&k), other_n))).collect();
        diff.sort_by(|a, b| (b.1 - b.2).total_cmp(&(a.1 - a.2)));
        writeln!(r, "  on the longest thread's stacks against the others' ({long_n} and {other_n} samples): share there, share in the others").ok();
        for (k, a, b) in diff.into_iter().take(25) {
            writeln!(r, "    {a:5.1}% {b:5.1}%  {}", name(k)).ok();
        }
        if let Some(what) = &when {
            let row = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(" ");
            writeln!(r, "  samples with {what} by 2 ms of the frame, the longest thread: {}", row(&when_long)).ok();
            writeln!(r, "  the others: {}", row(&when_other)).ok();
        }
    }
    writeln!(r, "\n== the waits of the threads above by object: ms a frame, waits a frame (the heaviest 16)").ok();
    let mut by_object: Vec<_> = waits.into_iter().collect();
    by_object.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
    for (object, (ms, n)) in by_object.into_iter().take(16) {
        let named = object.checked_sub(s.larp).filter(|_| s.larp != 0).and_then(larp_symbol);
        let what = named.map_or(format!("{object:#x}"), |n| format!("{object:#x} larp.exe {n}"));
        writeln!(r, "  {:7.2}  {:7.1}  {what}", ms / frames, n as f64 / frames).ok();
    }
    writeln!(
        r,
        "\n== where the path waits or passes between threads, by object or place: ms a frame, times a frame (the heaviest 16; Wake: to the thread that signalled)"
    )
    .ok();
    let mut blocked: Vec<_> = blocked_by.iter().collect();
    blocked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)));
    for ((part, what), (ms, n)) in blocked.into_iter().take(16) {
        let what = if *part == Part::Poll {
            format!("title+{what:#x}")
        } else {
            // A lock of larp's is a static of its own, by name.
            let named = what.checked_sub(s.larp).filter(|_| s.larp != 0).and_then(larp_symbol);
            named.map_or(format!("{what:#x}"), |n| format!("{what:#x} larp.exe {n}"))
        };
        writeln!(r, "  {:6.2}  {:6.1}  {part:?} {what}", ms / frames, *n as f64 / frames).ok();
    }

    // The path's running stretches per thread, by time, for the lookups below.
    let mut runs: HashMap<u32, Vec<(u64, u64)>> = HashMap::new();
    for st in path.iter().filter(|st| st.part == Part::Run) {
        runs.entry(st.thread).or_default().push((st.a, st.b));
    }
    for list in runs.values_mut() {
        list.sort();
    }
    let inside = |thread: u32, at: u64| {
        runs.get(&thread).is_some_and(|list| {
            let i = list.partition_point(|r| r.0 <= at);
            i > 0 && at < list[i - 1].1
        })
    };

    // Jobs on the path: their overlap with its running stretches.
    let mut job_path: HashMap<u64, f64> = HashMap::new();
    let mut job_all: HashMap<u64, (f64, u64)> = HashMap::new();
    for (&thread, jobs) in &t.jobs {
        for j in jobs {
            let e = job_all.entry(j.function).or_default();
            e.0 += t.ms(j.t1 - j.t0);
            e.1 += 1;
            if let Some(list) = runs.get(&thread) {
                let mut i = list.partition_point(|r| r.1 <= j.t0);
                while i < list.len() && list[i].0 < j.t1 {
                    let (a, b) = (list[i].0.max(j.t0), list[i].1.min(j.t1));
                    if b > a {
                        *job_path.entry(j.function).or_default() += t.ms(b - a);
                    }
                    i += 1;
                }
            }
        }
    }
    let job_total: f64 = job_all.values().map(|v| v.0).sum::<f64>() / frames;
    let jobs_count: u64 = job_all.values().map(|v| v.1).sum();
    writeln!(
        r,
        "\n== jobs: {:.0} a frame, {job_total:.2} ms of workers a frame; on the path {:.2} ms a frame. The heaviest on the path (ms a frame on it, all their ms a frame, runs a frame):",
        jobs_count as f64 / frames,
        job_path.values().sum::<f64>() / frames
    )
    .ok();
    let mut jp: Vec<_> = job_path.iter().collect();
    jp.sort_by(|a, b| b.1.total_cmp(a.1));
    for (&f, &ms) in jp.into_iter().take(30) {
        let (all, n) = job_all[&f];
        writeln!(r, "  {:6.2}  {:6.2}  {:5.1}  {}", ms / frames, all / frames, n as f64 / frames, name(f)).ok();
    }

    // Functions on the path, from the samples that fall in its running stretches.
    let (mut on_path, mut all_samples) = (0u64, 0u64);
    let mut own: HashMap<u64, u64> = HashMap::new();
    let mut total: HashMap<u64, u64> = HashMap::new();
    let mut callers: HashMap<u64, HashMap<u64, u64>> = HashMap::new();
    let mut module: HashMap<String, u64> = HashMap::new();
    for (&thread, list) in &s.by_thread {
        for (at, keys) in list {
            all_samples += 1;
            if !inside(thread, *at) || keys.is_empty() {
                continue;
            }
            on_path += 1;
            *own.entry(keys[0]).or_default() += 1;
            if let Some(&up) = keys.get(1) {
                *callers.entry(keys[0]).or_default().entry(up).or_default() += 1;
            }
            let mut seen = HashSet::new();
            for &k in keys {
                if seen.insert(k) {
                    *total.entry(k).or_default() += 1;
                }
            }
            let m = if title(keys[0]) {
                "title".to_string()
            } else {
                name(keys[0]).split('+').next().unwrap_or("?").to_string()
            };
            *module.entry(m).or_default() += 1;
        }
    }
    let n = on_path.max(1) as f64;
    // At 1 kHz a running stretch of n ms has n samples; a thread blocked in a
    // wait the trace does not see (larp's own, a lock) leaves none.
    let run_ms = parts_sum.get(&Part::Run).copied().unwrap_or(0.0);
    writeln!(
        r,
        "\n== samples: {all_samples} in the window, {on_path} on the path's running stretches ({:.0} % of their ms: the rest blocked in waits not traced, or not sampled)",
        100.0 * on_path as f64 / run_ms.max(1.0)
    )
    .ok();
    let mut mods: Vec<_> = module.into_iter().collect();
    mods.sort_by_key(|m| std::cmp::Reverse(m.1));
    let mods: Vec<String> = mods.iter().take(8).map(|(m, c)| format!("{m} {:.1}%", 100.0 * *c as f64 / n)).collect();
    writeln!(r, "top frame's module on the path: {}", mods.join(", ")).ok();
    writeln!(r, "\n== the path's top 30 functions, self (share of the path's samples; its callers):").ok();
    let mut top: Vec<_> = own.iter().collect();
    top.sort_by_key(|x| std::cmp::Reverse(*x.1));
    for (&k, &c) in top.into_iter().take(30) {
        let mut up: Vec<_> = callers.get(&k).map(|m| m.iter().collect()).unwrap_or_default();
        up.sort_by_key(|x| std::cmp::Reverse(*x.1));
        let up: Vec<String> =
            up.iter().take(3).map(|&(&u, &uc)| format!("{} {:.0}%", name(u), 100.0 * uc as f64 / c as f64)).collect();
        writeln!(r, "  {:5.1}%  {}  <- {}", 100.0 * c as f64 / n, name(k), up.join(", ")).ok();
    }
    writeln!(r, "\n== the path's top 30 functions, total (on the stack anywhere):").ok();
    let mut top: Vec<_> = total.iter().collect();
    top.sort_by_key(|x| std::cmp::Reverse(*x.1));
    for (&k, &c) in top.into_iter().take(30) {
        writeln!(r, "  {:5.1}%  {}", 100.0 * c as f64 / n, name(k)).ok();
    }
    // `--who <text>`: of all samples, on the path or not (`--on-path`: the
    // path's only), those with a function named with <text> on the stack:
    // by the two callers below it, and by the function on top (what runs
    // under it).
    if let Some(what) = flag("--who") {
        let path_only = args.iter().any(|a| a == "--on-path");
        let mut by: HashMap<(u64, u64), u64> = HashMap::new();
        let (mut tops, mut calls): (HashMap<u64, u64>, HashMap<u64, u64>) = (HashMap::new(), HashMap::new());
        let (mut n, mut on) = (0u64, 0u64);
        for (&thread, list) in &s.by_thread {
            for (t, keys) in list {
                if path_only && !inside(thread, *t) {
                    continue;
                }
                if let Some(i) = keys.iter().position(|&k| name(k).contains(&what)) {
                    n += 1;
                    on += u64::from(inside(thread, *t));
                    let at = |j: usize| keys.get(i + j).copied().unwrap_or(0);
                    *by.entry((at(1), at(2))).or_default() += 1;
                    *tops.entry(keys[0]).or_default() += 1;
                    *calls.entry(if i == 0 { 0 } else { keys[i - 1] }).or_default() += 1;
                }
            }
        }
        let share = |c: u64| 100.0 * c as f64 / n.max(1) as f64;
        writeln!(r, "\n== samples with {what} on the stack: {n} ({:.2} % of all; {on} on the path, {:.1} % of the path's), by its caller and theirs:", 100.0 * n as f64 / all_samples.max(1) as f64, 100.0 * on as f64 / on_path.max(1) as f64).ok();
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by_key(|x| std::cmp::Reverse(x.1));
        for ((a, b), c) in by.into_iter().take(16) {
            writeln!(r, "  {:5.1}%  {} <- {}", share(c), name(a), name(b)).ok();
        }
        writeln!(r, "by the function on top:").ok();
        let mut tops: Vec<_> = tops.into_iter().collect();
        tops.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (k, c) in tops.into_iter().take(16) {
            writeln!(r, "  {:5.1}%  {}", share(c), name(k)).ok();
        }
        writeln!(r, "by the function it calls (0: its own code):").ok();
        let mut calls: Vec<_> = calls.into_iter().collect();
        calls.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (k, c) in calls.into_iter().take(20) {
            writeln!(r, "  {:5.1}%  {}", share(c), if k == 0 { "(itself)".into() } else { name(k) }).ok();
        }
    }
    // `--thread <id>`: all of a thread's samples, by the function on top and
    // by the functions on the stack.
    if let Some(id) = flag("--thread").and_then(|t| t.parse::<u32>().ok()) {
        let (mut tops, mut total): (HashMap<u64, u64>, HashMap<u64, u64>) = (HashMap::new(), HashMap::new());
        let list = s.by_thread.get(&id).map_or(&[][..], Vec::as_slice);
        for (_, keys) in list {
            if let Some(&k) = keys.first() {
                *tops.entry(k).or_default() += 1;
            }
            let mut seen: Vec<u64> = keys.clone();
            seen.sort_unstable();
            seen.dedup();
            for k in seen {
                *total.entry(k).or_default() += 1;
            }
        }
        let n = list.len().max(1) as f64;
        for (title, map) in [("on top", tops), ("on the stack", total)] {
            writeln!(r, "\n== thread {id}: {} samples, by the function {title}:", list.len()).ok();
            let mut v: Vec<_> = map.into_iter().collect();
            v.sort_by_key(|x| std::cmp::Reverse(x.1));
            for (k, c) in v.into_iter().take(25) {
                writeln!(r, "  {:5.1}%  {}", 100.0 * c as f64 / n, name(k)).ok();
            }
        }
    }
    // `--at <text>`: of the path's samples whose top function is named with
    // <text> (larp's), the source lines they fell on (record 4's addresses).
    if let Some(what) = flag("--at") {
        let mut lines: HashMap<String, u64> = HashMap::new();
        let mut n = 0u64;
        for (&thread, list) in &s.by_thread {
            for (at, keys) in list {
                if !inside(thread, *at) || keys.first().is_none_or(|&k| !name(k).contains(&what)) {
                    continue;
                }
                let Some(&pc) = s.tops.get(&(thread, *at)) else { continue };
                n += 1;
                let line = pc.checked_sub(s.larp).and_then(larp_line).unwrap_or_else(|| format!("{pc:#x}"));
                *lines.entry(line).or_default() += 1;
            }
        }
        writeln!(r, "\n== the path's samples with {what} on top: {n}, by source line:").ok();
        let mut lines: Vec<_> = lines.into_iter().collect();
        lines.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (line, c) in lines.into_iter().take(30) {
            writeln!(r, "  {:5.1}%  {line}", 100.0 * c as f64 / n.max(1) as f64).ok();
        }
    }
    print!("{report}");
    let out = format!("{prefix}.frames.csv");
    if let Err(e) = std::fs::write(&out, csv) {
        eprintln!("{out}: {e}");
    }
    let _ = std::fs::write(format!("{prefix}.map.txt"), &report);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(blocks: Vec<(u32, Blocked)>, signals: Vec<(u64, u64, u32, bool)>) -> Trace {
        let mut t = Trace {
            hz: 1e6,
            base: 0,
            size: 0,
            begin: 0,
            end: 0,
            unix_ns: 0,
            unix_at: 0,
            blocks: HashMap::new(),
            signals: HashMap::new(),
            presents: Vec::new(),
            jobs: HashMap::new(),
            lost: 0,
            short_waits: 0,
        };
        for (thread, b) in blocks {
            t.blocks.entry(thread).or_default().push(b);
        }
        for (object, at, thread, card) in signals {
            t.signals.entry(object).or_default().push((at, thread, card));
        }
        for l in t.blocks.values_mut() {
            l.sort_by_key(|b| b.t1);
        }
        t
    }

    #[test]
    fn walk_follows_the_waker_and_tiles_the_frame() {
        // Thread 1 presents at 1000 after waiting on object 7 from 300 to
        // 600; thread 2 signalled 7 at 550 after its own pacing wait 0..200.
        let t = trace(
            vec![
                (1, Blocked { t0: 300, t1: 600, what: Block::Wait(7) }),
                (2, Blocked { t0: 0, t1: 200, what: Block::Frame(0) }),
            ],
            vec![(7, 550, 2, false)],
        );
        let path = t.walk(1, 1000, 100);
        let parts: Vec<_> = path.iter().map(|s| (s.thread, s.a, s.b, s.part)).collect();
        assert_eq!(
            parts,
            vec![
                (1, 600, 1000, Part::Run),
                (1, 550, 600, Part::Wake),
                (2, 200, 550, Part::Run),
                (2, 100, 200, Part::Pacing),
            ]
        );
        assert_eq!(path.iter().map(|s| s.b - s.a).sum::<u64>(), 900);
    }

    #[test]
    fn a_card_signal_or_none_stays_on_the_thread() {
        let t = trace(
            vec![
                (1, Blocked { t0: 100, t1: 300, what: Block::Wait(5) }),
                (1, Blocked { t0: 400, t1: 500, what: Block::Wait(6) }),
            ],
            vec![(6, 450, 9, true)],
        );
        let path = t.walk(1, 600, 0);
        let parts: Vec<_> = path.iter().map(|s| (s.a, s.b, s.part)).collect();
        assert_eq!(
            parts,
            vec![
                (500, 600, Part::Run),
                (400, 500, Part::Card),
                (300, 400, Part::Run),
                (100, 300, Part::Unresolved),
                (0, 100, Part::Run),
            ]
        );
    }

    #[test]
    fn log_time() {
        assert_eq!(unix_of("1970-01-01T00:00:01.000002Z"), Some(1_000_002_000));
        assert_eq!(unix_of("2026-12-07T02:51:44.640628Z"), Some(1_796_611_904_640_628_000));
    }
}
