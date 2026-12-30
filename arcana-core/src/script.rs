// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Card-scripting prelude (engine-gap Tier 1).
//!
//! A small, **total, panic-free, read-only** query surface a
//! generated card resolver may call to compute a *resolution-time*
//! amount (damage = a creature's power, draw = creatures you control,
//! …) or an id list (every Goblin on the battlefield, for a filtered
//! board wipe), then feed that plain value into an ordinary
//! literal-amount [`crate::effects::Effect`].
//!
//! Design contract — every function here:
//! * takes `&GameState` (never `&mut`) plus plain ids/filters,
//! * returns a plain value (`i32`/`u32`/`Vec<ObjectId>`), never
//!   `Option`/`Result`/an iterator, so a generated resolver stays
//!   trivial to compile (Layer 1) and to read,
//! * never panics — an out-of-range player or missing object yields
//!   the neutral value (`0` / empty), mirroring the defensive
//!   posture of [`crate::effects::Effect::execute`].
//!
//! This is the curated alternative to letting generated resolvers
//! reach into `GameState` internals freely (which the cardgen
//! API-discipline rule forbids precisely because ad-hoc state access
//! is the dominant Layer-1 break). The prompt exposes exactly these
//! helpers and a reference card; nothing else.

use crate::objects::ObjectId;
use crate::registry::CardRegistry;
use crate::state::GameState;
use crate::targets::ObjectFilter;
use crate::types::PlayerId;
use crate::zones::Zone;

/// "When you cast this spell": is `event` the casting of `source` itself?
/// For [`crate::triggers::TriggerCondition::Custom`] on an ability that works
/// on the stack (`trigger_zones: vec![Zone::Stack]`), where the spell is.
pub fn is_own_cast(event: &crate::events::GameEvent, _: &GameState, source: ObjectId) -> bool {
    matches!(event, crate::events::GameEvent::SpellCast { object_id, .. } if *object_id == source)
}

/// An [`ObjectFilter`] for objects of a given subtype name
/// (`"Goblin"`, `"Zombie"`, `"Mountain"`, `"Equipment"`, …), resolving
/// the interned symbol via `reg` so a generated resolver never touches
/// the interner. If the subtype was never interned (no card of that
/// type exists in the catalog) the returned filter **matches nothing**
/// — total and safe. Chain the ordinary [`ObjectFilter`] builders for
/// further refinement, e.g.
/// `script::subtype_filter(reg, "Goblin").controlled_by(You)`.
///
/// Outside the battlefield it is any card of that subtype, a kindred
/// instant too; for "a Goblin permanent card" chain `.permanent_card()`.
///
/// NOT creature-scoped: a subtype belongs to whatever object bears it. Creature subtypes (Goblin/Elf) are overwhelmingly
/// on creatures so this is equivalent there, but LAND subtypes
/// (Mountain/Forest/…) live on lands — a creature-scoped filter counted
/// zero of them, silently breaking every "Mountains you control" /
/// "destroy all Swamps" card (caught by the behavioral probe). Add
/// `.creature()`-style refinements if a card truly means "creatures of
/// this subtype".
pub fn subtype_filter(reg: &CardRegistry, subtype: &str) -> ObjectFilter {
    match reg.interner().lookup(subtype) {
        Some(sym) => ObjectFilter::new().with_subtype_sym(sym),
        // Never interned ⇒ a filter that matches no object.
        None => ObjectFilter {
            custom: Some(|_, _| false),
            ..ObjectFilter::default()
        },
    }
}

/// The predicate of a filter whose printed quality the card file cannot
/// yet write: "a card that shares a color with a legendary creature you
/// control". It matches every object, so the file's reach is what it was
/// with an open filter, and it makes the filter one that states a quality:
/// a search with it may fail to find (CR 701.23b), where a search with no
/// constraint is for "a card" and must find one (CR 701.23d; A1.5jz).
/// Use it beside the file's GAP note, as
/// `ObjectFilter { custom: Some(script::unwritten_quality), ..ObjectFilter::new() }`.
pub fn unwritten_quality(_: &crate::objects::GameObject, _: &GameState) -> bool { true }

/// `true` iff `p` indexes a real player (guards the panicking
/// [`GameState::player`]).
fn valid(state: &GameState, p: PlayerId) -> bool {
    p < state.num_players()
}

/// Battlefield permanents matching `filter`. `you` is the resolving
/// controller — it disambiguates `ControllerConstraint::You`/
/// `Opponent` inside the filter (pass `entry.controller`). Ids are
/// returned in ascending order, which is the order the permanents entered,
/// so a [`crate::effects::Effect::ForEach`] over them is deterministic.
/// Taking the first one is not a player's choice.
pub fn ids_matching(
    state: &GameState,
    filter: &ObjectFilter,
    you: PlayerId,
) -> Vec<ObjectId> {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| filter.matches(o, state, you))
        .map(|o| o.id)
        .collect()
}

/// Count of battlefield permanents matching `filter` (see
/// [`ids_matching`]). The canonical "X = number of <things>"
/// resolution-time amount.
pub fn count_matching(
    state: &GameState,
    filter: &ObjectFilter,
    you: PlayerId,
) -> u32 {
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| filter.matches(o, state, you))
        .count() as u32
}

/// CR 702.27 — Domain: the number of basic land types (Plains, Island,
/// Swamp, Mountain, Forest) among lands `you` control. Each type counts
/// once no matter how many lands bear it, and a single land with several
/// basic types (a dual land, or a land made all-basic-types by Urborg /
/// Prismatic Omen) contributes each of its types. Range `0..=5`. The
/// canonical "X = your domain" resolution amount and the
/// [`crate::registry::ActivationCostReductionFn`] count for "{1} less per
/// basic land type among lands you control".
///
/// Reads the lands' current subtypes (so layer-granted basic land types
/// count); resolves the five basic-type symbols via `reg`, returning `0`
/// for any never interned. Total and panic-free.
pub fn domain(state: &GameState, you: PlayerId, reg: &CardRegistry) -> u32 {
    if !valid(state, you) {
        return 0;
    }
    const BASICS: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];
    let syms: Vec<_> = BASICS
        .iter()
        .filter_map(|b| reg.interner().lookup(b))
        .collect();
    syms.iter()
        .filter(|&&sym| {
            state
                .objects
                .objects_in_zone(Zone::Battlefield)
                .any(|o| {
                    o.controller == you
                        && state.characteristics_view(o.id)
                            .is_some_and(|c| c.types.is_land() && c.subtypes.contains(sym))
                })
        })
        .count() as u32
}

/// Cards in `player`'s graveyard matching `filter`. `0` for an
/// invalid player.
pub fn graveyard_matching(
    state: &GameState,
    filter: &ObjectFilter,
    player: PlayerId,
    you: PlayerId,
) -> u32 {
    if !valid(state, player) {
        return 0;
    }
    state
        .objects
        .objects_in_zone(Zone::Graveyard(player))
        .filter(|o| filter.matches(o, state, you))
        .count() as u32
}

/// CR 700.5 — Devotion to `colors`: the number of mana symbols of
/// those colors among the mana costs of permanents `you` control. Each
/// qualifying symbol counts once (a hybrid `{W/U}` symbol counts for
/// devotion to white, to blue, and to white-or-blue alike; Phyrexian
/// `{W/P}` counts as a white symbol; generic/`{C}`/`{X}` never count).
/// Pass a single color (`ColorSet::white()`) or a union
/// (`ColorSet::white() | ColorSet::blue()` for devotion to white and
/// blue). The canonical "X = your devotion to ~" resolution amount.
pub fn devotion(state: &GameState, you: PlayerId, colors: crate::types::ColorSet) -> u32 {
    if colors.0 == 0 || !valid(state, you) {
        return 0;
    }
    state
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == you)
        .map(|o| {
            o.characteristics.mana_cost.as_ref().map_or(0, |mc| {
                mc.components
                    .iter()
                    .filter(|c| (c.colors().0 & colors.0) != 0)
                    .count() as u32
            })
        })
        .sum()
}

/// `id`'s power after the layer system, or as it last existed on the
/// battlefield if it has left ([`last_known_power`]; CR 608.2h), or `0` if it
/// has none. Use for "deals damage equal to its power", "when this dies, draw
/// cards equal to its power". Not for a fight, which a creature that has left
/// does not take part in (CR 701.14b): use [`crate::effects::Effect::Fight`].
pub fn power_of(state: &GameState, id: ObjectId) -> i32 {
    last_known_power(state, id).unwrap_or(0)
}

/// `id`'s toughness, read as [`power_of`] reads its power.
pub fn toughness_of(state: &GameState, id: ObjectId) -> i32 {
    last_known_toughness(state, id).unwrap_or(0)
}

/// `id`'s power as it last existed on the battlefield (CR 113.7a,
/// 608.2h): its current power while it is still there, and after it has
/// left, the power captured as it left, with counters, pumps and anthems
/// as they stood. Use for "where X is this creature's power" on an
/// ability that sacrifices its source, and for "the sacrificed creature's
/// power". `None` when `id` names nothing with a power: an object that was
/// never a creature on the battlefield, a snapshot already released, or an
/// illegal target's placeholder. [`power_of`] is the same with `0` for
/// nothing.
pub fn last_known_power(state: &GameState, id: ObjectId) -> Option<i32> {
    if state.objects.get(id).is_some() {
        return state.computed_power(id);
    }
    match state.last_known_characteristics(id)?.power? {
        crate::types::PtValue::Fixed(n) => Some(n),
        _ => None,
    }
}

