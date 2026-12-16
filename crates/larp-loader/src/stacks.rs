//! Where every thread is: `LARP_STACKS=<seconds>[,<seconds>...]` prints
//! each thread's unwound stack as `module+rva` that many seconds after
//! [`dump_stacks_on_schedule`], to find what a title waits on.

use std::ffi::c_void;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::{MAX_FRAMES, locate, unwind_copy};

/// The most of a stack copied for a walk ([`frames_of`]), and the zeros after.
const COPY_BYTES: usize = 512 << 10;
const COPY_SLACK: usize = 64 << 10;

thread_local! {
    /// A walking thread's copy of the stack it walks, made before any suspend.
    static COPY: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; COPY_BYTES + COPY_SLACK]);
}

/// Reads `LARP_STACKS` and, if set, starts a thread that prints every
/// thread's stack at each listed time (seconds from now).
pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("LARP_STACKS") else {
        return;
    };
    let mut times: Vec<f64> = list
        .split(',')
        .filter_map(|t| t.trim().parse().ok())
        .collect();
    times.sort_by(f64::total_cmp);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for t in times {
            let at = std::time::Duration::from_secs_f64(t.max(0.0));
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

/// `THREAD_BASIC_INFORMATION` (ntddk).
#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// The ids of this process's threads but the calling one.
pub fn thread_ids() -> Vec<u32> {
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    let mut ids = Vec::new();
    if snapshot == INVALID_HANDLE_VALUE {
        return ids;
    }
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    ids
}

/// `LARP_SAMPLE=<seconds>` (off unless set, release builds too): where the
/// busiest threads spend their time. Each second the three threads with the
/// most processor time in the second before (`GetThreadTimes`) are sampled
/// in turn, one every 4 ms: suspended, the stack copied and unwound as in
/// [`dump_stacks`]. Every `<seconds>` the log gets each thread's share of one
/// core (the twelve busiest, with names and starts) and, per sampled thread,
/// the functions most
/// often on top of the stack ("self"), those most often anywhere in it
/// ("total", the callers included), the title's function nearest the top
/// ("title", its calls into the system or larp counted to it), the same for
/// the samples whose top is outside the title ("calls", who waits or calls
/// out) and the top frame's module; then the counts start over. A function
/// is its start (`module+rva` of the unwind table's entry); code without one
/// counts by its 64-byte line. Each sample stops the thread for the copy,
/// about 10 to 50 µs.
pub fn sample_on_env() {
    let Some(every) = std::env::var("LARP_SAMPLE")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
    else {
        return;
    };
    eprintln!("larp: sampling the three busiest threads, one every 4 ms, reported every {every} s (LARP_SAMPLE)");
    std::thread::spawn(move || {
        use std::collections::HashMap;
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetThreadTimes, THREAD_QUERY_LIMITED_INFORMATION};
        #[derive(Default)]
        struct Counts {
            samples: u64,
            own: HashMap<u64, u64>,
            all: HashMap<u64, u64>,
            title: HashMap<u64, u64>,
            calls: HashMap<u64, u64>,
            mxcsr: HashMap<u32, u64>,
        }
        // `LARP_FTZ_AB=1`: FTZ and DAZ forced on every thread the title made
        // in odd report periods and cleared in even ones, for a same-run A/B of
        // the frame lines; off if the title set them itself (seen in period 0).
        let mut ab = std::env::var("LARP_FTZ_AB").as_deref() == Ok("1");
        let mut period = 0u64;
        let mut made_by_title: HashMap<u32, bool> = HashMap::new();
        // Whether an image (by its base) is the title's (`larp-image-*`).
        let mut titles: HashMap<u64, bool> = HashMap::new();
        let mut cycles: HashMap<u32, u64> = HashMap::new();
        let mut threads: HashMap<u32, Counts> = HashMap::new();
        let mut since = std::time::Instant::now();
        let mut seen = Vec::with_capacity(MAX_FRAMES);
        // Processor time of each thread since the last report, in 100 ns.
        let mut busy: HashMap<u32, u64> = HashMap::new();
        loop {
            // The three busiest threads of the last second, sampled in turn.
            let mut ranked: Vec<(u64, u32)> = Vec::new();
            let mut now = HashMap::with_capacity(cycles.len());
            for id in thread_ids() {
                // SAFETY: a handle of our own process's thread, closed here.
                let c = unsafe {
                    let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
                    if h.is_null() {
                        continue;
                    }
                    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
                    GetThreadTimes(h, &mut created, &mut exited, &mut kernel, &mut user);
                    CloseHandle(h);
                    let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
                    t(kernel) + t(user)
                };
                let delta = c.saturating_sub(*cycles.get(&id).unwrap_or(&c));
                *busy.entry(id).or_default() += delta;
                ranked.push((delta, id));
                now.insert(id, c);
            }
            cycles = now;
            if ab && period > 0 {
                let first = made_by_title.is_empty();
                for &id in cycles.keys() {
                    if *made_by_title.entry(id).or_insert_with(|| named(id).1.starts_with("larp-image")) {
                        let own = set_ftz(id, period % 2 == 1);
                        if first && own & 0x8040 != 0 {
                            ab = false;
                            eprintln!("larp: a title thread has FTZ/DAZ of its own (MXCSR {own:#x}); LARP_FTZ_AB off");
                        }
                    }
                }
            }
            ranked.sort_unstable_by_key(|&(d, _)| std::cmp::Reverse(d));
            // SAFETY: opens threads of our own process, closed below.
            let handles: Vec<(u32, HANDLE)> = ranked
                .iter()
                .take(3)
                .filter(|&&(d, _)| d > 0)
                .map(|&(_, id)| (id, unsafe {
                    OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id)
                }))
                .filter(|(_, h)| !h.is_null())
                .collect();
            let second = std::time::Instant::now();
            let mut tick = 0usize;
            while second.elapsed() < std::time::Duration::from_secs(1) {
                std::thread::sleep(std::time::Duration::from_millis(4));
                if handles.is_empty() {
                    continue;
                }
                let (id, thread) = handles[tick % handles.len()];
                tick += 1;
                let (frames, _, mxcsr) = frames_of(thread);
                if frames.is_empty() {
                    continue;
                }
                if period == 0 && mxcsr & 0x8040 != 0 && ab {
                    ab = false;
                    eprintln!("larp: the title sets FTZ/DAZ itself (MXCSR {mxcsr:#x}); LARP_FTZ_AB off");
                }
                let counts = threads.entry(id).or_default();
                counts.samples += 1;
                *counts.mxcsr.entry(mxcsr).or_default() += 1;
                seen.clear();
                let mut in_title = false;
                for (i, &pc) in frames.iter().enumerate() {
                    let (key, image) = function_of(pc);
                    if i == 0 {
                        *counts.own.entry(key).or_default() += 1;
                    }
                    if !seen.contains(&key) {
                        seen.push(key);
                        *counts.all.entry(key).or_default() += 1;
                    }
                    let title = image != 0
                        && *titles.entry(image).or_insert_with(|| locate(image as usize).starts_with("larp-image"));
                    if title && !in_title {
                        in_title = true;
                        *counts.title.entry(key).or_default() += 1;
                        if i > 0 {
                            *counts.calls.entry(key).or_default() += 1;
                        }
                    }
                }
            }
            for (_, thread) in handles {
                // SAFETY: we opened it.
                unsafe { CloseHandle(thread) };
            }
            if since.elapsed().as_secs() >= every {
                report(&mut threads, &mut busy, since.elapsed().as_secs_f64());
                since = std::time::Instant::now();
                period += 1;
                if ab {
                    eprintln!(
                        "larp: FTZ/DAZ on the title's threads for the next {every} s: {} (LARP_FTZ_AB)",
                        if period % 2 == 1 { "on" } else { "off" }
                    );
                }
            }
        }

        /// The thread's name and where it started (`module+rva`).
        fn named(id: u32) -> (String, String) {
            // SAFETY: a handle of our own process's thread, closed here.
            unsafe {
                let h = OpenThread(THREAD_QUERY_INFORMATION, 0, id);
                if h.is_null() {
                    return (String::new(), String::new());
                }
                let named = (name_of(h), locate(start_of(h)));
                CloseHandle(h);
                named
            }
        }

        fn report(threads: &mut HashMap<u32, Counts>, busy: &mut HashMap<u32, u64>, secs: f64) {
            let mut cpu: Vec<_> = busy.drain().collect();
            cpu.sort_unstable_by_key(|&(_, t)| std::cmp::Reverse(t));
            eprintln!("larp: sample over {secs:.0} s: the busiest threads, % of one core:");
            for (id, t) in cpu.into_iter().take(12) {
                let (name, start) = named(id);
                eprintln!("  {:5.1}%  thread {id} \"{name}\" start {start}", t as f64 / (secs * 1e5));
            }
            let mut list: Vec<_> = threads.drain().collect();
            list.sort_by_key(|(_, c)| std::cmp::Reverse(c.samples));
            for (id, c) in list.into_iter().take(3) {
                let n = c.samples.max(1) as f64;
                let (name, start) = named(id);
                eprintln!("larp: sample over {secs:.0} s: thread {id} \"{name}\" start {start}, {} samples", c.samples);
                let mut modules: HashMap<String, u64> = HashMap::new();
                for (&k, &v) in &c.own {
                    let at = locate(k as usize);
                    let module = at.split('+').next().unwrap_or(&at).to_string();
                    *modules.entry(module).or_default() += v;
                }
                let mut modules: Vec<_> = modules.into_iter().collect();
                modules.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                let line: Vec<_> = modules.iter().take(8).map(|(m, v)| format!("{m} {:.1}%", 100.0 * *v as f64 / n)).collect();
                eprintln!("  top frame's module: {}", line.join(", "));
                let mut mx: Vec<_> = c.mxcsr.iter().collect();
                mx.sort_by_key(|(_, v)| std::cmp::Reverse(**v));
                let mx: Vec<_> = mx.iter().map(|(m, v)| format!("{m:#x} {:.1}%", 100.0 * **v as f64 / n)).collect();
                eprintln!("  MXCSR: {}", mx.join(", "));
                for (what, map) in [("self", &c.own), ("total", &c.all), ("title", &c.title), ("calls", &c.calls)] {
                    let mut top: Vec<_> = map.iter().collect();
                    top.sort_by_key(|(_, v)| std::cmp::Reverse(**v));
                    for (&k, &v) in top.into_iter().take(30) {
                        eprintln!("  {what:<5} {:5.1}%  {}{}", 100.0 * v as f64 / n, locate(k as usize), symbol(k));
                    }
                }
            }
        }
    });
}

