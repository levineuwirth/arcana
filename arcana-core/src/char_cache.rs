// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Computed characteristics kept between queries while nothing they read
//! has changed (A6, design 2).
//!
//! The layer pipeline reads the effect list, the objects, the active
//! player, combat, and, through card-supplied functions, a few player
//! scalars (the 2026-12-04 audit). Each state carries a cache
//! ([`StateCache`]) of results, shared (`Arc`) rather than copied out, under
//! one key:
//!
//! - the object arena's lineage and version ([`crate::objects::ObjectArena`]):
//!   every write but a tap or untap counts the version up, and an arena
//!   made, cloned or deserialized takes a fresh lineage ([`tick`]), so an
//!   arena moved in from another state never matches a key;
//! - the effect list's version ([`crate::layers::EffectList`]), a fresh
//!   [`tick`] on every write;
//! - the arena's tap version, while a kind in the list can read tapped
//!   status (a filter's `tapped`, or a card-supplied function); the arena's
//!   narrow `tap` and `untap` count only that version up;
//! - the active player;
//! - while a card-supplied function is in the list: life totals, the turn
//!   number and where this turn's events start in the log (draws this turn
//!   are counted there; each draw also moves an object).
//!
//! While a kind that reads combat is in the list (a filter's
//! `combat_status`, an attacking condition, a card-supplied function) and
//! combat is under way, nothing is cached. A clone of the state starts with
//! an empty cache.
//!
//! A printed `*` applies off the battlefield too (CR 604.3), from the
//! card's definition and not from the list
//! ([`crate::layers::pt_cda_off_battlefield`]). The key covers what it
//! reads only as far as a listed kind reads the same, so a card whose `*`
//! reads more than the list does is computed on every query and never kept.
//!
//! `ARCANA_CHAR_CACHE`: unset or `on`, the cache serves; `off`, it is not
//! used; `verify`, it serves and every hit is recomputed and compared.
//!
//! # The card-function read rule
//!
//! A card-supplied function the pipeline calls (a `compute` fn of
//! [`crate::layers::ContinuousEffect::attached_pt_dynamic`],
//! [`crate::layers::ContinuousEffect::filtered_pump_dynamic`] or
//! [`crate::layers::ContinuousEffect::self_pt_cda`], a
//! [`crate::layers::ContinuousEffectKind::Custom`] fn, an
//! [`crate::targets::ObjectFilter`]'s `custom`) may read only what the key
//! covers while one is in the list:
//!
//! - the objects, in any zone, any field;
//! - the effect list, the active player and combat;
//! - players' life totals and the turn number;
//! - this turn's events (from `turn_event_log_start`), but only kinds
//!   that always come with a write to the objects: a draw
//!   ([`GameState::draw_one_card`] moves the card), a zone change.
//!
//! Anything else (phase or step, priority, the stack, storm count, poison
//! or energy counters, mana pools, other events) is outside the key: a
//! function that reads it is served stale results. The catalog audit of
//! 2026-12-08 found every current function inside the rule (108 compute
//! fns in 107 cards, 6 filter fns); a new one outside it needs a key change
//! here first.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::collections::HashMap;
use crate::objects::{Characteristics, ObjectId};
use crate::state::GameState;

// ---------------------------------------------------------------------------
// Fresh ids
// ---------------------------------------------------------------------------

const SLOT_SHIFT: u32 = 40;
const LOCAL_MASK: u64 = (1 << SLOT_SHIFT) - 1;

static NEXT_SLOT: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static TICK: Cell<u64> = const { Cell::new(0) };
}

/// A value no other call returns, on any thread (a thread's slot in the
/// high bits). Never zero.
pub(crate) fn tick() -> u64 {
    TICK.with(|t| {
        let mut v = t.get();
        if v & LOCAL_MASK == LOCAL_MASK || v == 0 {
            let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
            assert!(slot < 1 << (64 - SLOT_SHIFT), "char_cache: id slots exhausted");
            v = slot << SLOT_SHIFT;
        }
        v += 1;
        t.set(v);
        v
    })
}

