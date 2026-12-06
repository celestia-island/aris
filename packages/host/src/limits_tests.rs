//! End-to-end execution bounds on the production startup path
//! (`start_app_from_manifest`): a guest that spins, a guest that grows its
//! memory, guests with two, three and four memories, a store with too many
//! instances or tables, a table that is too large, and a component that is
//! too big.
//! Tests that start a component go through `start_app_from_manifest`, the
//! one-call path the app binary drives. Three start none: the hand-built
//! engine refusal, which is the only way to reach it; the crate-root
//! re-export check, which builds no store; and the arithmetic on the bounds.

use crate::host::{HostDomState, start_app_from_manifest};
use crate::manifest::AppManifest;
use anyhow::Result;
use wasmtime::Store;
use wasmtime::component::TypedFunc;

/// A minimal component with no world imports. `spin` counts to four billion
/// and then returns — a bounded loop, so a missing fuel limit ends as a
/// returned value and a red assertion rather than a hung test. `grow`
/// grows the module's one memory by N pages and returns what `memory.grow`
/// returns: the old size in pages, or -1 when refused.
const GUEST_WAT: &str = r#"
(component
  (core module $m
    (memory 1)
    (func (export "spin") (local $i i64)
      (loop $l
        (local.set $i (i64.add (local.get $i) (i64.const 1)))
        (br_if $l (i64.lt_u (local.get $i) (i64.const 4000000000)))))
    (func (export "grow") (param $pages i32) (result i32)
      (memory.grow (local.get $pages))))
  (core instance $i (instantiate $m))
  (alias core export $i "spin" (core func $spin_cf))
  (alias core export $i "grow" (core func $grow_cf))
  (func (export "spin") (canon lift (core func $spin_cf)))
  (type $grow_ty (func (param "pages" u32) (result u32)))
  (func (export "grow") (type $grow_ty) (canon lift (core func $grow_cf)))
)
"#;

/// A component whose one empty core module is instantiated `count` times.
fn instances_wat(count: usize) -> String {
    let mut wat = String::from("(component (core module $m)\n");
    for i in 0..count {
        wat.push_str(&format!("  (core instance $i{i} (instantiate $m))\n"));
    }
    wat.push(')');
    wat
}

/// A component whose core module declares one table of `elements` funcrefs.
fn table_wat(elements: usize) -> String {
    format!(
        "(component (core module $m (table {elements} funcref)) (core instance $i (instantiate $m)))"
    )
}

/// The store holds at most the SSR path's number of core instances: one more
/// is refused, and exactly that many instantiates.
#[test]
fn a_store_cannot_hold_more_instances_than_the_ssr_path_allows() -> Result<()> {
    start("", instances_wat(crate::limits::MAX_INSTANCES).as_bytes())?;
    let err = start(
        "",
        instances_wat(crate::limits::MAX_INSTANCES + 1).as_bytes(),
    )
    .err()
    .expect("one instance over the limit must not instantiate");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("instance count"),
        "must be the instance limit: {msg}"
    );
    Ok(())
}

/// A core module may declare tables of its own, and a store holds at most
/// the SSR path's number of them: eight instantiate, nine are refused.
#[test]
fn a_store_cannot_hold_more_tables_than_the_ssr_path_allows() -> Result<()> {
    let tables = |n: usize| {
        let decls: String = (0..n).map(|_| "(table 1 funcref)".to_string()).collect();
        format!("(component (core module $m {decls}) (core instance $i (instantiate $m)))")
    };
    start("", tables(crate::limits::MAX_TABLES).as_bytes())?;
    let err = start("", tables(crate::limits::MAX_TABLES + 1).as_bytes())
        .err()
        .expect("one table over the limit must not instantiate");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("table count"),
        "must be the table-count limit: {msg}"
    );
    Ok(())
}

/// A table may hold at most the SSR path's number of elements; wasmtime
/// leaves this unbounded by default.
#[test]
fn a_table_cannot_exceed_the_element_limit() -> Result<()> {
    start("", table_wat(crate::limits::MAX_TABLE_ELEMENTS).as_bytes())?;
    let err = match start(
        "",
        table_wat(crate::limits::MAX_TABLE_ELEMENTS + 1).as_bytes(),
    ) {
        Ok(_) => panic!("a table over the limit instantiated: no bound refused it"),
        Err(e) => e,
    };
    let msg = format!("{err:#}").to_lowercase();
    // wasmtime's own words for the element bound, not any error that
    // happens to mention a table (the table-count refusal does).
    assert!(
        msg.contains("elements exceeds table limits"),
        "must be the table-element limit: {msg}"
    );
    Ok(())
}