/// ` name` of the symbol at `address` (larp's own from its PDB, the system's
/// from their exports), or nothing; the title has no symbols. Only one
/// sampler's thread calls it (dbghelp is single-threaded).
pub fn symbol(address: u64) -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS, SYMOPT_UNDNAME, SymFromAddrW, SymInitializeW, SymSetOptions,
    };
    static READY: std::sync::Once = std::sync::Once::new();
    // SAFETY: dbghelp on this process, from this thread only.
    READY.call_once(|| unsafe {
        SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS);
        SymInitializeW(GetCurrentProcess(), std::ptr::null(), 1);
    });
    const NAME: usize = 256;
    // A SYMBOL_INFOW with room for its name after it, 8-byte aligned.
    let mut buffer = [0u64; (size_of::<SYMBOL_INFOW>() + NAME * 2).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<SYMBOL_INFOW>();
    let mut displacement = 0u64;
    // SAFETY: `info` points at a zeroed SYMBOL_INFOW with NAME characters of
    // room after its one; dbghelp writes at most MaxNameLen of them.
    unsafe {
        (*info).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
        (*info).MaxNameLen = NAME as u32;
        // Far from a symbol is the nearest export of an image without symbols, not a name.
        if SymFromAddrW(GetCurrentProcess(), address, &mut displacement, info) == 0 || displacement > 0x1000 {
            return String::new();
        }
        let len = ((*info).NameLen as usize).min(NAME - 1);
        let name = std::slice::from_raw_parts((*info).Name.as_ptr(), len);
        format!(" {}", String::from_utf16_lossy(name))
    }
}