/// `id`'s toughness as it last existed on the battlefield. See
/// [`last_known_power`].
pub fn last_known_toughness(state: &GameState, id: ObjectId) -> Option<i32> {
    if state.objects.get(id).is_some() {
        return state.computed_toughness(id);
    }
    match state.last_known_characteristics(id)?.toughness? {
        crate::types::PtValue::Fixed(n) => Some(n),
        _ => None,
    }
}

/// `id`'s mana value (CR 202.3): as it is now, or as it last existed on the
/// battlefield if it has left (CR 608.2h), `0` for nothing. A copy counts
/// with the mana cost it copied. Use for "the sacrificed artifact's mana
/// value", with the id from [`crate::registry::ActivationContext::sacrificed`].
pub fn mana_value_of(state: &GameState, id: ObjectId) -> u32 {
    if let Some(o) = state.objects.get(id) {
        return if o.zone == Zone::Battlefield {
            state.compute_characteristics(id).map_or(0, |c| c.mana_value())
        } else {
            state.mana_value_of(o)
        };
    }
    state.last_known_characteristics(id).map(|c| c.mana_value())
        .or_else(|| state.object_or_lki(id).map(|o| state.mana_value_of(o)))
        .unwrap_or(0)
}

/// Is `id` something `filter` describes, or was it as it last existed on the
/// battlefield (CR 608.2h)? Use for "if the sacrificed creature was a Human"
/// and "if the sacrificed creature was black", with the id from
/// [`crate::registry::ActivationContext::sacrificed`]. `false` for nothing.
/// `filter` must not compare the object with an ability's source
/// ([`ObjectFilter::excluding_source`]).
pub fn was(state: &GameState, id: ObjectId, filter: &ObjectFilter, you: PlayerId) -> bool {
    filter.matches_or_last_known(id, state, crate::objects::NULL_OBJECT_ID, you)
        .unwrap_or(false)
}

/// Number of cards in `player`'s hand (`0` for an invalid player).
pub fn hand_size(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) {
        return 0;
    }
    state.objects.count_in_zone(Zone::Hand(player)) as u32
}

/// Number of cards in `player`'s graveyard.
pub fn graveyard_size(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) {
        return 0;
    }
    state.objects.count_in_zone(Zone::Graveyard(player)) as u32
}

/// Number of cards in `player`'s library.
pub fn library_size(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) {
        return 0;
    }
    state.player(player).library_top_to_bottom.len() as u32
}

/// Controller of object `id` ("that creature's controller", "its
/// owner" — most cards conflate the two for non-stolen permanents).
/// Falls back to `default` (typically `entry.controller`) when the
/// object is gone, so generated code stays total. Use for
/// `CreateToken {{ controller: script::target_controller(state, id,
/// entry.controller) }}` when the oracle text says "target's
/// controller gets a token" / "create a token under that player's
/// control".
pub fn target_controller(
    state: &GameState,
    id: ObjectId,
    default: PlayerId,
) -> PlayerId {
    state.objects.get(id).map(|o| o.controller).unwrap_or(default)
}

/// Every player id in turn order. For "each player draws/discards/
/// loses life": map this into one inner [`crate::effects::Effect`]
/// per player and wrap in `Effect::Sequence`.
pub fn all_players(state: &GameState) -> Vec<PlayerId> {
    (0..state.num_players()).collect()
}

/// Every player except `you` (the resolving controller). For "each
/// opponent …".
pub fn opponents(state: &GameState, you: PlayerId) -> Vec<PlayerId> {
    (0..state.num_players()).filter(|&p| p != you).collect()
}

/// "Sacrifice it", said by an ability `player` controls about the permanent
/// `target`: the sacrifice, or nothing when `player` does not control
/// `target` as the ability resolves or it has left the battlefield. A
/// player can sacrifice only a permanent they control (CR 701.21a), so a
/// creature another player has taken stays where it is.
pub fn sacrifice_it(
    state: &GameState, target: ObjectId, player: PlayerId,
) -> Vec<crate::effects::Effect> {
    let mine = state.objects.get(target)
        .is_some_and(|o| o.zone.is_battlefield() && o.controller == player);
    if mine { vec![crate::effects::Effect::SacrificePermanent { target }] } else { Vec::new() }
}

/// "[They] gain your choice of first strike or lifelink until end of turn":
/// `you` picks one of `keywords`, by the name given with it, as the spell or
/// ability resolves (CR 608.2d), and each of `ids` gains that same one.
pub fn gain_your_choice(
    you: PlayerId, ids: &[ObjectId], keywords: &[(&str, crate::effects::KeywordAbility)],
) -> crate::effects::Effect {
    use crate::effects::Effect;
    let options = keywords.iter().map(|(name, keyword)| (name.to_string(), Effect::ForEach {
        targets: ids.to_vec(),
        effect: Box::new(Effect::GrantKeyword {
            target: crate::objects::NULL_OBJECT_ID, keyword: keyword.clone(), duration: crate::layers::Duration::EndOfTurn,
        }),
    })).collect();
    Effect::ChooseOne { chooser: you, options }
}

/// "`effect` unless any player …": each living player in turn order from the
/// active one (CR 101.4) may stop it, and once one has nobody else is asked.
/// `ask` builds one player's question; the effect it is given is what happens
/// when that player declines.
pub fn unless_any_player(
    state: &GameState,
    effect: crate::effects::Effect,
    ask: impl Fn(PlayerId, crate::effects::Effect) -> crate::effects::Effect,
) -> crate::effects::Effect {
    let players: Vec<PlayerId> =
        crate::priority::apnap_order(state.active_player(), state.num_players())
            .filter(|&p| state.player(p).is_alive())
            .collect();
    players.into_iter().rev().fold(effect, |declined, player| ask(player, declined))
}

/// "`effect` unless any player pays `cost`" (the rhystic cards): see
/// [`unless_any_player`].
pub fn unless_any_player_pays(
    state: &GameState,
    cost: &crate::mana::ManaCost,
    effect: crate::effects::Effect,
) -> crate::effects::Effect {
    use crate::effects::Effect;
    unless_any_player(state, effect, |chooser, declined| Effect::OptionalPayment {
        chooser,
        cost: crate::actions::OptionalPaymentKind::Mana(cost.clone()),
        then: Box::new(Effect::Sequence(Vec::new())),
        else_effect: Some(Box::new(declined)),
    })
}

/// `player`'s life total (`0` for an invalid player).
pub fn life(state: &GameState, player: PlayerId) -> i32 {
    if !valid(state, player) {
        return 0;
    }
    state.player(player).life
}

// =============================================================================
// Per-turn typed-event counters (Phase A #6)
// =============================================================================
//
// Each helper scans `state.event_log[state.turn_event_log_start..]` —
// the slice for the current turn — and returns the count matching a
// predicate. The turn-start cursor is bumped to `event_log.len()` on
// every TurnBegins emission, so every helper is O(events-this-turn).
//
// "this turn" semantics mean only the *active* turn — the slice resets
// when a new turn begins. Use these for cards that read
// "[creatures of type X] died this turn", "spells you've cast this
// turn", "[player] drew/discarded a card this turn", and similar.

/// Slice of `state.event_log` covering only the current turn.
pub fn this_turn_events(state: &GameState) -> &[crate::events::GameEvent] {
    let start = state.turn_event_log_start.min(state.event_log.len());
    &state.event_log[start..]
}

/// Each permanent that died this turn, as it last existed on the battlefield
/// ([`crate::state::TurnHistory::departures`]). A death that only the event
/// log knows of, as in a test that emits the event itself, is read from the
/// arena or LKI; `None` if neither has it.
fn died_this_turn(
    state: &GameState,
) -> impl Iterator<Item = Option<&crate::objects::GameObject>> {
    this_turn_events(state).iter().filter_map(|ev| {
        let crate::events::GameEvent::Dies { object_id } = ev else { return None };
        Some(state.turn_history.departures.get(object_id).map(|o| &**o)
            .or_else(|| state.object_or_lki(*object_id)))
    })
}

/// Number of creatures with `subtype` (interned via `reg`) that died
/// this turn, whoever controlled them — used for Silent-Chant Zubera class
/// ("you gain 2 life for each Zubera that died this turn"). For "died under
/// your control" use [`creatures_of_subtype_died_this_turn_controlled_by`].
/// If `subtype` was never interned the count is 0.
pub fn creatures_of_subtype_died_this_turn(
    state: &GameState,
    reg: &CardRegistry,
    subtype: &str,
) -> u32 {
    dead_of_subtype(state, reg, subtype).count() as u32
}

/// [`creatures_of_subtype_died_this_turn`], counting only those `player`
/// controlled as they died: "if a Phyrexian died under your control this
/// turn".
pub fn creatures_of_subtype_died_this_turn_controlled_by(
    state: &GameState,
    reg: &CardRegistry,
    subtype: &str,
    player: PlayerId,
) -> u32 {
    dead_of_subtype(state, reg, subtype).filter(|o| o.controller == player).count() as u32
}

