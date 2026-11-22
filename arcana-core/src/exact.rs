//! Exact speedups (D42 course B, D45): paths that compute the same values
//! as the code they replace, behind one switch.
//!
//! The switch is `ARCANA_EXACT`, read once per process: `off` (the default
//! while the candidate is evaluated) takes the old paths, `on` the new ones,
//! and `shadow` runs both on every query and panics on any difference. The old path in `shadow` runs with the
//! switch forced `off` on its thread ([`as_old`]), so nothing it calls,
//! however nested, reads the memo, the keyword shortcut or the new planner.
//!
//! The memo ([`with_memo`]) holds computed characteristics only while a
//! closure borrowing one `&GameState` runs. The borrow makes a write to that
//! state during the closure a compile error, so an entry can only be read
//! back from the state it was computed on, unchanged. The guard that closes
//! the memo is private and lives in `with_memo`'s own frame, so it can be
//! neither forgotten nor sent to another thread: the memo closes when the
//! closure returns or unwinds, on the thread that opened it. A query on any
//! other state, a clone made inside the scope included, bypasses it unless
//! a scope of its own is open on it. An
//! object partway through its own pipeline is never stored, so a recursive
//! query computes fresh, as before. The scope's drop clears the memo, so a
//! panic contained by a host's `catch_unwind` leaves none behind.

use std::cell::{Cell, RefCell};
use crate::collections::HashMap;
use std::sync::OnceLock;

use crate::objects::{Characteristics, ObjectId};
use crate::state::GameState;

/// Which paths run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The code as it was at `a2.3-engine`.
    Off,
    /// Both paths, compared; a difference panics.
    Shadow,
    /// The new paths alone.
    On,
}

static PROCESS_MODE: OnceLock<Mode> = OnceLock::new();

thread_local! {
    static FORCED: Cell<Option<Mode>> = const { Cell::new(None) };
    static MEMO: RefCell<Memo> = RefCell::new(Memo::default());
    static COUNTS: Cell<Counts> = const { Cell::new(Counts::ZERO) };
}

/// The mode in force on this thread.
pub fn mode() -> Mode {
    if let Some(m) = FORCED.with(|f| f.get()) { return m; }
    *PROCESS_MODE.get_or_init(|| match std::env::var("ARCANA_EXACT").as_deref() {
        Err(_) | Ok("off") => Mode::Off,
        Ok("on") => Mode::On,
        Ok("shadow") => Mode::Shadow,
        Ok(other) => panic!("ARCANA_EXACT={other}: expected off, shadow or on"),
    })
}

/// Restores the previous forced mode on drop, unwinding included.
struct Forced(Option<Mode>);
impl Drop for Forced {
    fn drop(&mut self) { FORCED.with(|f| f.set(self.0)); }
}

/// Run `f` with the mode forced to `m` on this thread.
pub fn with_mode<T>(m: Mode, f: impl FnOnce() -> T) -> T {
    let _restore = Forced(FORCED.with(|c| c.replace(Some(m))));
    f()
}

/// Run `f` on the old paths alone: what `shadow` compares against.
pub fn as_old<T>(f: impl FnOnce() -> T) -> T {
    with_mode(Mode::Off, f)
}

/// In `shadow`, run `old` on the old paths and panic unless its `Debug`
/// form equals `new`'s; in the other modes, `new`'s value. `what` names the
/// check. `Debug` is the comparison because the engine's types do not all
/// derive `PartialEq`, and it covers every field.
pub fn check<T: std::fmt::Debug>(what: &str, new: T, old: impl FnOnce() -> T) -> T {
    if mode() == Mode::Shadow {
        let o = as_old(old);
        let (n, o) = (format!("{new:?}"), format!("{o:?}"));
        if n != o {
            panic!("ARCANA_EXACT=shadow: {what} differs\n new: {n}\n old: {o}");
        }
        count(|c| c.shadow_checks += 1);
    }
    new
}

/// Work counts on this thread, for tests that must fail when a speedup is
/// reverted even though every value agrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Layer pipelines run to the end (memo misses and unscoped queries).
    pub pipelines: u64,
    /// Answers served from the memo.
    pub memo_hits: u64,
    /// Keyword queries answered from printed keywords.
    pub keyword_shortcuts: u64,
    /// Sources visited by trigger collection, per event.
    pub source_visits: u64,
    /// Tap-planner walks.
    pub planner_walks: u64,
    /// Comparisons made in `shadow`.
    pub shadow_checks: u64,
}

impl Counts {
    const ZERO: Counts = Counts {
        pipelines: 0, memo_hits: 0, keyword_shortcuts: 0,
        source_visits: 0, planner_walks: 0, shadow_checks: 0,
    };
}