// ---------------------------------------------------------------------------
// Mode
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Off, On, Verify }

#[cfg(test)]
thread_local! {
    /// A test's mode on its own thread ([`tests::with_mode`]).
    static OVERRIDE: Cell<Option<Mode>> = const { Cell::new(None) };
}

/// The mode in force (`ARCANA_CHAR_CACHE`, read once per process).
pub fn mode() -> Mode {
    #[cfg(test)]
    if let Some(m) = OVERRIDE.with(|o| o.get()) { return m; }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("ARCANA_CHAR_CACHE").as_deref() {
        Err(_) | Ok("") | Ok("on") => Mode::On,
        Ok("off") => Mode::Off,
        Ok("verify") => Mode::Verify,
        Ok(other) => panic!("ARCANA_CHAR_CACHE: expected on, off or verify, got {other:?}"),
    })
}

// ---------------------------------------------------------------------------
// Key
// ---------------------------------------------------------------------------

const MAX_PLAYERS: usize = 8;

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Key {
    arena: (u64, u64),
    taps: u64,
    effects: u64,
    active: crate::types::PlayerId,
    turn: u32,
    turn_log_start: usize,
    lives: [i32; MAX_PLAYERS],
}

/// The key for `state`, or `None` when its results must not be cached.
fn key(state: &GameState) -> Option<Key> {
    let flags = state.continuous_effects.cache_reads();
    if flags.combat && state.combat.is_some() { return None; }
    let mut k = Key {
        arena: state.objects.version(),
        taps: if flags.tapped { state.objects.tap_version() } else { 0 },
        effects: state.continuous_effects.version(),
        active: state.active_player(),
        turn: 0,
        turn_log_start: 0,
        lives: [0; MAX_PLAYERS],
    };
    if flags.opaque {
        if state.players.len() > MAX_PLAYERS { return None; }
        k.turn = state.turn.turn_number;
        k.turn_log_start = state.turn_event_log_start;
        for (slot, p) in k.lives.iter_mut().zip(&state.players) { *slot = p.life; }
    }
    Some(k)
}

// ---------------------------------------------------------------------------
// The cache
// ---------------------------------------------------------------------------

/// The results computed under one key.
#[derive(Default)]
struct Store {
    key: Option<Key>,
    map: HashMap<ObjectId, Arc<Characteristics>>,
    /// The order of a layer's effects, by the layer's place among all of
    /// them, where it is not the timestamps' ([`order`]).
    orders: Vec<(usize, Arc<[u32]>)>,
}

impl Store {
    /// The results under `key`, dropping any under another.
    fn under(&mut self, key: Key) -> &mut Store {
        if self.key.as_ref() != Some(&key) { *self = Store { key: Some(key), ..Store::default() }; }
        self
    }
}

/// The cache a state carries. A clone starts empty; it prints as nothing.
/// A mutex, not a cell, because a state must be `Sync` (`arcana-py`'s
/// environment); it is only ever tried, so a query that finds it held
/// (another thread, or poisoned by a panic) computes without it.
#[derive(Default)]
pub struct StateCache(std::sync::Mutex<Store>);

impl Clone for StateCache {
    fn clone(&self) -> Self { StateCache::default() }
}

impl std::fmt::Debug for StateCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("StateCache") }
}

thread_local! {
    /// Objects whose pipeline is running on this thread, outermost first.
    static RUNNING: RefCell<Vec<ObjectId>> = const { RefCell::new(Vec::new()) };
    static STATS: StatsCell = const { StatsCell(Cell::new(Stats::ZERO)) };
}

/// Queries on this thread since the last [`reset_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub hits: u64,
    pub misses: u64,
    /// Queries not cached: combat under way with a combat-reading kind, or
    /// an off-battlefield `*` that reads what the key leaves out.
    pub bypassed: u64,
}