/// The start of the function holding `pc` (its unwind table entry), else
/// `pc`'s 64-byte line; and the base of its image (0 without an entry).
pub fn function_of(pc: u64) -> (u64, u64) {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlLookupFunctionEntry;
    let mut image = 0;
    // SAFETY: looks up the function table entry covering `pc`, if any.
    let entry = unsafe { RtlLookupFunctionEntry(pc, &mut image, std::ptr::null_mut()) };
    if entry.is_null() {
        (pc & !63, 0)
    } else {
        // SAFETY: a live entry of `image`'s table.
        (image + u64::from(unsafe { (*entry).BeginAddress }), image)
    }
}

/// Prints every other thread's stack to stderr. Each thread is suspended
/// only while its context is read and unwound into a buffer allocated
/// beforehand (it may hold the heap lock).
pub fn dump_stacks() {
    let ids = thread_ids();
    eprintln!("larp: stacks of {} threads", ids.len());
    for id in ids {
        // SAFETY: opens a thread of our own process.
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        let (frames, (priority, base), _) = frames_of(thread);
        eprintln!(
            "  thread {id} \"{}\" start {} priority {priority} (base {base})",
            name_of(thread),
            locate(start_of(thread))
        );
        for (i, pc) in frames.into_iter().enumerate() {
            eprintln!("    #{i:<2} {}", locate(pc as usize));
        }
        // SAFETY: we opened it.
        unsafe { CloseHandle(thread) };
    }
}