/// A component whose core module declares one linear memory.
const ONE_MEMORY_WAT: &str = r#"
(component
  (core module $m (memory 1))
  (core instance $i (instantiate $m))
)
"#;

/// A component whose core module declares two linear memories.
const TWO_MEMORIES_WAT: &str = r#"
(component
  (core module $m (memory 1) (memory 1))
  (core instance $i (instantiate $m))
)
"#;

/// Start `wasm` under `limits_toml` (an `[limits]` table, or empty for the
/// defaults), on the same path `aris_app` takes.
fn start(
    limits_toml: &str,
    wasm: &[u8],
) -> Result<(Store<HostDomState>, wasmtime::component::Instance)> {
    let manifest = AppManifest::parse(&format!(
        "name = \"bounds\"\nversion = \"1\"\nentry = \"app.wasm\"\n{limits_toml}"
    ))
    .map_err(anyhow::Error::msg)?;
    let (store, instance, _linker) = start_app_from_manifest(wasm, &manifest, 320, 240)?;
    Ok((store, instance))
}

/// Grow the guest's memory by `pages`; unwrap the one-element result.
fn grow(
    store: &mut Store<HostDomState>,
    grow: &TypedFunc<(u32,), (u32,)>,
    pages: u32,
) -> Result<u32> {
    Ok(grow.call(store, (pages,))?.0)
}

#[test]
fn a_spinning_guest_is_stopped_by_fuel() -> Result<()> {
    let (mut store, instance) = start("", GUEST_WAT.as_bytes())?;
    let spin = instance.get_typed_func::<(), ()>(&mut store, "spin")?;
    let err = spin
        .call(&mut store, ())
        .expect_err("the default fuel must stop the loop");
    // wasmtime's own words for an exhausted budget, not merely any error
    // that happens to mention fuel.
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("all fuel consumed by webassembly"),
        "expected the out-of-fuel trap, got: {msg}"
    );
    assert_eq!(store.get_fuel()?, 0, "the store's fuel is spent");
    Ok(())
}

/// The largest budget a manifest may ask for is the one the store gets:
/// a clamp on the way to the store would show here, where the parse-side
/// test cannot see it.
#[test]
fn the_store_receives_the_ceiling_budget_when_a_manifest_asks_for_it() -> Result<()> {
    let at_ceiling = format!("[limits]\nfuel = {}\n", crate::limits::MAX_FUEL);
    let (store, _instance) = start(&at_ceiling, GUEST_WAT.as_bytes())?;
    assert_eq!(store.get_fuel()?, crate::limits::MAX_FUEL);
    Ok(())
}

/// A manifest cannot turn fuel off: every manifest fuel value is a positive
/// integer, so the one-call path always configures the engine to consume
/// fuel and always gives the store a budget. Without that, an embedder's
/// `Limits { fuel: None }` would be indistinguishable from a manifest.
#[test]
fn the_one_call_path_always_has_a_fuel_budget() -> Result<()> {
    let (store, _instance) = start("", GUEST_WAT.as_bytes())?;
    assert_eq!(store.get_fuel()?, crate::limits::DEFAULT_FUEL);

    let (store, _instance) = start("[limits]\nfuel = 1\n", GUEST_WAT.as_bytes())?;
    assert_eq!(store.get_fuel()?, 1, "the smallest a manifest may ask for");
    Ok(())
}

/// The knob is honoured: the store starts with exactly the requested fuel,
/// and that — not the default — is the budget that stops the guest.
#[test]
fn the_store_starts_with_the_requested_fuel() -> Result<()> {
    let (mut store, instance) = start("[limits]\nfuel = 12345\n", GUEST_WAT.as_bytes())?;
    assert_eq!(store.get_fuel()?, 12345);
    let spin = instance.get_typed_func::<(), ()>(&mut store, "spin")?;
    let err = spin
        .call(&mut store, ())
        .expect_err("12345 fuel cannot finish the loop");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("all fuel consumed by webassembly"),
        "the requested budget must be the one that stops the guest: {msg}"
    );
    Ok(())
}