impl Stats {
    const ZERO: Stats = Stats { hits: 0, misses: 0, bypassed: 0 };
}

/// This thread's counts; printed when the thread ends if
/// `ARCANA_CHAR_CACHE_STATS` is set.
struct StatsCell(Cell<Stats>);

impl Drop for StatsCell {
    fn drop(&mut self) {
        let s = self.0.get();
        if s != Stats::ZERO && std::env::var_os("ARCANA_CHAR_CACHE_STATS").is_some() {
            eprintln!("char_cache: {:?} hits {} misses {} bypassed {}",
                mode(), s.hits, s.misses, s.bypassed);
        }
    }
}

pub fn stats() -> Stats { STATS.with(|s| s.0.get()) }
pub fn reset_stats() { STATS.with(|s| s.0.set(Stats::ZERO)); }
fn count(f: impl FnOnce(&mut Stats)) {
    STATS.with(|s| { let mut v = s.0.get(); f(&mut v); s.0.set(v); });
}

fn lookup(state: &GameState, key: &Key, id: ObjectId) -> Option<Arc<Characteristics>> {
    let store = state.char_cache.0.try_lock().ok()?;
    if store.key.as_ref() != Some(key) { return None; }
    store.map.get(&id).cloned()
}

fn store(state: &GameState, key: Key, id: ObjectId, chars: &Arc<Characteristics>) {
    let Ok(mut store) = state.char_cache.0.try_lock() else { return };
    store.under(key).map.insert(id, chars.clone());
}

/// The order in which the `li`th layer's effects apply on `state`: from the
/// cache when its key matches, otherwise from `compute`. It reads what the
/// characteristics read, of every permanent, and the key covers them all.
pub(crate) fn order(state: &GameState, li: usize, compute: impl Fn() -> Arc<[u32]>) -> Arc<[u32]> {
    let mode = mode();
    let Some(key) = (mode != Mode::Off).then(|| key(state)).flatten() else { return compute() };
    let kept = state.char_cache.0.try_lock().ok()
        .filter(|store| store.key.as_ref() == Some(&key))
        .and_then(|store| store.orders.iter().find(|(l, _)| *l == li).map(|(_, order)| order.clone()));
    if let Some(order) = kept {
        if mode == Mode::Verify { assert_eq!(order, compute(), "char_cache: stale order of layer {li}"); }
        return order;
    }
    let order = compute();
    if let Ok(mut store) = state.char_cache.0.try_lock() {
        store.under(key).orders.push((li, order.clone()));
    }
    order
}

/// Pops [`RUNNING`] when a pipeline returns or unwinds.
struct Running;

impl Running {
    fn enter(id: ObjectId) -> Running {
        RUNNING.with(|r| r.borrow_mut().push(id));
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) { RUNNING.with(|r| { r.borrow_mut().pop(); }); }
}

/// `compute`'s result, kept nowhere: for a query whose answer reads what
/// the key leaves out ([`GameState`]'s off-battlefield `*`, which is in no
/// effect list). Counted as bypassed.
pub(crate) fn uncached(compute: impl Fn() -> Option<Characteristics>) -> Option<Arc<Characteristics>> {
    if mode() != Mode::Off { count(|s| s.bypassed += 1); }
    compute().map(Arc::new)
}