fn dead_of_subtype<'a>(
    state: &'a GameState,
    reg: &CardRegistry,
    subtype: &str,
) -> impl Iterator<Item = &'a crate::objects::GameObject> {
    let sym = reg.interner().lookup(subtype);
    died_this_turn(state).flatten().filter(move |o| sym.is_some_and(|sym| {
        // CR 702.73a: a Changeling is every creature type.
        o.is_creature()
            && (o.characteristics.subtypes.contains(sym)
                || (o.characteristics.every_creature_type
                    && crate::types::is_rules_creature_type(sym)))
    }))
}

/// Number of spells matching `filter` that `player` has cast this turn:
/// "each spell you've cast this turn", "your second spell each turn". For
/// "instant or sorcery spells you've cast this turn" pass
/// `ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))`.
/// Another player's spells never count, whatever the filter; for "each
/// spell cast this turn" use [`spells_cast_this_turn_by_any_player`].
pub fn spells_cast_this_turn(
    state: &GameState,
    filter: &ObjectFilter,
    player: PlayerId,
) -> u32 {
    spells_cast_this_turn_with_source(state, filter, player, crate::objects::NULL_OBJECT_ID)
}

/// [`spells_cast_this_turn`] for a static ability, whose filter may refer to
/// its `source`.
pub(crate) fn spells_cast_this_turn_with_source(
    state: &GameState,
    filter: &ObjectFilter,
    player: PlayerId,
    source: ObjectId,
) -> u32 {
    cast_this_turn(state)
        .filter(|(caster, o)| *caster == player && filter.matches_with_source(o, state, source, player))
        .count() as u32
}

/// Number of spells matching `filter` cast this turn by all players together
/// ("for each other spell cast this turn"). `you` resolves the filter's
/// `ControllerConstraint::You` / `Opponent`.
pub fn spells_cast_this_turn_by_any_player(
    state: &GameState,
    filter: &ObjectFilter,
    you: PlayerId,
) -> u32 {
    cast_this_turn(state).filter(|(_, o)| filter.matches(o, state, you)).count() as u32
}

/// Each spell cast this turn, with its caster, as it was when it was cast
/// ([`crate::state::TurnHistory::casts`]). A cast that only the event log knows of, as
/// in a test that emits the event itself, is read from the arena or LKI.
fn cast_this_turn(
    state: &GameState,
) -> impl Iterator<Item = (PlayerId, &crate::objects::GameObject)> {
    this_turn_events(state).iter().filter_map(|ev| {
        let crate::events::GameEvent::SpellCast { object_id, controller, .. } = ev
            else { return None };
        let spell = state.turn_history.casts.get(object_id).map(|c| &*c.spell)
            .or_else(|| state.object_or_lki(*object_id))?;
        Some((*controller, spell))
    })
}

/// Number of cards `player` has drawn this turn. Counts
/// [`crate::events::GameEvent::CardDrawn`] events filtered to
/// `player`. (`0` for an invalid player.)
pub fn cards_drawn_this_turn(
    state: &GameState,
    player: PlayerId,
) -> u32 {
    if !valid(state, player) { return 0; }
    this_turn_events(state).iter()
        .filter(|ev| matches!(ev,
            crate::events::GameEvent::DrawCard { player: p, .. } if *p == player))
        .count() as u32
}

/// For a [`crate::events::GameEvent::DrawCard`] of this turn: who drew, and
/// which of that player's draws this turn it was, counting from 1. `None` for
/// any other event.
pub fn draw_ordinal(state: &GameState, event: &crate::events::GameEvent) -> Option<(PlayerId, u32)> {
    use crate::events::GameEvent::DrawCard;
    let DrawCard { player, object_id } = event else { return None };
    let mut n = 0;
    for ev in this_turn_events(state) {
        if let DrawCard { player: p, object_id: id } = ev {
            if p != player { continue; }
            n += 1;
            if id == object_id { return Some((*player, n)); }
        }
    }
    None
}

/// For a [`crate::events::GameEvent::SpellCast`] of this turn whose spell
/// matches `filter`: who cast it, and which of that player's matching spells
/// this turn it was, counting from 1. Each spell is matched as it was cast.
/// `None` for any other event.
pub fn spell_ordinal(
    state: &GameState,
    event: &crate::events::GameEvent,
    filter: &ObjectFilter,
) -> Option<(PlayerId, u32)> {
    let crate::events::GameEvent::SpellCast { object_id, controller, .. } = event else { return None };
    let mut n = 0;
    for (caster, spell) in cast_this_turn(state) {
        let counts = caster == *controller && filter.matches(spell, state, caster);
        if counts { n += 1; }
        if spell.id == *object_id { return counts.then_some((caster, n)); }
    }
    None
}

/// `n` if `id` is still on the battlefield, otherwise 0: what an ability adds
/// to a permanent, and then counts, is not added to one that has left. See
/// [`source_counter_count`].
pub fn on_battlefield(state: &GameState, id: ObjectId, n: u32) -> u32 {
    if state.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) { n } else { 0 }
}

/// Number of `kind` counters on `source` (the ability's own source
/// object) — the resolution-time amount for "for each [counter] on
/// this" / "X is the number of [counter] counters on ~" payoffs
/// (counter-accumulation enchantments: Assemble the Legion's muster →
/// Soldiers, Descent into Avernus' descent → Treasures + damage, Mind
/// Unbound's lore → draw). A source that has left is read as it last existed
/// (CR 608.2h). `0` for an unknown one.
///
/// IMPORTANT (same-resolution adds): when the SAME ability both ADDS a
/// counter and reads "for each counter on this" (the count includes the
/// just-added one per the card's wording), this accessor reads the count
/// BEFORE the ability's own `Effect::AddCounters` applies — so add the
/// printed increment, which a source that has left does not get:
/// `source_counter_count(state, src, kind) + on_battlefield(state, src, <added>)`.
/// Where Doubling Season has to count too, add [`counters_put_on`] instead.
pub fn source_counter_count(
    state: &GameState,
    source: ObjectId,
    kind: crate::types::CounterKind,
) -> u32 {
    state.object_or_lki(source)
        .map(|o| o.count_counters(kind))
        .unwrap_or(0)
}

/// How many `kind` counters an effect that puts `n` on `id` really puts
/// there: more with Doubling Season or Winding Constrictor, none on a
/// permanent that has left the battlefield. For an ability that puts counters
/// on its source and then counts them:
/// `source_counter_count(state, src, kind) + counters_put_on(state, src, kind, n)`.
pub fn counters_put_on(state: &GameState, id: ObjectId, kind: crate::types::CounterKind, n: u32) -> u32 {
    let n = on_battlefield(state, id, n);
    match state.counters_to_place(crate::replacement::CounterTarget::Object(id), kind, n) {
        Some((_, put, n)) if put == kind => n,
        _ => 0,
    }
}

/// Number of cards `player` has discarded this turn — for
/// "discarded this turn" / Madness-adjacent / "for each card you've
/// discarded this turn" scaling.
pub fn cards_discarded_this_turn(
    state: &GameState,
    player: PlayerId,
) -> u32 {
    if !valid(state, player) { return 0; }
    this_turn_events(state).iter()
        .filter(|ev| matches!(ev,
            crate::events::GameEvent::Discarded { player: p, .. } if *p == player))
        .count() as u32
}

/// Number of cards `player` has cycled this turn: "if you cycled two or more
/// cards this turn".
pub fn cards_cycled_this_turn(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) { return 0; }
    this_turn_events(state).iter()
        .filter(|ev| matches!(ev,
            crate::events::GameEvent::Cycled { player: p, .. } if *p == player))
        .count() as u32
}

/// "That creature" for "whenever this creature blocks or becomes blocked by
/// a [`filter`] creature": the attacker this creature blocked
/// ([`GameEvent::CreatureBlocks`]), or each creature blocking it
/// ([`GameEvent::CreatureBlocked`]), that matches `filter`. The ability
/// triggers once for each such creature (CR 509.3d) and the engine puts one
/// trigger on the stack for the whole declaration (A1.5kk), so its effect
/// acts on every creature this returns. The filter is read as the ability
/// resolves, where the rules read it as blockers are declared (CR 509.3f);
/// pass `ObjectFilter::creature()` for "a creature".
pub fn other_combatants(
    state: &GameState,
    trig: &crate::triggers::PendingTrigger,
    filter: &ObjectFilter,
) -> Vec<ObjectId> {
    use crate::events::GameEvent;
    let others = match &trig.trigger_event {
        GameEvent::CreatureBlocks { attacker, .. } => vec![*attacker],
        GameEvent::CreatureBlocked { blockers, .. } => blockers.clone(),
        _ => Vec::new(),
    };
    others.into_iter()
        .filter(|id| filter.matches_or_last_known(*id, state, trig.source, trig.controller).unwrap_or(false))
        .collect()
}

/// Does `id` match `filter`, read as an ability of `source` reads it
/// ("you control" is `source`'s controller)? For a
/// [`crate::triggers::TriggerCondition::Custom`] that one filter cannot
/// say, such as "a green or white creature".
pub fn matches_filter(state: &GameState, id: ObjectId, filter: &ObjectFilter, source: ObjectId) -> bool {
    let Some(controller) = state.object_or_lki(source).map(|o| o.controller) else { return false; };
    filter.matches_or_last_known(id, state, source, controller).unwrap_or(false)
}