/// The return addresses of a thread of this process (its program counter
/// first), the thread suspended only while its stack is copied. `thread`
/// needs suspend, get-context and query rights. Empty if it could not be read.
pub fn thread_frames(thread: HANDLE) -> Vec<u64> {
    frames_of(thread).0
}

/// The thread's frames, its current and base scheduling priority (0-31) and
/// its MXCSR (0 if the context could not be read).
fn frames_of(thread: HANDLE) -> (Vec<u64>, (i32, i32), u32) {
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    // The copy's buffer is made now, before the suspend below (a suspended
    // thread may hold the heap's lock).
    COPY.with(|_| ());
    let mut info: BasicInfo = BasicInfo {
        exit_status: 0,
        teb: std::ptr::null(),
        client_id: [0; 2],
        affinity: 0,
        priority: 0,
        base_priority: 0,
    };
    // SAFETY: writes `info`, whose layout and size are the system's.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadBasicInformation,
            (&raw mut info).cast(),
            size_of::<BasicInfo>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || info.teb.is_null() {
        return (frames, (0, 0), 0);
    }
    // SAFETY: the TEB of a live thread of this process: its NT_TIB holds
    // the stack base at +8 and the stack limit at +0x10.
    let (high, low) = unsafe { (info.teb.add(1).read(), info.teb.add(2).read()) };
    // SAFETY: zeroed is a valid CONTEXT.
    let mut context = Aligned(unsafe { std::mem::zeroed() });
    context.0.ContextFlags = CONTEXT_FULL_AMD64;
    let mut mxcsr = 0;
    // The stack is copied while the thread is suspended and unwound after
    // the resume, in the copy (`unwind_copy`): unwinding the live stack can
    // read pages the thread never committed and fault. The read goes through
    // the kernel, which fails where memory is missing instead of faulting;
    // the buffer was made before the suspend.
    COPY.with(|copy| {
        let mut copy = copy.borrow_mut();
        let mut got = None;
        // SAFETY: suspends, reads and resumes a thread that is not this one;
        // nothing between suspend and resume allocates or takes a lock the
        // thread could hold.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return;
            }
            if GetThreadContext(thread, &mut context.0) != 0 {
                mxcsr = context.0.MxCsr;
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(COPY_BYTES);
                let mut read = 0usize;
                let ok = rsp >= low
                    && want > 0
                    && ReadProcessMemory(
                        GetCurrentProcess(),
                        rsp as *const c_void,
                        copy.as_mut_ptr().cast(),
                        want,
                        &mut read,
                    ) != 0;
                got = Some(if ok { want } else { read });
            }
            ResumeThread(thread);
        }
        if let Some(len) = got {
            copy[len..].fill(0);
            unwind_copy(context.0, &copy, len, &mut frames);
        }
    });
    (frames, (info.priority, info.base_priority), mxcsr)
}

/// Sets (`on`) or clears FTZ and DAZ (flush denormal results, read denormal
/// inputs as zero) in a thread's MXCSR, the thread suspended for it. On
/// Intel cores a denormal costs a microcode assist of about a hundred cycles;
/// the console's Zen 2 pays far less, so title math that makes them is slow
/// here only. Returns the MXCSR before (0 if it could not be read).
fn set_ftz(id: u32, on: bool) -> u32 {
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT_FLOATING_POINT_AMD64, SetThreadContext};
    use windows_sys::Win32::System::Threading::THREAD_SET_CONTEXT;
    const FTZ_DAZ: u32 = 0x8040;
    // SAFETY: a thread of our own process, suspended while its floating-point
    // context is read and written back with only MXCSR changed; closed here.
    unsafe {
        let h = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT, 0, id);
        if h.is_null() {
            return 0;
        }
        let mut own = 0;
        if SuspendThread(h) != u32::MAX {
            let mut c = Aligned(std::mem::zeroed());
            c.0.ContextFlags = CONTEXT_FLOATING_POINT_AMD64;
            if GetThreadContext(h, &mut c.0) != 0 {
                // The legacy save area's MXCSR: the one CONTEXT_FLOATING_POINT fills.
                own = c.0.Anonymous.FltSave.MxCsr;
                let want = if on { own | FTZ_DAZ } else { own & !FTZ_DAZ };
                if want != own {
                    c.0.MxCsr = want;
                    c.0.Anonymous.FltSave.MxCsr = want;
                    SetThreadContext(h, &c.0);
                }
            }
            ResumeThread(h);
        }
        CloseHandle(h);
        own
    }
}

/// Where a thread started (`thread` with query rights).
pub fn thread_start(thread: HANDLE) -> usize {
    start_of(thread)
}

fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    // SAFETY: writes one pointer-sized start address.
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    // SAFETY: the system allocates the string; we free it with LocalFree.
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}