/// `id`'s characteristics on `state`: from the cache when its key matches,
/// otherwise from `compute`, kept unless `id`'s own pipeline is running
/// further out (a recursive query, as [`crate::exact`] does). Shared, so a
/// hit copies nothing.
pub(crate) fn cached(state: &GameState, id: ObjectId,
                     compute: impl Fn() -> Option<Characteristics>) -> Option<Arc<Characteristics>> {
    let mode = mode();
    if mode == Mode::Off { return compute().map(Arc::new); }
    let Some(key) = key(state) else {
        count(|s| s.bypassed += 1);
        return compute().map(Arc::new);
    };
    if let Some(c) = lookup(state, &key, id) {
        count(|s| s.hits += 1);
        if mode == Mode::Verify {
            let fresh = compute();
            assert_eq!(format!("{:?}", Some(&c)), format!("{:?}", fresh.as_ref()),
                "char_cache: stale characteristics for object {id} under {key:?}");
        }
        return Some(c);
    }
    count(|s| s.misses += 1);
    let c = {
        let _running = Running::enter(id);
        compute().map(Arc::new)
    };
    if let Some(chars) = &c {
        if !RUNNING.with(|r| r.borrow().contains(&id)) {
            store(state, key, id, chars);
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::{ContinuousEffect, Duration};
    use crate::mana::ManaCost;
    use crate::objects::{GameObject, ObjectArena};
    use crate::targets::{CombatStatusFilter, ObjectFilter};
    use crate::types::{ColorSet, CounterKind, PtValue, TypeLine};
    use crate::zones::Zone;

    /// Run `f` with the cache on (not verifying) on this thread, the counts
    /// zeroed.
    fn with_cache<T>(f: impl FnOnce() -> T) -> T {
        reset_stats();
        OVERRIDE.with(|o| o.set(Some(Mode::On)));
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) { OVERRIDE.with(|o| o.set(None)); }
        }
        let _reset = Reset;
        f()
    }

    fn put_creature(s: &mut GameState, p: i32, t: i32) -> ObjectId {
        let id = s.allocate_object_id();
        let mut obj = GameObject::new(id, 0, Zone::Battlefield, 1, Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        });
        obj.controller = 0;
        s.objects.insert(obj);
        id
    }

    fn power(s: &GameState, id: ObjectId) -> Option<PtValue> {
        s.compute_characteristics(id).and_then(|c| c.power)
    }

    fn hits() -> u64 { stats().hits }

    #[test]
    fn a_repeat_query_hits_and_any_object_write_misses() {
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(hits(), 1, "the repeat hits");
            s.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
            assert_eq!(power(&s, c), Some(PtValue::Fixed(4)), "a counter through get_mut");
            let other = put_creature(&mut s, 1, 1);
            s.objects.set_zone(other, Zone::Graveyard(0));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(4)));
            assert_eq!(hits(), 1, "insert and set_zone each miss");
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 2, 0, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(6)), "an effect-list write");
        });
    }

    #[test]
    fn a_tap_misses_only_while_a_kind_reads_tapped_status() {
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert!(s.objects.tap(c));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(hits(), 1, "nothing reads tapped status, so a tap keeps the entry");

            let source = put_creature(&mut s, 0, 1);
            let mut tapped = ObjectFilter::creature();
            tapped.tapped = Some(true);
            s.add_continuous_effect(ContinuousEffect::filtered_pump(source, tapped, 5, 0, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(8)));
            assert!(s.objects.untap(c));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)), "an untap under a tapped filter");
            assert!(s.objects.tap(c));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(8)), "a tap under a tapped filter");
        });
    }

    #[test]
    fn a_card_function_keys_on_life_totals() {
        fn per_life(state: &GameState, _source: ObjectId) -> (i32, i32) {
            (state.players[0].life / 10, 0)
        }
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            s.players[0].life = 20;
            let c = put_creature(&mut s, 0, 1);
            let source = put_creature(&mut s, 0, 1);
            s.add_continuous_effect(ContinuousEffect::filtered_pump_dynamic(source, ObjectFilter::creature(),
                per_life, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(2)));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(2)));
            assert_eq!(hits(), 1);
            s.players[0].life = 30;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)), "a life change under a card function");
        });
    }

    /// A card in hand printed `*`, its value `part`.
    fn star_in_hand(s: &mut GameState, part: ContinuousEffect) -> ObjectId {
        let id = s.allocate_object_id();
        let mut chars = Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Star),
            toughness: Some(PtValue::Star),
            ..Default::default()
        };
        crate::layers::push_static_ability(&mut chars,
            crate::layers::StaticAbilityDef::new(vec![part]));
        s.objects.insert(GameObject::new(id, 0, Zone::Hand(0), 1, chars));
        id
    }

    /// A printed `*` off the battlefield is in no effect list, so the key
    /// covers its reads only where a listed kind reads the same (A1.5ef).
    /// What the key covers is served; what it does not is computed fresh.
    #[test]
    fn an_off_battlefield_star_is_cached_only_under_a_key_that_covers_it() {
        use crate::objects::NULL_OBJECT_ID;
        // Objects alone: the arena's version covers it.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            put_creature(&mut s, 2, 2);
            let card = star_in_hand(&mut s, ContinuousEffect::self_pt_from_match(
                NULL_OBJECT_ID, ObjectFilter::creature(), Duration::WhileSourceOnBattlefield));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(1)));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(1)));
            assert_eq!((hits(), stats().bypassed), (1, 0));
            put_creature(&mut s, 2, 2);
            assert_eq!(power(&s, card), Some(PtValue::Fixed(2)), "a new object moves the key");
        });
        // Tapped status, which no listed effect reads: a tap moves nothing
        // in the key, so a kept result would stay 2.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let a = put_creature(&mut s, 2, 2);
            put_creature(&mut s, 2, 2);
            let mut untapped = ObjectFilter::creature();
            untapped.tapped = Some(false);
            let card = star_in_hand(&mut s, ContinuousEffect::self_pt_from_match(
                NULL_OBJECT_ID, untapped.clone(), Duration::WhileSourceOnBattlefield));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(2)));
            s.objects.tap(a);
            assert_eq!(power(&s, card), Some(PtValue::Fixed(1)), "a tap, outside the key");
            assert_eq!((hits(), stats().bypassed), (0, 2));
            // Once a listed effect reads tapped status too, the key has it.
            let source = put_creature(&mut s, 0, 1);
            s.add_continuous_effect(ContinuousEffect::filtered_pump(source, untapped, 0, 0, Duration::EndOfTurn));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(2)));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(2)));
            assert_eq!(hits(), 1);
            s.objects.tap(source);
            assert_eq!(power(&s, card), Some(PtValue::Fixed(1)), "a tap, inside the key");
        });
        // A card-supplied function, here reading a life total.
        with_cache(|| {
            fn life(s: &GameState, _source: ObjectId) -> (i32, i32) { (s.players[0].life, 1) }
            let mut s = GameState::new(2, 0);
            s.players[0].life = 20;
            let card = star_in_hand(&mut s, ContinuousEffect::self_pt_cda(
                NULL_OBJECT_ID, life, Duration::WhileSourceOnBattlefield));
            assert_eq!(power(&s, card), Some(PtValue::Fixed(20)));
            s.players[0].life = 17;
            assert_eq!(power(&s, card), Some(PtValue::Fixed(17)), "a life change, outside the key");
            assert_eq!((hits(), stats().bypassed), (0, 2));
        });
    }

    #[test]
    fn combat_under_way_bypasses_a_combat_reading_list() {
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            let mut attacking = ObjectFilter::creature();
            attacking.combat_status = Some(CombatStatusFilter::NotAttacking);
            let source = put_creature(&mut s, 0, 1);
            s.add_continuous_effect(ContinuousEffect::filtered_pump(source, attacking, 1, 0, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            s.begin_combat();
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(stats().bypassed, 2);
            assert_eq!(hits(), 0);
        });
    }

    #[test]
    fn a_clone_starts_empty_and_its_writes_leave_the_original_cached() {
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            let mut t = s.clone();
            assert_eq!(power(&t, c), Some(PtValue::Fixed(3)));
            assert_eq!(hits(), 0, "the clone's cache is empty");
            t.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
            assert_eq!(power(&t, c), Some(PtValue::Fixed(5)));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)), "the original is unchanged");
            assert_eq!(hits(), 1, "and still cached");
        });
    }

    #[test]
    fn an_arena_moved_in_never_matches_the_old_key() {
        // Two arenas with the same number of writes: the moved one must not
        // be served what the cache holds for the first.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            let mut other = ObjectArena::default();
            let mut obj = s.objects.get(c).unwrap().clone();
            obj.characteristics.power = Some(PtValue::Fixed(7));
            other.insert(obj);
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            s.objects = other;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(8)));
        });
    }

    #[test]
    fn a_cloned_arena_moved_in_after_as_many_writes_misses() {
        // The clone and the original each take one write, so their counts
        // agree; only the clone's own lineage tells them apart.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            let mut copy = s.objects.clone();
            s.objects.get_mut(c).unwrap().characteristics.power = Some(PtValue::Fixed(4));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(5)));
            copy.get_mut(c).unwrap().characteristics.power = Some(PtValue::Fixed(9));
            s.objects = copy;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(10)));
        });
    }

    #[test]
    fn an_active_player_change_misses() {
        // Liveness of a while-its-controller's-turn effect reads the active
        // player, which no object write moves.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(c, c, 1, 1, Duration::WhileControllerTurn));
            s.turn.active_player = 0;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            s.turn.active_player = 1;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(2)), "off its controller's turn");
        });
    }

    #[test]
    fn a_turn_boundary_misses_under_a_card_function() {
        fn drawn(state: &GameState, _source: ObjectId) -> (i32, i32) {
            (crate::script::cards_drawn_this_turn(state, 0) as i32, 0)
        }
        fn turn(state: &GameState, _source: ObjectId) -> (i32, i32) {
            (state.turn.turn_number as i32, 0)
        }
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 0, 1);
            let source = put_creature(&mut s, 0, 1);
            s.add_continuous_effect(ContinuousEffect::filtered_pump_dynamic(source, ObjectFilter::creature(),
                drawn, Duration::EndOfTurn));
            s.emit(crate::events::GameEvent::DrawCard { player: 0, object_id: source });
            assert_eq!(power(&s, c), Some(PtValue::Fixed(1)));
            // A new turn's events start here; nothing in the arena moves.
            s.turn_event_log_start = s.event_log.len();
            assert_eq!(power(&s, c), Some(PtValue::Fixed(0)), "this turn's draws start over");

            s.continuous_effects.modify(|v| v.clear());
            s.add_continuous_effect(ContinuousEffect::filtered_pump_dynamic(source, ObjectFilter::creature(),
                turn, Duration::EndOfTurn));
            s.turn.turn_number = 3;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            s.turn.turn_number = 4;
            assert_eq!(power(&s, c), Some(PtValue::Fixed(4)), "the turn number");
        });
    }

    #[test]
    fn a_marker_filter_adds_nothing_to_the_key() {
        // A can't-attack marker filtering on tapped status is never applied
        // by the pipeline, so a tap keeps the entry.
        with_cache(|| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 2, 2);
            s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
            let mut tapped = ObjectFilter::creature();
            tapped.tapped = Some(true);
            s.add_continuous_effect(ContinuousEffect::filtered_cant_attack(c, tapped, Duration::EndOfTurn));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert!(s.objects.tap(c));
            assert_eq!(power(&s, c), Some(PtValue::Fixed(3)));
            assert_eq!(hits(), 1);
        });
    }

    #[test]
    fn fresh_ids_are_unique_across_threads() {
        let mine: Vec<u64> = (0..1000).map(|_| tick()).collect();
        let theirs: Vec<u64> = std::thread::spawn(|| (0..1000).map(|_| tick()).collect()).join().unwrap();
        let all: crate::collections::HashSet<u64> = mine.iter().chain(&theirs).copied().collect();
        assert_eq!(all.len(), 2000);
        assert!(!all.contains(&0));
    }
}