/// 128 KiB is two 64 KiB pages; the guest starts with one.
#[test]
fn memory_cannot_grow_past_the_limit() -> Result<()> {
    let (mut store, instance) = start(
        "[limits]\nmax_memory_bytes = 131072\n",
        GUEST_WAT.as_bytes(),
    )?;
    let f = instance.get_typed_func::<(u32,), (u32,)>(&mut store, "grow")?;
    assert_eq!(
        grow(&mut store, &f, 1)?,
        1,
        "a second page fits: old size in pages"
    );
    assert_eq!(
        grow(&mut store, &f, 1)?,
        u32::MAX,
        "a third page does not: memory.grow returns -1"
    );
    assert_eq!(grow(&mut store, &f, 0)?, 2, "the memory is still two pages");
    Ok(())
}

/// The other direction: a limit that allows the third page must not refuse
/// it — otherwise the test above would pass with a limiter that refuses
/// everything.
#[test]
fn memory_grows_up_to_the_limit() -> Result<()> {
    let (mut store, instance) = start(
        "[limits]\nmax_memory_bytes = 196608\n",
        GUEST_WAT.as_bytes(),
    )?;
    let f = instance.get_typed_func::<(u32,), (u32,)>(&mut store, "grow")?;
    assert_eq!(grow(&mut store, &f, 1)?, 1);
    assert_eq!(grow(&mut store, &f, 1)?, 2, "a third page fits");
    assert_eq!(grow(&mut store, &f, 1)?, u32::MAX, "a fourth does not");
    Ok(())
}

#[test]
fn a_second_memory_is_refused_when_only_one_is_allowed() -> Result<()> {
    // One memory instantiates under a limit of one, so the refusal below is
    // the second memory and not a malformed guest.
    start("[limits]\nmax_memories = 1\n", ONE_MEMORY_WAT.as_bytes())?;
    let err = start("[limits]\nmax_memories = 1\n", TWO_MEMORIES_WAT.as_bytes())
        .err()
        .expect("two memories under a limit of one must not instantiate");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("memory count too high at 2"),
        "must refuse the second memory specifically: {msg}"
    );
    Ok(())
}

/// A component whose core module declares three linear memories.
const THREE_MEMORIES_WAT: &str = r#"
(component
  (core module $m (memory 1) (memory 1) (memory 1))
  (core instance $i (instantiate $m))
)
"#;

/// A component whose core module declares four linear memories.
const FOUR_MEMORIES_WAT: &str = r#"
(component
  (core module $m (memory 1) (memory 1) (memory 1) (memory 1))
  (core instance $i (instantiate $m))
)
"#;

/// The knob itself, at values that are neither the default nor the
/// ceiling: three memories instantiate under a limit of three and are
/// refused under a limit of two; and the ceiling really admits four, so a
/// ceiling that had sunk back to the default would refuse them here.
#[test]
fn the_memory_count_knob_discriminates_away_from_its_default() -> Result<()> {
    let at_ceiling = format!("[limits]\nmax_memories = {}\n", crate::limits::MAX_MEMORIES);
    start(at_ceiling.as_str(), FOUR_MEMORIES_WAT.as_bytes())?;
    start(
        "[limits]\nmax_memories = 3\n",
        THREE_MEMORIES_WAT.as_bytes(),
    )?;
    let err = start(
        "[limits]\nmax_memories = 2\n",
        THREE_MEMORIES_WAT.as_bytes(),
    )
    .err()
    .expect("three memories under a limit of two must not instantiate");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains("memory count"),
        "must be the memory-count limit: {msg}"
    );
    Ok(())
}

/// The size gate is inclusive at the limit: a component of exactly
/// `max_component_bytes` bytes is admitted by the check and one byte more is
/// refused. Both payloads are junk, so the verdict is the size gate and not
/// compilation.
#[test]
fn the_size_gate_admits_exactly_the_limit_and_refuses_one_more() -> Result<()> {
    let limit = 512usize;
    let table = format!("[limits]\nmax_component_bytes = {limit}\n");
    // At the limit: the check passes, so compilation is what refuses it.
    let at = start(&table, &vec![0xFF; limit]).err();
    if let Some(e) = &at {
        let msg = format!("{e:#}");
        assert!(
            !msg.contains("max_component_bytes"),
            "the size gate must admit exactly {limit} bytes: {msg}"
        );
    }
    // One byte over: the size gate refuses it, naming the limit.
    let over = start(&table, &vec![0xFF; limit + 1])
        .err()
        .expect("one byte over the limit must be refused");
    let msg = format!("{over:#}");
    assert!(
        msg.contains(&format!("{} bytes", limit + 1)) && msg.contains("max_component_bytes"),
        "the size gate must refuse {} bytes: {msg}",
        limit + 1
    );
    Ok(())
}