/// Is `id` still the permanent a delayed ability was made about? A
/// permanent that left the battlefield is a new object wherever it went
/// (CR 400.7), so "destroy that creature at end of combat" finds nothing.
pub fn still_on_battlefield(state: &GameState, id: ObjectId) -> bool {
    state.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

/// Creatures currently blocking `attacker` (CR 509) — "each creature
/// blocking it" sweeps (Battle-Scarred Goblin, Electryte, Gang of
/// Elk). Empty outside combat or when unblocked. Declared order.
pub fn blockers_of(state: &GameState, attacker: ObjectId) -> Vec<ObjectId> {
    state.combat.as_ref()
        .and_then(|c| c.attacker(attacker))
        .map(|a| a.blocked_by.clone())
        .unwrap_or_default()
}

/// Attackers that `blocker` is currently blocking — the inverse
/// pairing ("each creature it's blocking"). Empty outside combat.
pub fn attackers_blocked_by(state: &GameState, blocker: ObjectId) -> Vec<ObjectId> {
    state.combat.as_ref()
        .map(|c| c.blockers.iter()
            .filter(|b| b.object_id == blocker)
            .map(|b| b.blocking)
            .collect())
        .unwrap_or_default()
}

/// Did `id` attack this turn? Scans [`crate::events::GameEvent::CreatureAttacks`]
/// for the live turn. The Boast gate ("activate only if this creature
/// attacked this turn") — `id` is stable while the creature stays on
/// the battlefield, which is the only zone Boast activates from.
pub fn creature_attacked_this_turn(state: &GameState, id: ObjectId) -> bool {
    this_turn_events(state).iter().any(|ev| matches!(ev,
        crate::events::GameEvent::CreatureAttacks { attacker, .. } if *attacker == id))
}

/// Did `player` attack with any creature this turn? (Raid.) The creature may
/// have left since, or be another player's now
/// ([`crate::state::TurnHistory::attackers`]).
pub fn player_attacked_this_turn(state: &GameState, player: PlayerId) -> bool {
    this_turn_events(state).iter().any(|ev| {
        let crate::events::GameEvent::CreatureAttacks { attacker, .. } = ev else { return false };
        state.turn_history.attackers.get(attacker).copied()
            .or_else(|| state.object_or_lki(*attacker).map(|o| o.controller)) == Some(player)
    })
}

/// Did a permanent under `player`'s control leave the battlefield this turn?
/// (Revolt — CR 702.116.) It counts for the player who controlled it as it
/// left ([`crate::state::TurnHistory::departures`]).
pub fn permanent_left_battlefield_this_turn(state: &GameState, player: PlayerId) -> bool {
    this_turn_events(state).iter().any(|ev| {
        let crate::events::GameEvent::LeavesBattlefield { object_id, .. } = ev else { return false };
        state.turn_history.departures.get(object_id).map(|o| &**o)
            .or_else(|| state.object_or_lki(*object_id))
            .is_some_and(|o| o.controller == player)
    })
}

/// Creatures that died this turn, ANY controller (planeswalkers excluded even
/// though they also emit `Dies` — A1.5cn). Morbid ("if a creature died this
/// turn") and "for each creature that died this turn" scaling.
pub fn creatures_died_this_turn(state: &GameState) -> u32 {
    died_this_turn(state).filter(|o| o.is_none_or(|o| o.is_creature())).count() as u32
}

/// Total life `player` has lost this turn. Sums
/// [`crate::events::GameEvent::LifeLost`], which the engine emits for
/// BOTH effect-driven loss and damage to the player (combat or spell),
/// per CR 120.3.
pub fn life_lost_this_turn(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) { return 0; }
    this_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::LifeLost { player: p, amount } if *p == player =>
                Some(*amount),
            _ => None,
        })
        .sum()
}

/// Total life `player` has gained this turn.
pub fn life_gained_this_turn(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) { return 0; }
    this_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::LifeGained { player: p, amount } if *p == player =>
                Some(*amount),
            _ => None,
        })
        .sum()
}

/// Damage dealt to the permanent `id` this turn, by all sources, whether or
/// not it is still marked on it ("if 4 or more damage was dealt to it this
/// turn"). A permanent that left and came back is another one (CR 400.7).
pub fn damage_dealt_to_this_turn(state: &GameState, id: ObjectId) -> u32 {
    this_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::DamageDealt {
                target: crate::events::DamageTarget::Object(o), amount, ..
            } if *o == id => Some(*amount),
            _ => None,
        })
        .sum()
}

/// Damage the permanent `id` has dealt this turn, to anything ("if Chandra has
/// dealt 3 or more damage this turn"). A permanent that left and came back is
/// another one (CR 400.7).
pub fn damage_dealt_by_this_turn(state: &GameState, id: ObjectId) -> u32 {
    this_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::DamageDealt { source, amount, .. } if *source == id => Some(*amount),
            _ => None,
        })
        .sum()
}

/// Did the permanent `source` deal damage to `player` this turn?
pub fn dealt_damage_to_player_this_turn(state: &GameState, source: ObjectId, player: PlayerId) -> bool {
    this_turn_events(state).iter().any(|ev| matches!(ev,
        crate::events::GameEvent::DamageDealt {
            source: s, target: crate::events::DamageTarget::Player(p), amount: 1.., ..
        } if *s == source && *p == player))
}

/// Damage dealt to `player` this turn, by all sources ("if an opponent was
/// dealt 3 or more damage this turn"). Not the same as the life they lost.
pub fn damage_dealt_to_player_this_turn(state: &GameState, player: PlayerId) -> u32 {
    this_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::DamageDealt {
                target: crate::events::DamageTarget::Player(p), amount, ..
            } if *p == player => Some(*amount),
            _ => None,
        })
        .sum()
}

/// Permanents matching `filter` that left the battlefield this turn, each
/// matched as it last existed there. `you` resolves the filter's controller.
pub fn left_battlefield_this_turn_matching(state: &GameState, filter: &ObjectFilter, you: PlayerId) -> u32 {
    this_turn_events(state).iter().filter(|ev| {
        let crate::events::GameEvent::LeavesBattlefield { object_id, .. } = ev else { return false };
        departed_matches(state, *object_id, filter, you)
    }).count() as u32
}

/// Permanents matching `filter` that `player` sacrificed this turn, each
/// matched as it last existed on the battlefield.
pub fn sacrificed_this_turn_matching(state: &GameState, filter: &ObjectFilter, player: PlayerId) -> u32 {
    this_turn_events(state).iter().filter(|ev| matches!(ev,
        crate::events::GameEvent::Sacrifice { player: p, object_id }
            if *p == player && departed_matches(state, *object_id, filter, player))).count() as u32
}

/// Does `filter` match `id` as it left the battlefield this turn?
fn departed_matches(state: &GameState, id: ObjectId, filter: &ObjectFilter, you: PlayerId) -> bool {
    match state.turn_history.departures.get(&id) {
        Some(o) => filter.matches_in_layer(o, &o.characteristics, state, crate::objects::NULL_OBJECT_ID, you),
        None => state.object_or_lki(id).is_some_and(|o| filter.matches(o, state, you)),
    }
}

/// Was the permanent `id` sacrificed this turn, rather than destroyed or
/// put into the graveyard some other way?
pub fn was_sacrificed_this_turn(state: &GameState, id: ObjectId) -> bool {
    this_turn_events(state).iter().any(|ev| matches!(ev,
        crate::events::GameEvent::Sacrifice { object_id, .. } if *object_id == id))
}

/// How many cards left `player`'s graveyard this turn, for any zone.
pub fn cards_left_graveyard_this_turn(state: &GameState, player: PlayerId) -> u32 {
    let graveyard = crate::zones::Zone::Graveyard(player);
    this_turn_events(state).iter().filter(|ev| matches!(ev,
        crate::events::GameEvent::ZoneChange { from, to, .. } if *from == graveyard && *to != graveyard))
        .count() as u32
}

/// Was a counter of `kind` put on a permanent `player` controlled at that
/// moment this turn, a permanent that entered with one among them (CR 122.6)?
pub fn counter_put_on_permanent_of_this_turn(state: &GameState, kind: crate::types::CounterKind, player: PlayerId) -> bool {
    use crate::events::GameEvent as E;
    let events = this_turn_events(state);
    events.iter().enumerate().any(|(i, ev)| {
        let E::CounterAdded { object_id, kind: k, count: 1.., .. } = ev else { return false };
        if *k != kind { return false; }
        let departed = state.turn_history.departures.get(object_id).map(|o| &**o);
        let Some(o) = departed.or_else(|| state.objects.get(*object_id).filter(|o| o.zone.is_battlefield()))
            else { return false };
        // Whoever controlled it before its next change of control.
        let then = events[i..].iter().find_map(|e| match e {
            E::ControlChanged { object_id: id, old, .. } if id == object_id => Some(*old),
            _ => None,
        });
        then.unwrap_or(o.controller) == player
    })
}

