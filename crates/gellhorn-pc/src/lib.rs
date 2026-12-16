//! Port Gellhorn's PC layer over larp: what a native PC version of the
//! title would have, kept apart from larp's own code and wired in through
//! larp's hook points.
//!
//! Phase 0, the instruments: a trace of the title's waits, signals, jobs,
//! frame events and presents and of larp's own waits ([`trace`], [`jobs`],
//! [`locks`]) and a sampler of the process's threads on the same time line
//! ([`sampler`]), for a window set by `GELLHORN_TRACE=<start s>,<seconds>`;
//! `gellhorn-map` reads both and gives the frame's critical path on the
//! processor and what lies on it.

pub mod jobs;
#[cfg(feature = "memsites")]
pub mod memsites;
pub mod locks;
pub mod sampler;
pub mod trace;

/// Starts the instruments a run asks for; `base` and `size` are the title
/// image's. Call once, before the title runs.
pub fn start(base: usize, size: usize) {
    trace::set_image(base, size);
    jobs::install(base);
    locks::install();
    trace::start();
    sampler::start();
    #[cfg(feature = "memsites")]
    memsites::start();
}
