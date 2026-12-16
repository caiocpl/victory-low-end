//! The title's job workers, seen job by job for the trace
//! ([`crate::trace`], [`Kind::Job`](crate::trace::Kind::Job)).
//!
//! Every job of the title runs at one place: the workers' loop (title
//! +0x221c1f0, the function of the threads started at +0x2215ea0) pops a
//! node from its queues (+0x4d9d9f0, its only caller) and calls the node's
//! function with the node, `mov rcx, rbx; call [rbx]` at +0x221c297. A
//! node: +0 the function, +8 the count of predecessors not yet done (a
//! word), +0xA the count of its successors, +0xB its queue, +0x10 the
//! successors. The function returns in `al` whether the job is done; done,
//! the loop counts each successor down and queues those that reach zero,
//! waking idle workers (+0x4da4200); not done, the node goes back on its queue.
//!
//! With a trace asked for, those five bytes become a call to a stub of ours
//! that runs the job through [`run_job`]: the job's time, its function and
//! its node.

use crate::trace::{self, Kind};

/// The call site's offset in the image and its bytes, the nine before it
/// checked too (the loads of the node's +0xD and +0xB).
const SITE: usize = 0x221c297;
const BEFORE: [u8; 9] = [0x0f, 0xb6, 0x6b, 0x0d, 0x44, 0x0f, 0xb6, 0x6b, 0x0b];
const CALL: [u8; 5] = [0x48, 0x89, 0xd9, 0xff, 0x13];

/// Places the hook when a trace is asked for; logs and leaves the title as
/// it is when its bytes are not the ones this was read from.
pub fn install(base: usize) {
    if !trace::requested() {
        return;
    }
    let at = base + SITE;
    // SAFETY: the image is mapped; 14 bytes of its code.
    let here = unsafe { std::slice::from_raw_parts((at - BEFORE.len()) as *const u8, BEFORE.len() + CALL.len()) };
    if here[..BEFORE.len()] != BEFORE || here[BEFORE.len()..] != CALL {
        tracing::warn!("gellhorn: the job workers' call is not where it was read; jobs are not traced");
        return;
    }
    // mov rcx, rbx; mov rax, run_job; jmp rax
    let mut stub = vec![0x48, 0x89, 0xd9, 0x48, 0xb8];
    stub.extend_from_slice(&(run_job as *const () as usize as u64).to_le_bytes());
    stub.extend_from_slice(&[0xff, 0xe0]);
    // SAFETY: whole instructions no branch enters but at the first (the
    // loop's code read above); the stub leaves the registers as the call
    // would; the title does not run yet.
    match unsafe { larp_loader::call_stub(at, &CALL, &stub) } {
        Ok(()) => tracing::info!("gellhorn: the title's jobs are traced"),
        Err(e) => tracing::warn!("gellhorn: jobs are not traced: {e}"),
    }
}

type JobFn = unsafe extern "system" fn(*const u8) -> u64;

/// Runs one job as the workers' loop would, timed while the trace is on.
/// The whole of `rax` goes back; the loop reads `al`.
extern "system" fn run_job(node: *const u8) -> u64 {
    // SAFETY: the loop passes a live node whose first qword is its function.
    let function: JobFn = unsafe { std::mem::transmute::<usize, JobFn>(*(node as *const usize)) };
    let t0 = trace::stamp();
    // SAFETY: the call the loop makes.
    let done = unsafe { function(node) };
    if t0 != 0 {
        trace::record(Kind::Job, t0, trace::now(), function as usize as u64, node as u64, done & 0xff, 0);
    }
    done
}