/// For a [`crate::events::GameEvent::CounterAdded`] of this turn: the object it
/// is about, if nothing of `kind` was put on that object earlier in the turn.
pub fn first_counters_this_turn(
    state: &GameState,
    event: &crate::events::GameEvent,
    kind: crate::types::CounterKind,
) -> Option<ObjectId> {
    use crate::events::GameEvent::CounterAdded;
    let put = |e: &crate::events::GameEvent| match e {
        CounterAdded { object_id, kind: k, count: 1.., .. } if *k == kind => Some(*object_id),
        _ => None,
    };
    let id = put(event)?;
    let mut earlier = this_turn_events(state).iter().filter(|e| put(e) == Some(id));
    (earlier.next() == Some(event) && !earlier.any(|e| e == event)).then_some(id)
}

/// Did a permanent matching `filter` that `you` control enter this turn, or
/// attack `player` this turn? (Creepy Crawler: "is afraid of you".)
pub fn entered_or_attacked_this_turn(state: &GameState, filter: &ObjectFilter, you: PlayerId, player: PlayerId) -> bool {
    use crate::events::GameEvent as E;
    entered_this_turn_matching(state, filter, you) > 0
        || this_turn_events(state).iter().any(|ev| matches!(ev,
            E::CreatureAttacks { attacker, defending: crate::combat::DefendingEntity::Player(p) }
                if *p == player && was(state, *attacker, filter, you)))
}

/// Was the attacking creature `id` blocked this turn?
pub fn was_blocked_this_turn(state: &GameState, id: ObjectId) -> bool {
    this_turn_events(state).iter().any(|ev| matches!(ev,
        crate::events::GameEvent::CreatureBlocked { attacker, .. } if *attacker == id))
}

/// How many times the creature `id` has attacked this turn.
pub fn times_attacked_this_turn(state: &GameState, id: ObjectId) -> u32 {
    this_turn_events(state).iter().filter(|ev| matches!(ev,
        crate::events::GameEvent::CreatureAttacks { attacker, .. } if *attacker == id)).count() as u32
}

/// Was the permanent `id` on the battlefield untapped as this turn began?
/// Its first tap or untap since says what it was.
pub fn started_the_turn_untapped(state: &GameState, id: ObjectId) -> bool {
    use crate::events::GameEvent as E;
    if entered_battlefield_this_turn(state, id) { return false; }
    this_turn_events(state).iter()
        .find_map(|ev| match ev {
            E::Tapped { object_id } if *object_id == id => Some(true),
            E::Untapped { object_id } if *object_id == id => Some(false),
            _ => None,
        })
        .unwrap_or_else(|| state.object_or_lki(id).is_some_and(|o| !o.is_tapped()))
}

/// Has nobody more life than `player`? True for each of several who are tied.
pub fn has_the_most_life(state: &GameState, player: PlayerId) -> bool {
    valid(state, player) && state.players.iter().all(|p| !p.is_alive() || p.life <= life(state, player))
}

/// The one player with the highest `score`, or nobody when it is a tie.
pub fn the_player_with_the_most(state: &GameState, score: impl Fn(PlayerId) -> i32) -> Option<PlayerId> {
    let alive = || (0..state.num_players()).filter(|p| state.player(*p).is_alive());
    let top = alive().map(&score).max()?;
    let mut leaders = alive().filter(|p| score(*p) == top);
    leaders.next().filter(|_| leaders.next().is_none())
}

/// The base power of the permanent `id` (CR 208.4b): what its printed or
/// copied value, and the effects that set it, leave it at, before counters
/// and effects that only change it.
pub fn base_power(state: &GameState, id: ObjectId) -> Option<i32> {
    match state.compute_characteristics_through(id, crate::layers::Layer::L7bPTSetting)?.power? {
        crate::types::PtValue::Fixed(n) => Some(n),
        _ => None,
    }
}

/// Did `id` enter the battlefield this turn? Per-object timestamp
/// check ("if ~ entered the battlefield this turn").
pub fn entered_battlefield_this_turn(state: &GameState, id: ObjectId) -> bool {
    this_turn_events(state).iter().any(|ev| matches!(ev,
        crate::events::GameEvent::EntersBattlefield { object_id, .. } if *object_id == id))
}

/// Permanents matching `filter` that entered the battlefield this turn.
/// `you` resolves the filter's controller constraints — "a creature
/// entered the battlefield under your control this turn" =
/// `ObjectFilter::creature().controlled_by(ControllerConstraint::You)`.
/// Each is matched as it entered ([`crate::state::TurnHistory::entries`]):
/// one that has since died or changed controller still counts, and a land
/// that has since become a creature is not a creature that entered.
pub fn entered_this_turn_matching(
    state: &GameState,
    filter: &ObjectFilter,
    you: PlayerId,
) -> u32 {
    this_turn_events(state).iter().filter(|ev| {
        let crate::events::GameEvent::EntersBattlefield { object_id, .. } = ev else { return false };
        match state.turn_history.entries.get(object_id) {
            // The recorded characteristics: `matches` would look the object
            // up again and read what it is now.
            Some(o) => filter.matches_in_layer(
                o, &o.characteristics, state, crate::objects::NULL_OBJECT_ID, you),
            None => state.object_or_lki(*object_id).is_some_and(|o| filter.matches(o, state, you)),
        }
    }).count() as u32
}

/// Events of the turn that JUST ended — the slice between last turn's
/// start marker and this turn's. Empty on turn one. Powers the
/// werewolf transform condition and the CR 726.4 day/night flip.
fn last_turn_events(state: &GameState) -> &[crate::events::GameEvent] {
    let start = state.prev_turn_event_log_start.min(state.event_log.len());
    let end = state.turn_event_log_start.min(state.event_log.len());
    if start > end { return &[]; }
    &state.event_log[start..end]
}

/// Total life `player` lost during the turn before this one. See
/// [`life_lost_this_turn`].
pub fn life_lost_last_turn(state: &GameState, player: PlayerId) -> u32 {
    last_turn_events(state).iter()
        .filter_map(|ev| match ev {
            crate::events::GameEvent::LifeLost { player: p, amount } if *p == player => Some(*amount),
            _ => None,
        })
        .sum()
}

/// Did `attacker` attack `you`, rather than a planeswalker or a battle, during
/// the last turn of theirs that is over?
pub fn attacked_you_during_their_last_turn(state: &GameState, attacker: PlayerId, you: PlayerId) -> bool {
    use crate::events::GameEvent as E;
    let over = &state.event_log[..state.turn_event_log_start.min(state.event_log.len())];
    let Some(began) = over.iter().rposition(|ev| matches!(ev, E::TurnBegins { player, .. } if *player == attacker))
        else { return false };
    over[began + 1..].iter()
        .take_while(|ev| !matches!(ev, E::TurnBegins { .. }))
        .any(|ev| matches!(ev, E::CreatureAttacks {
            defending: crate::combat::DefendingEntity::Player(p), .. } if *p == you))
}

/// Total spells cast last turn by ALL players. `0` is the werewolf
/// front→night transform trigger ("if no spells were cast last turn").
pub fn spells_cast_last_turn_total(state: &GameState) -> u32 {
    last_turn_events(state).iter()
        .filter(|ev| matches!(ev, crate::events::GameEvent::SpellCast { .. }))
        .count() as u32
}

/// The most spells cast by any single player last turn. `>= 2` is the
/// werewolf back→day transform trigger ("if a player cast two or more
/// spells last turn").
pub fn max_spells_by_a_player_last_turn(state: &GameState) -> u32 {
    let mut counts: crate::collections::HashMap<PlayerId, u32> = Default::default();
    let mut max = 0u32;
    for ev in last_turn_events(state) {
        if let crate::events::GameEvent::SpellCast { controller, .. } = ev {
            let c = counts.entry(*controller).or_insert(0);
            *c += 1;
            max = max.max(*c);
        }
    }
    max
}

/// The greatest mana value among battlefield permanents matching `filter`
/// (0 if none). For "the greatest mana value among permanents/artifacts" or
/// "X is the highest mana value …" amounts.
pub fn max_cmc_of(state: &GameState, filter: &ObjectFilter, you: PlayerId) -> u32 {
    ids_matching(state, filter, you).into_iter()
        .filter_map(|id| state.objects.get(id))
        .map(|o| o.characteristics.mana_value())
        .max()
        .unwrap_or(0)
}

/// The greatest power among battlefield permanents matching `filter` (0 if
/// none; negatives clamp via the caller's `.max(0) as u32`). For "equal to the
/// greatest power among …" amounts.
pub fn max_power_of(state: &GameState, filter: &ObjectFilter, you: PlayerId) -> i32 {
    ids_matching(state, filter, you).into_iter()
        .map(|id| power_of(state, id))
        .max()
        .unwrap_or(0)
}

/// The interned name handle of `id` (or `None` if it's gone). Compare two
/// handles for "a creature with the same name" — name equality is symbol
/// equality within one registry. No registry param needed; the handle lives on
/// the object's characteristics.
pub fn name_of(state: &GameState, id: ObjectId) -> Option<crate::types::SmallString> {
    state.objects.get(id).map(|o| o.characteristics.name)
}

/// Number of DISTINCT card types among cards in `player`'s graveyard (delirium —
/// "four or more card types"; "draw for each card type in your graveyard").
/// The count behind [`crate::conditions::delirium`], under the name cards
/// call it by here: nine card types, Kindred among them, and no token.
pub fn distinct_card_types_in_graveyard(state: &GameState, player: PlayerId) -> u32 {
    crate::conditions::graveyard_card_type_count(state, player)
}