/// A guest that uses the real hostcalls on every interface that exposes
/// them: through `platform-helpers`, `timeouts(n)` calls `set-timeout(7, 0)`
/// n times, `intervals(n)` calls `set-interval(5, 4)` n times and `frames(n)`
/// calls `request-animation-frame(9)` n times; `clear-first` calls
/// `clear-timeout(1)`. Through `animation-frame-provider`, `window-frames(n)`
/// calls `request-animation-frame(11)` n times; through
/// `window-or-worker-global-scope`, `window-intervals(n)` calls
/// `set-interval(13, some(4), [])` n times. The donor module supplies the
/// memory and allocator that interface's string list needs.
const PENDING_WORK_WAT: &str = r#"
(component
  (type $st (func (param "callback-id" u64) (param "ms" s32) (result s32)))
  (type $ct (func (param "id" s32)))
  (type $raf (func (param "callback-id" u64) (result u32)))
  (type $raf_w (func (param "self" u64) (param "callback" u64) (result u32)))
  (type $si_w (func (param "self" u64) (param "handler" u64) (param "timeout" (option s32)) (param "arguments" (list string)) (result s32)))
  (import "tairitsu-browser:full/platform-helpers@0.2.0" (instance $ph
    (export "set-timeout" (func (type $st)))
    (export "set-interval" (func (type $st)))
    (export "clear-timeout" (func (type $ct)))
    (export "request-animation-frame" (func (type $raf)))
  ))
  (import "tairitsu-browser:full/animation-frame-provider@0.2.0" (instance $afp
    (export "request-animation-frame" (func (type $raf_w)))
  ))
  (import "tairitsu-browser:full/window-or-worker-global-scope@0.2.0" (instance $win
    (export "set-interval" (func (type $si_w)))
  ))
  (alias export $ph "set-timeout" (func $set_timeout_import))
  (alias export $ph "set-interval" (func $set_interval_import))
  (alias export $ph "clear-timeout" (func $clear_timeout_import))
  (alias export $ph "request-animation-frame" (func $raf_import))
  (alias export $afp "request-animation-frame" (func $raf_w_import))
  (alias export $win "set-interval" (func $set_interval_w_import))
  (core module $donor
    (memory (export "memory") 1)
    (global $bump (mut i32) (i32.const 1024))
    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
      (local $p i32)
      (local.set $p (global.get $bump))
      (global.set $bump (i32.add (global.get $bump) (local.get 3)))
      (local.get $p)))
  (core instance $d (instantiate $donor))
  (alias core export $d "memory" (core memory $mem))
  (alias core export $d "cabi_realloc" (core func $realloc))
  (core func $set_timeout (canon lower (func $set_timeout_import)))
  (core func $set_interval (canon lower (func $set_interval_import)))
  (core func $clear_timeout (canon lower (func $clear_timeout_import)))
  (core func $raf (canon lower (func $raf_import)))
  (core func $raf_w (canon lower (func $raf_w_import)))
  (core func $set_interval_w (canon lower (func $set_interval_w_import) (memory $mem) (realloc (core func $realloc))))
  (core module $m
    (type $st (func (param i64 i32) (result i32)))
    (type $ct (func (param i32)))
    (type $raf (func (param i64) (result i32)))
    (type $raf_w (func (param i64 i64) (result i32)))
    (type $si_w (func (param i64 i64 i32 i32 i32 i32) (result i32)))
    (import "ph" "set-timeout" (func $set_timeout (type $st)))
    (import "ph" "set-interval" (func $set_interval (type $st)))
    (import "ph" "clear-timeout" (func $clear_timeout (type $ct)))
    (import "ph" "raf" (func $raf (type $raf)))
    (import "afp" "raf" (func $raf_w (type $raf_w)))
    (import "win" "set-interval" (func $set_interval_w (type $si_w)))
    (func $timeouts (param $n i32) (local $i i32)
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (drop (call $set_timeout (i64.const 7) (i32.const 0)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l))))
    (func $frames (param $n i32) (local $i i32)
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (drop (call $raf (i64.const 9)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l))))
    (func $intervals (param $n i32) (local $i i32)
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (drop (call $set_interval (i64.const 5) (i32.const 4)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l))))
    (func $window_frames (param $n i32) (local $i i32)
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (drop (call $raf_w (i64.const 0) (i64.const 11)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l))))
    (func $window_intervals (param $n i32) (local $i i32)
      (block $done (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (drop (call $set_interval_w (i64.const 0) (i64.const 13) (i32.const 1) (i32.const 4) (i32.const 16) (i32.const 0)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l))))
    (func $clear_first (call $clear_timeout (i32.const 1)))
    (export "timeouts" (func $timeouts))
    (export "frames" (func $frames))
    (export "intervals" (func $intervals))
    (export "window-frames" (func $window_frames))
    (export "window-intervals" (func $window_intervals))
    (export "clear-first" (func $clear_first))
  )
  (core instance $i (instantiate $m
    (with "ph" (instance
      (export "set-timeout" (func $set_timeout))
      (export "set-interval" (func $set_interval))
      (export "clear-timeout" (func $clear_timeout))
      (export "raf" (func $raf))))
    (with "afp" (instance (export "raf" (func $raf_w))))
    (with "win" (instance (export "set-interval" (func $set_interval_w))))))
  (alias core export $i "timeouts" (core func $timeouts_cf))
  (alias core export $i "frames" (core func $frames_cf))
  (alias core export $i "intervals" (core func $intervals_cf))
  (alias core export $i "window-frames" (core func $window_frames_cf))
  (alias core export $i "window-intervals" (core func $window_intervals_cf))
  (alias core export $i "clear-first" (core func $clear_first_cf))
  (type $n (func (param "n" u32)))
  (func (export "timeouts") (type $n) (canon lift (core func $timeouts_cf)))
  (func (export "frames") (type $n) (canon lift (core func $frames_cf)))
  (func (export "intervals") (type $n) (canon lift (core func $intervals_cf)))
  (func (export "window-frames") (type $n) (canon lift (core func $window_frames_cf)))
  (func (export "window-intervals") (type $n) (canon lift (core func $window_intervals_cf)))
  (func (export "clear-first") (canon lift (core func $clear_first_cf)))
)"#;