/// This thread's counts since the last [`reset_counts`].
pub fn counts() -> Counts { COUNTS.with(|c| c.get()) }

/// Zero this thread's counts.
pub fn reset_counts() { COUNTS.with(|c| c.set(Counts::ZERO)); }

/// Add to this thread's counts.
pub fn count(f: impl FnOnce(&mut Counts)) {
    COUNTS.with(|c| { let mut v = c.get(); f(&mut v); c.set(v); });
}

/// One open scope's memo: the state it borrows, how many guards serve it,
/// the entries, and the objects whose pipeline is running, outermost first.
struct Frame {
    owner: usize,
    depth: u32,
    map: HashMap<ObjectId, Characteristics>,
    running: Vec<ObjectId>,
}

/// The open frames on this thread, one per state a live scope borrows.
#[derive(Default)]
struct Memo {
    frames: Vec<Frame>,
}

impl Memo {
    fn frame(&mut self, state: &GameState) -> Option<&mut Frame> {
        let a = addr(state);
        self.frames.iter_mut().find(|f| f.owner == a)
    }
}

fn addr(state: &GameState) -> usize { state as *const GameState as usize }

/// Run `f` on `state` with a memo of computed characteristics for `state`
/// open until `f` returns or unwinds. Inside one already serving `state` it
/// nests; a memo on another state is separate. In `off` it is `f(state)`.
///
/// Every open memo's state is borrowed by a running call of this function,
/// so no two open frames share an address, and no state a frame serves can
/// change or move while it is open.
///
/// The guard is private: a caller cannot hold, forget or move it.
///
/// ```compile_fail
/// let state = arcana_core::state::GameState::new(2, 0);
/// let guard = arcana_core::exact::MemoScope::open(&state);
/// std::mem::forget(guard);
/// ```
///
/// ```
/// let state = arcana_core::state::GameState::new(2, 0);
/// let n = arcana_core::exact::with_memo(&state, |s| s.num_players());
/// assert_eq!(n, 2);
/// ```
pub fn with_memo<T>(state: &GameState, f: impl FnOnce(&GameState) -> T) -> T {
    let _guard = MemoScope::open(state);
    f(state)
}

/// The guard [`with_memo`] holds: opens a frame, or nests in one, and closes
/// it on drop.
struct MemoScope<'a> {
    _state: std::marker::PhantomData<&'a GameState>,
    owner: Option<usize>,
}

impl<'a> MemoScope<'a> {
    fn open(state: &'a GameState) -> MemoScope<'a> {
        if mode() == Mode::Off {
            return MemoScope { _state: std::marker::PhantomData, owner: None };
        }
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            match m.frame(state) {
                Some(f) => f.depth += 1,
                None => m.frames.push(Frame {
                    owner: addr(state), depth: 1, map: HashMap::default(), running: Vec::new(),
                }),
            }
        });
        MemoScope { _state: std::marker::PhantomData, owner: Some(addr(state)) }
    }
}

impl Drop for MemoScope<'_> {
    fn drop(&mut self) {
        let Some(owner) = self.owner else { return };
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            let Some(i) = m.frames.iter().position(|f| f.owner == owner) else { return };
            m.frames[i].depth -= 1;
            if m.frames[i].depth == 0 {
                m.frames.remove(i);
            }
        });
    }
}

/// The memo's entry for `id` on `state`, if a scope serves `state`.
pub(crate) fn memo_get(state: &GameState, id: ObjectId) -> Option<Characteristics> {
    if mode() == Mode::Off { return None; }
    MEMO.with(|m| {
        let mut m = m.borrow_mut();
        m.frame(state)?.map.get(&id).cloned()
    })
}

/// Note that `id`'s pipeline starts on `state`; returns whether a scope
/// serves `state` and so whether [`memo_end`] must follow.
pub(crate) fn memo_begin(state: &GameState, id: ObjectId) -> bool {
    if mode() == Mode::Off { return false; }
    MEMO.with(|m| {
        let mut m = m.borrow_mut();
        let Some(f) = m.frame(state) else { return false };
        f.running.push(id);
        true
    })
}

/// Close what [`memo_begin`] noted, and store `chars` unless `id` is still
/// running further out (a recursive query).
pub(crate) fn memo_end(state: &GameState, id: ObjectId, chars: Option<&Characteristics>) {
    MEMO.with(|m| {
        let mut m = m.borrow_mut();
        let Some(f) = m.frame(state) else { return };
        let popped = f.running.pop();
        debug_assert_eq!(popped, Some(id));
        if f.running.contains(&id) { return; }
        if let Some(c) = chars { f.map.insert(id, c.clone()); }
    })
}

/// Frames open on this thread (tests).
pub fn open_frames() -> usize { MEMO.with(|m| m.borrow().frames.len()) }
