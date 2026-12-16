//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Upstream's flags default to ON (`<FLAG>=0` or `<FLAG>=off` disables them
//! for A/B testing without rebuilding). The `LARP_OPT_*` flags of PR #424
//! ("wave 2", kirksw) are OFF in this build until set (`<FLAG>=1`), so that
//! a run measures them against the same evening's plain build.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

#[inline]
pub(crate) fn env_bool_opt_in(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = std::env::var(var).is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true")
        });
        tracing::info!(on, "perf: {label} ({var}, opt-in)");
        on
    })
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

/// `LARP_STREAM_PRESSURE=0`: the streaming pressure (`crate::cardmem`
/// `pressure_tick`) is never stepped, so streamed textures drop only by the
/// player's texture detail, as before it.
#[inline]
pub(crate) fn stream_pressure() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_STREAM_PRESSURE", "streaming pressure (far textures thinned while the pool refuses)")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

/// `LARP_UPLOADS_ON_GRAPHICS=1` (off unless set): the uploads ahead of a
/// submission that go to the copy queue (`Host::copy_send`) go to the
/// graphics queue instead, so that no host queue waits for the copy queue
/// and the copy queue waits for no tile mappings.
#[inline]
pub(crate) fn uploads_on_graphics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("LARP_UPLOADS_ON_GRAPHICS").is_some_and(|v| v != "0" && !v.eq_ignore_ascii_case("off"));
        tracing::info!(on, "perf: uploads on the graphics queue (LARP_UPLOADS_ON_GRAPHICS)");
        on
    })
}

/// `LARP_HEAP_DEDUP=1` (off unless set): fed-heap ranges of 1 MiB or more
/// go up as their 4 KiB pages changed since they last went up
/// (`crate::heapfeed`).
#[inline]
pub(crate) fn heap_dedup() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_HEAP_DEDUP", "fed heap: large ranges send only changed 4 KiB pages")
}

/// `LARP_COPY_RUNS_ORDERED=1` (off unless set): a batch of 16 copies or
/// more whose destinations are each written in ascending, disjoint spans
/// skips the copy planner's sort (`crate::host`, PR #1066).
#[inline]
pub(crate) fn copy_runs_ordered() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(&ON, "LARP_COPY_RUNS_ORDERED", "copy planner: ordered disjoint batches skip the sort")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_FENCE_WAIT", "title fence wait")
}

#[cfg(test)]
mod tests {
    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}

/// Generation counter for live-toggled flags (constant `0` for env-var flags).
#[inline]
pub(crate) fn toggle_gen() -> u64 {
    0
}

/// Opt-in (`LARP_OPT_ASYNC_WORLD_PSOS=1`, default OFF): skips blocking
/// `wait_for()` for newly-seen non-lasting graphics PSOs during steady 3D
/// world rendering (`>= 120` consecutive frames with `>= 500` draws). Trades
/// brief missing first draws / momentary pop-in while background workers
/// compile for much lower worst-frame hitches; lasting/compute/LUT pipelines
/// still wait synchronously.
#[inline]
pub(crate) fn opt_async_world_psos() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_ASYNC_WORLD_PSOS",
        "async non-lasting graphics PSOs in steady open world",
    )
}

#[inline]
pub(crate) fn opt_async_copy() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_ASYNC_COPY",
        "async larp-copy worker + upload coalescing",
    )
}

#[inline]
pub(crate) fn opt_fast_bind() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_FAST_BIND",
        "heap_buffers cache + stand/stage_lists + dirty-root fast bind",
    )
}

#[inline]
pub(crate) fn opt_async_reset() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_ASYNC_RESET",
        "non-settling coalescing peek + async allocator reset + COM reaper",
    )
}

#[inline]
pub(crate) fn opt_tex_pool() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_TEX_POOL",
        "normal-priority reaper + texevents 32 MiB arena pool + lock fixes",
    )
}

#[inline]
pub(crate) fn opt_fast_stand() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_FAST_STAND",
        "4B TableScratch bump + memcmp stand + single-read decode + Memo::find_ref",
    )
}

#[inline]
pub(crate) fn opt_fast_views() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool_opt_in(
        &ON,
        "LARP_OPT_FAST_VIEWS",
        "lock-free note_buffer bitmap + mirror_written + fast ExecuteIndirect/copy",
    )
}