/// Call one of the guest's `(n: u32)` exports.
fn call_n(
    store: &mut Store<HostDomState>,
    instance: &wasmtime::component::Instance,
    name: &str,
    n: u32,
) -> wasmtime::Result<()> {
    instance
        .get_typed_func::<(u32,), ()>(&mut *store, name)?
        .call(store, (n,))
}

/// A guest's timers are held up to the bound and the next `set-timeout`
/// traps naming it (`MUT:timers-unbounded`: the bound check dropped from
/// `schedule_timer`; `MUT:timers-no-trap`: the refusal made to return 0).
#[test]
fn a_store_holds_at_most_the_bound_of_pending_timers() -> Result<()> {
    use crate::limits::MAX_PENDING_TIMERS;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(&mut store, &instance, "timeouts", MAX_PENDING_TIMERS as u32)?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS);

    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    let err = call_n(
        &mut store,
        &instance,
        "timeouts",
        (MAX_PENDING_TIMERS + 1) as u32,
    )
    .expect_err("one timer over the bound must trap");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains(&format!(
            "too many pending timers (limit {MAX_PENDING_TIMERS})"
        )),
        "the trap must name what is full and how many it holds: {msg}"
    );
    assert_eq!(
        store.data().timers.len(),
        MAX_PENDING_TIMERS,
        "the store keeps exactly the bound across the trap"
    );
    Ok(())
}

/// A guest's animation frames are held up to the bound and the next
/// `request-animation-frame` traps naming it (`MUT:frames-unbounded`).
#[test]
fn a_store_holds_at_most_the_bound_of_pending_frames() -> Result<()> {
    use crate::limits::MAX_PENDING_FRAMES;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(&mut store, &instance, "frames", MAX_PENDING_FRAMES as u32)?;
    assert_eq!(store.data().frames.len(), MAX_PENDING_FRAMES);
    // Each frame carries its own id, so `cancel-animation-frame` cannot
    // take the wrong one (`MUT:frame-id-collide`).
    let ids: std::collections::HashSet<u32> = store.data().frames.iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), MAX_PENDING_FRAMES, "frame ids must not collide");

    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    let err = call_n(
        &mut store,
        &instance,
        "frames",
        (MAX_PENDING_FRAMES + 1) as u32,
    )
    .expect_err("one frame over the bound must trap");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains(&format!(
            "too many pending animation frames (limit {MAX_PENDING_FRAMES})"
        )),
        "the trap must name what is full and how many it holds: {msg}"
    );
    assert_eq!(
        store.data().frames.len(),
        MAX_PENDING_FRAMES,
        "the store keeps exactly the bound across the trap"
    );
    Ok(())
}