/// Number of DISTINCT mana values among battlefield permanents matching `filter`
/// (Lunar Insight-style "for each different mana value"). `you` resolves the
/// filter's controller constraints.
pub fn distinct_mana_values(state: &GameState, filter: &ObjectFilter, you: PlayerId) -> u32 {
    let mut set: crate::collections::HashSet<u32> = Default::default();
    for o in state.objects.objects_in_zone(Zone::Battlefield) {
        if filter.matches(o, state, you) { set.insert(o.characteristics.mana_value()); }
    }
    set.len() as u32
}

/// Number of DISTINCT mana values among cards in `player`'s graveyard
/// matching `filter` — the GRAVEYARD-scoped sibling of
/// [`distinct_mana_values`] (which reads the battlefield). For "draw a
/// card for each different mana value among [nonland] cards in your
/// graveyard" (Sudden Insight / Seasons Past-class). `you` resolves the
/// filter's controller constraints.
pub fn distinct_mana_values_in_graveyard(
    state: &GameState, filter: &ObjectFilter, player: PlayerId, you: PlayerId,
) -> u32 {
    if !valid(state, player) { return 0; }
    let mut set: crate::collections::HashSet<u32> = Default::default();
    for o in state.objects.objects_in_zone(Zone::Graveyard(player)) {
        if filter.matches(o, state, you) { set.insert(o.characteristics.mana_value()); }
    }
    set.len() as u32
}

/// Creatures that died this turn while `player` controlled them (planeswalkers
/// excluded — A1.5cn). The controller-scoped variant of
/// [`creatures_died_this_turn`] — for "for each creature YOU CONTROL that died
/// this turn" (Fresh Meat-class), which the all-player count over-states.
pub fn creatures_died_this_turn_controlled_by(state: &GameState, player: PlayerId) -> u32 {
    if !valid(state, player) { return 0; }
    died_this_turn(state).flatten()
        .filter(|o| o.controller == player && o.is_creature())
        .count() as u32
}