/// Clearing a timer frees its slot for the next request (`MUT:clear-noop`:
/// `clear-timeout` made to leave the queue alone).
#[test]
fn clearing_a_timer_frees_its_slot() -> Result<()> {
    use crate::limits::MAX_PENDING_TIMERS;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(&mut store, &instance, "timeouts", MAX_PENDING_TIMERS as u32)?;
    instance
        .get_typed_func::<(), ()>(&mut store, "clear-first")?
        .call(&mut store, ())?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS - 1);
    call_n(&mut store, &instance, "timeouts", 1)?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS);
    Ok(())
}

/// An interval that fires takes its own slot back: the pump takes it out
/// before the callback and puts it back after rescheduling, so a full store
/// is not overflowed by rescheduling (`MUT:reschedule-extra`: the pump made
/// to copy the timer instead of taking it out).
#[test]
fn a_firing_interval_keeps_its_own_slot_in_a_full_store() -> Result<()> {
    use crate::limits::MAX_PENDING_TIMERS;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(&mut store, &instance, "intervals", 1)?;
    call_n(
        &mut store,
        &instance,
        "timeouts",
        (MAX_PENDING_TIMERS - 1) as u32,
    )?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS);
    std::thread::sleep(std::time::Duration::from_millis(10));
    // The guest exports no `timer-callbacks`, so the pump stops at the
    // callback call; the reschedule has happened by then.
    let _ = crate::host::pump_timers(&mut store, &instance);
    assert_eq!(
        store.data().timers.len(),
        MAX_PENDING_TIMERS,
        "a rescheduled interval takes its own slot back, never a new one"
    );
    Ok(())
}

/// An event reaches at most the bound's listeners; the rest are not queued
/// and the count comes back to the caller (`MUT:queue-silent`: the queue
/// made to take every listener).
#[test]
fn an_event_queues_at_most_the_bound_and_reports_the_rest() -> Result<()> {
    use crate::host::Listener;
    use crate::limits::MAX_QUEUED_EVENTS;
    let (mut store, _instance) = start("", GUEST_WAT.as_bytes())?;
    let target = 5u64;
    let listener = |id: u64| Listener {
        id,
        target,
        event_type: "click".to_owned(),
        capture: false,
    };
    for id in 0..MAX_QUEUED_EVENTS as u64 {
        store.data_mut().listeners.insert(id, listener(id));
    }
    assert_eq!(store.data_mut().enqueue_event(target, "click", 0.0, 0.0), 0);
    assert_eq!(store.data().queue.len(), MAX_QUEUED_EVENTS);

    store.data_mut().queue.clear();
    let extra = MAX_QUEUED_EVENTS as u64;
    store.data_mut().listeners.insert(extra, listener(extra));
    assert_eq!(
        store.data_mut().enqueue_event(target, "click", 0.0, 0.0),
        1,
        "the listener past the bound is reported, not dropped in silence"
    );
    assert_eq!(store.data().queue.len(), MAX_QUEUED_EVENTS);
    Ok(())
}

/// `set-interval` is refused like `set-timeout`: intervals fill the store
/// to the bound and the next one traps (`MUT:set-interval-no-trap`: the
/// generated `set-interval` body made to return 0 on refusal).
#[test]
fn an_interval_request_traps_past_the_bound() -> Result<()> {
    use crate::limits::MAX_PENDING_TIMERS;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(
        &mut store,
        &instance,
        "intervals",
        MAX_PENDING_TIMERS as u32,
    )?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS);
    assert!(
        store.data().timers.iter().all(|t| t.every.is_some()),
        "every entry came from set-interval"
    );

    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    let err = call_n(
        &mut store,
        &instance,
        "intervals",
        (MAX_PENDING_TIMERS + 1) as u32,
    )
    .expect_err("one interval over the bound must trap");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains(&format!(
            "too many pending timers (limit {MAX_PENDING_TIMERS})"
        )),
        "the trap must name what is full and how many it holds: {msg}"
    );
    Ok(())
}

/// The same function on its other interface: `request-animation-frame`
/// through `animation-frame-provider` fills the store to the bound and the
/// next one traps (`MUT:afp-raf-no-trap`: that generated body made to
/// return 0 on refusal).
#[test]
fn a_frames_request_through_the_window_interface_traps_past_the_bound() -> Result<()> {
    use crate::limits::MAX_PENDING_FRAMES;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(
        &mut store,
        &instance,
        "window-frames",
        MAX_PENDING_FRAMES as u32,
    )?;
    assert_eq!(store.data().frames.len(), MAX_PENDING_FRAMES);

    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    let err = call_n(
        &mut store,
        &instance,
        "window-frames",
        (MAX_PENDING_FRAMES + 1) as u32,
    )
    .expect_err("one frame over the bound must trap");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains(&format!(
            "too many pending animation frames (limit {MAX_PENDING_FRAMES})"
        )),
        "the trap must name what is full and how many it holds: {msg}"
    );
    Ok(())
}

/// And `set-interval` through `window-or-worker-global-scope`, the seam
/// whose string-list argument needs a guest memory: it fills the store and
/// the next one traps (`MUT:window-interval-no-trap`).
#[test]
fn an_interval_request_through_the_window_interface_traps_past_the_bound() -> Result<()> {
    use crate::limits::MAX_PENDING_TIMERS;
    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    call_n(
        &mut store,
        &instance,
        "window-intervals",
        MAX_PENDING_TIMERS as u32,
    )?;
    assert_eq!(store.data().timers.len(), MAX_PENDING_TIMERS);

    let (mut store, instance) = start("", PENDING_WORK_WAT.as_bytes())?;
    let err = call_n(
        &mut store,
        &instance,
        "window-intervals",
        (MAX_PENDING_TIMERS + 1) as u32,
    )
    .expect_err("one interval over the bound must trap");
    let msg = format!("{err:#}").to_lowercase();
    assert!(
        msg.contains(&format!(
            "too many pending timers (limit {MAX_PENDING_TIMERS})"
        )),
        "the trap must name what is full and how many it holds: {msg}"
    );
    Ok(())
}

/// The three pending-work bounds, spelled out, and what their entries cost
/// by struct size — at most 2% of the default memory bound (`MUT:bound-value`:
/// a bound moved).
#[test]
fn the_pending_work_bounds_are_pinned_and_small_against_the_memory_bound() {
    use crate::host::{HostFrame, HostTimer, QueuedEvent};
    use crate::limits::{
        DEFAULT_MAX_MEMORY_BYTES, MAX_PENDING_FRAMES, MAX_PENDING_TIMERS, MAX_QUEUED_EVENTS,
    };
    assert_eq!(MAX_PENDING_TIMERS, 10_000);
    assert_eq!(MAX_PENDING_FRAMES, 1_000);
    assert_eq!(MAX_QUEUED_EVENTS, 10_000);
    // The structs' own bytes; an event's type string adds its length on top.
    let bytes = std::mem::size_of::<HostTimer>() * MAX_PENDING_TIMERS
        + std::mem::size_of::<HostFrame>() * MAX_PENDING_FRAMES
        + std::mem::size_of::<QueuedEvent>() * MAX_QUEUED_EVENTS;
    assert!(
        bytes * 50 <= DEFAULT_MAX_MEMORY_BYTES,
        "{bytes} bytes of pending work is more than 2% of the default memory bound"
    );
}

/// The size check runs before compilation: two hundred bytes that are not a
/// component at all are refused as too big, not as unparseable. A check
/// moved after `Component::new` would surface a decode error instead.
#[test]
fn an_oversized_non_component_is_refused_as_too_big() -> Result<()> {
    let err = start("[limits]\nmax_component_bytes = 64\n", &[0xFF; 200])
        .err()
        .expect("two hundred bytes under a limit of sixty-four");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("200 bytes") && msg.contains("max_component_bytes"),
        "the size verdict must come before compilation: {msg}"
    );
    Ok(())
}