/// The IDs (not just the count) of cards in `player`'s graveyard matching
/// `filter`, stable order — feed into `Effect::ForEach` for "return ALL X from
/// your graveyard" (Wake the Past-class). Sibling of [`graveyard_matching`].
pub fn graveyard_ids_matching(
    state: &GameState, filter: &ObjectFilter, player: PlayerId, you: PlayerId,
) -> Vec<ObjectId> {
    if !valid(state, player) { return Vec::new(); }
    state.objects.objects_in_zone(Zone::Graveyard(player))
        .filter(|o| filter.matches(o, state, you))
        .map(|o| o.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::{Characteristics, GameObject};
    use crate::types::{ColorSet, PtValue, TypeLine};

    fn creature_chars(p: i32, t: i32) -> Characteristics {
        Characteristics {
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    /// Domain counts the basic land types among the lands a player
    /// controls as they are now, as its comment says: a type an effect gave
    /// a land counts, and so does one on a permanent an effect made a land
    /// (roadmap A1.5hd).
    #[test]
    fn domain_counts_the_land_types_lands_have_now() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut reg = CardRegistry::new();
        let forest = reg.interner_mut().intern("Forest");
        let island = reg.interner_mut().intern("Island");
        let mut s = GameState::new(2, 0);
        let land = put(&mut s, Zone::Battlefield, 0,
            Characteristics { types: TypeLine::LAND.into(), ..Default::default() });
        assert_eq!(domain(&s, 0, &reg), 0, "a land with no basic land type");

        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.insert(forest);
        s.add_continuous_effect(ContinuousEffect::add_subtypes(land, land, subtypes, Duration::EndOfTurn));
        assert_eq!(domain(&s, 0, &reg), 1, "which an effect makes a Forest");

        // An artifact printed with a land type is not a land until an
        // effect makes it one.
        let mut printed = crate::types::SubtypeSet::default();
        printed.insert(island);
        let relic = put(&mut s, Zone::Battlefield, 0,
            Characteristics { types: TypeLine::ARTIFACT.into(), subtypes: printed, ..Default::default() });
        assert_eq!(domain(&s, 0, &reg), 1);
        s.add_continuous_effect(ContinuousEffect::add_type(relic, relic, TypeLine::LAND.into(), Duration::EndOfTurn));
        assert_eq!(domain(&s, 0, &reg), 2);
    }

    fn put(state: &mut GameState, zone: Zone, owner: PlayerId,
           chars: Characteristics) -> ObjectId {
        let id = state.allocate_object_id();
        let mut o = GameObject::new(id, owner, zone, 0, chars);
        o.controller = owner;
        state.objects.insert(o);
        id
    }

    #[test]
    fn count_and_ids_matching_filter_the_battlefield() {
        let mut s = GameState::new(2, 0);
        put(&mut s, Zone::Battlefield, 0, creature_chars(2, 2));
        put(&mut s, Zone::Battlefield, 0, creature_chars(4, 4));
        // A non-creature permanent: should not match a creature filter.
        let land = Characteristics {
            types: TypeLine::LAND.into(), ..Default::default()
        };
        put(&mut s, Zone::Battlefield, 1, land);
        let f = ObjectFilter::creature();
        assert_eq!(count_matching(&s, &f, 0), 2);
        assert_eq!(ids_matching(&s, &f, 0).len(), 2);
        // "Creatures you control" — controller constraint resolved
        // against `you`.
        let yours = ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        assert_eq!(count_matching(&s, &yours, 0), 2);
        assert_eq!(count_matching(&s, &yours, 1), 0);
    }

    #[test]
    fn devotion_counts_colored_pips_among_your_permanents() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let with_cost = |cost: &str| Characteristics {
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: TypeLine::CREATURE.into(),
            ..Default::default()
        };
        // You control: {G}{G} (2 green pips), {1}{G} (1 green pip),
        // {W}{U} (0 green). Opponent controls {G}{G} (doesn't count).
        put(&mut s, Zone::Battlefield, 0, with_cost("{G}{G}"));
        put(&mut s, Zone::Battlefield, 0, with_cost("{1}{G}"));
        put(&mut s, Zone::Battlefield, 0, with_cost("{W}{U}"));
        put(&mut s, Zone::Battlefield, 1, with_cost("{G}{G}"));

        assert_eq!(devotion(&s, 0, ColorSet::green()), 3,
            "2 + 1 green pips among your permanents (opponent's excluded)");
        assert_eq!(devotion(&s, 0, ColorSet::white()), 1);
        // Devotion to white-or-blue counts each qualifying symbol once.
        assert_eq!(devotion(&s, 0, ColorSet::white() | ColorSet::blue()), 2);
        assert_eq!(devotion(&s, 0, ColorSet::red()), 0);
        assert_eq!(devotion(&s, 99, ColorSet::green()), 0, "invalid player → 0");
    }

    #[test]
    fn devotion_counts_hybrid_pips_for_each_named_color() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        // A {G/W} hybrid pip counts for green devotion AND white devotion.
        put(&mut s, Zone::Battlefield, 0, Characteristics {
            mana_cost: Some(ManaCost::parse("{G/W}").unwrap()),
            types: TypeLine::CREATURE.into(),
            ..Default::default()
        });
        assert_eq!(devotion(&s, 0, ColorSet::green()), 1);
        assert_eq!(devotion(&s, 0, ColorSet::white()), 1);
        assert_eq!(devotion(&s, 0, ColorSet::black()), 0);
    }

    #[test]
    fn power_toughness_of_missing_is_zero() {
        let mut s = GameState::new(2, 0);
        let c = put(&mut s, Zone::Battlefield, 0, creature_chars(3, 5));
        assert_eq!(power_of(&s, c), 3);
        assert_eq!(toughness_of(&s, c), 5);
        assert_eq!(power_of(&s, 9999), 0);
        assert_eq!(toughness_of(&s, 9999), 0);
    }

    #[test]
    fn zone_sizes_and_life_are_total() {
        let mut s = GameState::new(2, 0);
        put(&mut s, Zone::Hand(0), 0, creature_chars(1, 1));
        put(&mut s, Zone::Hand(0), 0, creature_chars(1, 1));
        put(&mut s, Zone::Graveyard(0), 0, creature_chars(1, 1));
        assert_eq!(hand_size(&s, 0), 2);
        assert_eq!(graveyard_size(&s, 0), 1);
        assert_eq!(library_size(&s, 0), 0);
        assert_eq!(life(&s, 0), s.player(0).life);
        // Out-of-range player: neutral, never panics.
        assert_eq!(hand_size(&s, 99), 0);
        assert_eq!(life(&s, 99), 0);
        assert_eq!(library_size(&s, 99), 0);
    }

    #[test]
    fn subtype_filter_resolves_or_matches_nothing() {
        use crate::registry::CardRegistry;
        let mut reg = CardRegistry::new();
        let goblin = reg.interner_mut().intern("Goblin");
        let mut s = GameState::new(2, 0);
        let mut gob = creature_chars(1, 1);
        gob.subtypes.0.insert(goblin);
        put(&mut s, Zone::Battlefield, 0, gob);
        put(&mut s, Zone::Battlefield, 0, creature_chars(2, 2)); // no subtype
        let f = subtype_filter(&reg, "Goblin");
        assert_eq!(count_matching(&s, &f, 0), 1);
        // Never-interned subtype ⇒ matches nothing, no panic.
        let none = subtype_filter(&reg, "Eldrazi");
        assert_eq!(count_matching(&s, &none, 0), 0);
    }

    #[test]
    fn numeric_builders_narrow_the_set() {
        let mut s = GameState::new(2, 0);
        let mut big = creature_chars(5, 5);
        big.mana_cost = Some(crate::mana::ManaCost::parse("{4}{G}").unwrap());
        put(&mut s, Zone::Battlefield, 0, big);
        let mut small = creature_chars(1, 1);
        small.mana_cost = Some(crate::mana::ManaCost::parse("{G}").unwrap());
        put(&mut s, Zone::Battlefield, 0, small);
        assert_eq!(
            count_matching(&s, &ObjectFilter::creature().with_max_cmc(2), 0), 1);
        assert_eq!(
            count_matching(&s, &ObjectFilter::creature().with_min_power(3), 0), 1);
    }

    #[test]
    fn color_exclusion_and_tap_filters() {
        let mut s = GameState::new(2, 0);
        // green creature (creature_chars uses ColorSet::green)
        let g = put(&mut s, Zone::Battlefield, 0, creature_chars(2, 2));
        let mut blk = creature_chars(2, 2);
        blk.colors = crate::types::ColorSet::black();
        put(&mut s, Zone::Battlefield, 0, blk);
        // "noncolorless... nonblack creature" → only the green one
        let nonblack = ObjectFilter::creature()
            .without_colors(crate::types::ColorSet::black());
        assert_eq!(count_matching(&s, &nonblack, 0), 1);
        // tap the green one; "tapped creature" matches just it
        s.objects.get_mut(g).unwrap().tap();
        assert_eq!(
            count_matching(&s, &ObjectFilter::creature().tapped_only(), 0), 1);
        assert_eq!(
            count_matching(&s, &ObjectFilter::creature().untapped_only(), 0), 1);
    }

    #[test]
    fn target_controller_reads_object_else_default() {
        let mut s = GameState::new(2, 0);
        let c = put(&mut s, Zone::Battlefield, 1, creature_chars(1, 1));
        assert_eq!(target_controller(&s, c, 0), 1);
        assert_eq!(target_controller(&s, 9999, 0), 0,
            "missing object → falls back to default");
    }

    #[test]
    fn player_lists_for_each_player_effects() {
        let s = GameState::new(3, 0);
        assert_eq!(all_players(&s), vec![0, 1, 2]);
        assert_eq!(opponents(&s, 1), vec![0, 2]);
        assert_eq!(opponents(&s, 0), vec![1, 2]);
    }

    #[test]
    fn graveyard_matching_respects_filter() {
        let mut s = GameState::new(2, 0);
        put(&mut s, Zone::Graveyard(0), 0, creature_chars(2, 2));
        let inst = Characteristics {
            types: TypeLine::INSTANT.into(), ..Default::default()
        };
        put(&mut s, Zone::Graveyard(0), 0, inst);
        assert_eq!(
            graveyard_matching(&s, &ObjectFilter::creature(), 0, 0), 1);
        assert_eq!(graveyard_size(&s, 0), 2);
    }

    // --- per-turn counters (Phase A #6) -----------------------------

    #[test]
    fn this_turn_slice_respects_cursor() {
        let mut s = GameState::new(2, 0);
        // Pre-turn event (e.g. from setup).
        s.emit(crate::events::GameEvent::DrawCard {
            player: 0, object_id: 1 });
        // Bump the cursor as if a new turn began.
        s.turn_event_log_start = s.event_log.len();
        s.emit(crate::events::GameEvent::DrawCard {
            player: 0, object_id: 2 });
        s.emit(crate::events::GameEvent::DrawCard {
            player: 0, object_id: 3 });
        s.emit(crate::events::GameEvent::DrawCard {
            player: 1, object_id: 4 });
        assert_eq!(cards_drawn_this_turn(&s, 0), 2,
            "pre-turn draw is excluded; both this-turn draws by p0 count");
        assert_eq!(cards_drawn_this_turn(&s, 1), 1);
    }

    #[test]
    fn source_counter_count_reads_the_source_object() {
        use crate::types::CounterKind;
        let mut s = GameState::new(2, 0);
        let src = put(&mut s, Zone::Battlefield, 0, Characteristics::default());
        let lore = CounterKind::Lore;
        assert_eq!(source_counter_count(&s, src, lore), 0);
        s.objects.get_mut(src).unwrap().add_counters(lore, 3);
        assert_eq!(source_counter_count(&s, src, lore), 3);
        // Other kinds are independent; absent source → 0.
        assert_eq!(source_counter_count(&s, src, CounterKind::PlusOnePlusOne), 0);
        assert_eq!(source_counter_count(&s, 99_999, lore), 0);
    }

    #[test]
    fn cards_discarded_this_turn_counts_per_player() {
        let mut s = GameState::new(2, 0);
        s.turn_event_log_start = 0;
        s.emit(crate::events::GameEvent::Discarded {
            player: 0, object_id: 1 });
        s.emit(crate::events::GameEvent::Discarded {
            player: 0, object_id: 2 });
        assert_eq!(cards_discarded_this_turn(&s, 0), 2);
        assert_eq!(cards_discarded_this_turn(&s, 1), 0);
    }

    #[test]
    fn creatures_of_subtype_died_this_turn_via_lki() {
        // The dying creature has typically left the battlefield by the
        // time the resolver runs — we must read characteristics from
        // LKI. Set up two dies events: one with the subtype, one without.
        let mut s = GameState::new(2, 0);
        let mut reg = CardRegistry::new();
        let zubera = reg.interner_mut().intern("Zubera");
        let _ = reg.interner_mut().intern("Goblin"); // ensure interned

        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.0.insert(zubera);
        let zubera_chars = Characteristics {
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        let goblin_chars = creature_chars(2, 2); // no Zubera subtype

        // Materialize the creatures, then move them into LKI to mimic
        // post-death state.
        let z1 = put(&mut s, Zone::Battlefield, 0, zubera_chars.clone());
        let z2 = put(&mut s, Zone::Battlefield, 0, zubera_chars);
        let g  = put(&mut s, Zone::Battlefield, 0, goblin_chars);
        // Snapshot into LKI before they 'die'.
        for id in [z1, z2, g] {
            let obj = s.objects.get(id).unwrap().clone();
            s.lki.insert(id, obj);
        }
        s.turn_event_log_start = 0;
        s.emit(crate::events::GameEvent::Dies { object_id: z1 });
        s.emit(crate::events::GameEvent::Dies { object_id: z2 });
        s.emit(crate::events::GameEvent::Dies { object_id: g });

        assert_eq!(creatures_of_subtype_died_this_turn(&s, &reg, "Zubera"), 2);
        assert_eq!(creatures_of_subtype_died_this_turn(&s, &reg, "Goblin"), 0,
            "the Goblin object had no subtype set in this helper test");
        // Unknown subtype (never interned) -> 0.
        assert_eq!(creatures_of_subtype_died_this_turn(&s, &reg, "Sliver"), 0);

        // CR 702.73a: a Changeling was every creature type, and no other.
        let _ = reg.interner_mut().intern("Forest");
        let mut every = creature_chars(1, 1);
        every.every_creature_type = true;
        let c = put(&mut s, Zone::Battlefield, 0, every);
        let obj = s.objects.get(c).unwrap().clone();
        s.lki.insert(c, obj);
        s.emit(crate::events::GameEvent::Dies { object_id: c });
        assert_eq!(creatures_of_subtype_died_this_turn(&s, &reg, "Zubera"), 3);
        assert_eq!(creatures_of_subtype_died_this_turn(&s, &reg, "Forest"), 0);
    }

    // --- Tier 1 accessors -------------------------------------------------

    #[test]
    fn name_of_returns_the_interned_handle_for_same_name_matching() {
        use crate::registry::CardRegistry;
        let mut reg = CardRegistry::new();
        let llanowar = reg.interner_mut().intern("Llanowar Elves");
        let mut s = GameState::new(2, 0);
        let named = Characteristics {
            name: llanowar, types: TypeLine::CREATURE.into(),
            ..Default::default()
        };
        let id = put(&mut s, Zone::Battlefield, 0, named);
        // Two objects of the same name share one handle ⇒ name equality is
        // handle equality (Doubling Chant-class "same name" matching).
        let id2 = put(&mut s, Zone::Library(0), 0, Characteristics {
            name: llanowar, ..Default::default()
        });
        assert_eq!(name_of(&s, id), Some(llanowar));
        assert_eq!(name_of(&s, id), name_of(&s, id2));
        assert_eq!(name_of(&s, 99_999), None, "absent object → None, no panic");
    }

    #[test]
    fn distinct_card_types_in_graveyard_counts_categories_once() {
        let mut s = GameState::new(2, 0);
        let chars = |tl: TypeLine| Characteristics { types: tl, ..Default::default() };
        // Two creatures (one category), one instant, one land ⇒ 3 distinct.
        put(&mut s, Zone::Graveyard(0), 0, chars(TypeLine::CREATURE.into()));
        put(&mut s, Zone::Graveyard(0), 0, chars(TypeLine::CREATURE.into()));
        put(&mut s, Zone::Graveyard(0), 0, chars(TypeLine::INSTANT.into()));
        put(&mut s, Zone::Graveyard(0), 0, chars(TypeLine::LAND.into()));
        // A multi-type card contributes each of its categories.
        put(&mut s, Zone::Graveyard(0), 0, chars(
            TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)));
        // Opponent's graveyard is independent.
        put(&mut s, Zone::Graveyard(1), 1, chars(TypeLine::SORCERY.into()));
        assert_eq!(distinct_card_types_in_graveyard(&s, 0), 4,
            "creature + instant + land + artifact");
        assert_eq!(distinct_card_types_in_graveyard(&s, 1), 1);
        assert_eq!(distinct_card_types_in_graveyard(&s, 99), 0, "invalid → 0");
        // Kindred is a card type (CR 300.1): a kindred sorcery is two, and
        // the sorcery was there already. It was left out of this count, and
        // 31 cards have had the type since A1.5fr (A1.5ga).
        put(&mut s, Zone::Graveyard(1), 1, chars(TypeLine(TypeLine::KINDRED | TypeLine::SORCERY)));
        assert_eq!(distinct_card_types_in_graveyard(&s, 1), 2, "sorcery + kindred");
        assert_eq!(crate::conditions::graveyard_card_type_count(&s, 1), 2, "one count under two names");
        // A token is not a card (CR 111.6).
        let token = put(&mut s, Zone::Graveyard(1), 1, chars(TypeLine::CREATURE.into()));
        s.objects.get_mut(token).unwrap().is_token = true;
        assert_eq!(distinct_card_types_in_graveyard(&s, 1), 2, "a token in a graveyard is not counted");
    }

    #[test]
    fn distinct_mana_values_dedupes_across_matching_permanents() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let cre = |cost: &str| Characteristics {
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: TypeLine::CREATURE.into(),
            ..Default::default()
        };
        // mv 1, 2, 3, and a duplicate mv 1 ⇒ 3 distinct.
        put(&mut s, Zone::Battlefield, 0, cre("{G}"));
        put(&mut s, Zone::Battlefield, 0, cre("{1}{G}"));
        put(&mut s, Zone::Battlefield, 0, cre("{2}{G}"));
        put(&mut s, Zone::Battlefield, 0, cre("{W}"));
        // A land (no cost ⇒ mv 0) is excluded by the creature filter.
        put(&mut s, Zone::Battlefield, 0, Characteristics {
            types: TypeLine::LAND.into(), ..Default::default() });
        assert_eq!(distinct_mana_values(&s, &ObjectFilter::creature(), 0), 3);
    }

    #[test]
    fn distinct_mana_values_in_graveyard_reads_the_graveyard() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let gy = |cost: &str, land: bool| Characteristics {
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: if land { TypeLine::LAND.into() } else { TypeLine::INSTANT.into() },
            ..Default::default()
        };
        // p0 graveyard: mv 1, 2, 1 (dup), + a land (excluded by nonland).
        put(&mut s, Zone::Graveyard(0), 0, gy("{R}", false));
        put(&mut s, Zone::Graveyard(0), 0, gy("{1}{R}", false));
        put(&mut s, Zone::Graveyard(0), 0, gy("{G}", false));
        put(&mut s, Zone::Graveyard(0), 0, gy("{2}{G}{G}", true)); // land
        // Battlefield card must NOT count (this reads the graveyard).
        put(&mut s, Zone::Battlefield, 0, gy("{5}", false));
        let nonland = ObjectFilter::new().without_types(TypeLine::LAND.into());
        assert_eq!(
            distinct_mana_values_in_graveyard(&s, &nonland, 0, 0), 2,
            "distinct mv {{1,2}} among nonland graveyard cards");
        assert_eq!(
            distinct_mana_values_in_graveyard(&s, &nonland, 99, 0), 0,
            "invalid player → 0");
    }

    #[test]
    fn creatures_died_controlled_by_is_per_controller() {
        let mut s = GameState::new(2, 0);
        // p0 controls two dying creatures, p1 controls one.
        let a = put(&mut s, Zone::Battlefield, 0, creature_chars(1, 1));
        let b = put(&mut s, Zone::Battlefield, 0, creature_chars(1, 1));
        let c = put(&mut s, Zone::Battlefield, 1, creature_chars(1, 1));
        // Snapshot into LKI to mimic post-death lookup.
        for id in [a, b, c] {
            let obj = s.objects.get(id).unwrap().clone();
            s.lki.insert(id, obj);
        }
        s.turn_event_log_start = 0;
        s.emit(crate::events::GameEvent::Dies { object_id: a });
        s.emit(crate::events::GameEvent::Dies { object_id: b });
        s.emit(crate::events::GameEvent::Dies { object_id: c });
        assert_eq!(creatures_died_this_turn_controlled_by(&s, 0), 2,
            "Fresh Meat-class: only creatures YOU controlled");
        assert_eq!(creatures_died_this_turn_controlled_by(&s, 1), 1);
        // The all-player count is the (larger) sum.
        assert_eq!(creatures_died_this_turn(&s), 3);
        assert_eq!(creatures_died_this_turn_controlled_by(&s, 99), 0);
    }

    #[test]
    fn graveyard_ids_matching_returns_the_matching_ids() {
        let mut s = GameState::new(2, 0);
        let cre = put(&mut s, Zone::Graveyard(0), 0, creature_chars(2, 2));
        put(&mut s, Zone::Graveyard(0), 0, Characteristics {
            types: TypeLine::INSTANT.into(), ..Default::default() });
        let ids = graveyard_ids_matching(&s, &ObjectFilter::creature(), 0, 0);
        assert_eq!(ids, vec![cre], "only the creature card's id");
        // Count and id-list agree.
        assert_eq!(ids.len() as u32,
            graveyard_matching(&s, &ObjectFilter::creature(), 0, 0));
        assert!(graveyard_ids_matching(&s, &ObjectFilter::creature(), 99, 0).is_empty());
    }

    /// A1.5es: the engine's own tokens carry their artifact type, so "a
    /// Treasure" is a subtype filter like any other, and a permanent that is
    /// a Food by its own type line is a Food too.
    #[test]
    fn commodity_subtype_filter_matches_by_subtype() {
        use crate::registry::CardRegistry;
        use crate::effects::{CommodityToken, Effect};
        let reg = CardRegistry::new(); // no cards interned — works anyway
        let mut s = GameState::new(2, 0);
        let art = || Characteristics {
            types: TypeLine::ARTIFACT.into(), ..Default::default() };
        Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Treasure, count: 1 }
            .execute(&mut s);
        Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Clue, count: 1 }
            .execute(&mut s);
        put(&mut s, Zone::Battlefield, 0, art()); // plain artifact
        // A card that is a Food, not a token.
        let mut cookie = art();
        cookie.subtypes.0.insert(CommodityToken::Food.subtype());
        let cookie = put(&mut s, Zone::Battlefield, 0, cookie);

        assert_eq!(count_matching(&s, &subtype_filter(&reg, "Treasure"), 0), 1);
        assert_eq!(count_matching(&s, &subtype_filter(&reg, "Clue"), 0), 1);
        assert_eq!(ids_matching(&s, &subtype_filter(&reg, "Food"), 0), vec![cookie]);
        assert_eq!(count_matching(&s, &subtype_filter(&reg, "Blood"), 0), 0);
        let treasure = ids_matching(&s, &subtype_filter(&reg, "Treasure"), 0)[0];
        let o = s.objects.get(treasure).unwrap();
        assert_eq!(o.commodity, Some(CommodityToken::Treasure));
        assert_eq!(reg.interner().resolve(o.characteristics.name), Some("Treasure"));
        // The builder is the same filter.
        assert_eq!(
            ids_matching(&s, &ObjectFilter::permanent().commodity_kind(CommodityToken::Food), 0),
            vec![cookie]);
    }

    /// "The sacrificed creature's mana value" and "if it was red" ask about
    /// the permanent as it last existed on the battlefield (CR 608.2h), with
    /// the color and type an effect gave it.
    #[test]
    fn a_permanent_that_left_is_asked_about_as_it_was() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let id = put(&mut s, Zone::Battlefield, 0, Characteristics {
            mana_cost: Some(ManaCost::parse("{2}{G}").unwrap()), ..creature_chars(2, 2) });
        s.add_continuous_effect(ContinuousEffect::set_color(id, id, ColorSet::red(), Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::ARTIFACT.into(), Duration::EndOfTurn));
        let asked = |s: &GameState| [
            ObjectFilter::creature(),
            ObjectFilter::creature().with_colors(ColorSet::red()),
            ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
            ObjectFilter::creature().with_colors(ColorSet::green()),
            ObjectFilter::permanent().with_types(TypeLine::LAND.into()),
        ].map(|f| was(s, id, &f, 0));
        let expected = [true, true, true, false, false];
        assert_eq!((asked(&s), mana_value_of(&s, id)), (expected, 3));
        s.move_object_to_zone(id, Zone::Graveyard(0), crate::events::MoveCause::Cost).unwrap();
        assert!(s.objects.get(id).is_none(), "a card in the graveyard is another object");
        assert_eq!((asked(&s), mana_value_of(&s, id)), (expected, 3));
        // An empty cost leaves nothing to ask about.
        let nothing = crate::objects::NULL_OBJECT_ID;
        assert!(!was(&s, nothing, &ObjectFilter::creature(), 0));
        assert_eq!(mana_value_of(&s, nothing), 0);
    }
}