#[test]
fn an_oversized_component_is_refused_before_compilation() -> Result<()> {
    let err = start("[limits]\nmax_component_bytes = 64\n", GUEST_WAT.as_bytes())
        .err()
        .expect("the guest is larger than 64 bytes");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("64 bytes") && msg.contains("max_component_bytes"),
        "must name the limit and the knob: {msg}"
    );
    // And the default admits the same component.
    start("", GUEST_WAT.as_bytes())?;
    Ok(())
}

/// A trapped store keeps its host alive and its fuel spent; a fresh instance
/// on a fresh store gets a fresh budget.
#[test]
fn a_trapped_guest_leaves_the_host_able_to_start_another() -> Result<()> {
    let (mut first_store, first) = start("", GUEST_WAT.as_bytes())?;
    let spin = first.get_typed_func::<(), ()>(&mut first_store, "spin")?;
    assert!(spin.call(&mut first_store, ()).is_err());
    assert_eq!(first_store.get_fuel()?, 0);

    // `first_store` is still alive here.
    let (mut store, instance) = start("", GUEST_WAT.as_bytes())?;
    let f = instance.get_typed_func::<(u32,), (u32,)>(&mut store, "grow")?;
    assert_eq!(grow(&mut store, &f, 1)?, 1);
    let left = store.get_fuel()?;
    assert!(left > 0, "the new store has its own budget");
    assert!(
        left < crate::limits::DEFAULT_FUEL,
        "and has spent some of it"
    );
    Ok(())
}

/// The crate re-exports the wasmtime its public API speaks. This names the
/// store type through that re-export (`crate::wasmtime` is the path an
/// embedder writes as `aris_host::wasmtime`) and hands the very same store to the
/// API, so deleting the re-export fails to compile rather than passing
/// unnoticed: every file inside the crate also sees `wasmtime` directly,
/// which is why nothing else here would notice.
#[test]
fn the_re_exported_wasmtime_is_the_one_the_api_speaks() -> Result<()> {
    let (mut store, instance) = start("", GUEST_WAT.as_bytes())?;
    let same_store: &mut crate::wasmtime::Store<HostDomState> = &mut store;
    let f = instance.get_typed_func::<(u32,), (u32,)>(same_store, "grow")?;
    assert_eq!(grow(&mut store, &f, 0)?, 1);
    Ok(())
}

/// The bounded entry point is reachable from outside the crate: this names
/// `load_component` and `HostDomState` through the crate root, the way an
/// embedder does, so a visibility revert fails to compile here.
#[test]
fn the_bounded_entry_point_is_reachable_through_the_crate_root() -> Result<()> {
    let entry: fn(
        &wasmtime::Engine,
        &wasmtime::component::Linker<HostDomState>,
        &[u8],
        i32,
        i32,
        crate::Capabilities,
        crate::Limits,
    ) -> anyhow::Result<(
        wasmtime::Store<HostDomState>,
        wasmtime::component::Instance,
    )> = crate::load_component;
    let _ = entry;
    let _ = crate::host_dom;
    let _ = crate::host_dom_mut;
    Ok(())
}

/// A requested fuel limit is never silently dropped: on an engine that was
/// not configured to consume fuel, applying the bounds is an error that
/// names the number. The same bounds apply cleanly to an engine that was.
#[test]
fn a_fuel_limit_on_an_engine_without_fuel_is_refused() -> Result<()> {
    let limits = crate::limits::Limits::default();

    let bare = wasmtime::Engine::default();
    let host = HostDomState::new(320, 240, crate::host::Capabilities::core_only())?;
    let mut store = wasmtime::Store::new(&bare, host);
    let err = limits.apply_to(&mut store).expect_err("fuel was requested");
    let msg = format!("{err:#}");
    // The number and the start of the cause are the host's words; the tail
    // is wasmtime's own, so the host's sentence alone cannot satisfy this.
    assert!(
        msg.contains("a fuel limit of 100000000 was requested")
            && msg.contains("consume fuel")
            && msg.contains("fuel is not configured"),
        "must name the number and carry wasmtime's cause: {msg}"
    );

    let mut config = wasmtime::Config::new();
    config.wasm_component_model(true);
    config.consume_fuel(true);
    let fuelled = wasmtime::Engine::new(&config)?;
    let host = HostDomState::new(320, 240, crate::host::Capabilities::core_only())?;
    let mut store = wasmtime::Store::new(&fuelled, host);
    limits.apply_to(&mut store)?;
    assert_eq!(store.get_fuel()?, crate::limits::DEFAULT_FUEL);
    Ok(())
}
