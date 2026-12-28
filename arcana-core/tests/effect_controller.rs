// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A continuous effect keeps its own controller (A1.5lz).
//!
//! Every reader that turns an effect's "you" into a player used to ask the
//! effect's source. Here each of them is asked about an effect a spell of
//! player 0's made and whose source has since left the arena, as a resolved
//! spell does (CR 400.7): the effect still names player 0.

use arcana_core::actions::Action;
use arcana_core::combat::DefendingEntity;
use arcana_core::effects::{Effect, EmblemDefinition, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration, MaxHandSizeMod};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
    GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

fn creature_chars() -> Characteristics {
    Characteristics {
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }
}

fn creature(s: &mut GameState, player: PlayerId) -> ObjectId {
    let id = s.allocate_object_id();
    let mut obj = GameObject::new(id, player, Zone::Battlefield, 1, creature_chars());
    obj.controller = player;
    s.objects.insert(obj);
    id
}

struct Table {
    s: GameState,
    /// The object the effect names as its source.
    source: ObjectId,
    mine: ObjectId,
    theirs: ObjectId,
}

/// Player 0's main phase, a creature each, and one more object of player
/// 0's to be the source.
fn table() -> Table {
    let mut s = GameState::new(2, 0);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let mine = creature(&mut s, 0);
    let theirs = creature(&mut s, 1);
    let source = creature(&mut s, 0);
    Table { s, source, mine, theirs }
}

/// As a spell or ability of `resolver`'s resolves, it makes `effect`.
fn made_by(t: &mut Table, resolver: PlayerId, effect: ContinuousEffect) {
    t.s.currently_resolving_controller = Some(resolver);
    t.s.add_continuous_effect(effect);
    t.s.currently_resolving_controller = None;
}

fn you() -> ObjectFilter { ObjectFilter::creature().controlled_by(ControllerConstraint::You) }
fn opponents() -> ObjectFilter { ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent) }

fn nothing(_: &GameState, _: &ActivationContext, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn gain_a_life(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 1 }]
}

const TURN: Duration = Duration::EndOfTurn;

type Build = fn(ObjectId) -> ContinuousEffect;
type Ask = fn(&Table) -> bool;

/// Each reader: the effect a spell of player 0's makes, and whether the
/// reader answers for player 0 and not for player 1.
fn readers() -> Vec<(&'static str, Build, Ask)> {
    vec![
        ("cant_block", |src| ContinuousEffect::filtered_cant_block(src, opponents(), TURN),
            |t| t.s.cant_block(t.theirs) && !t.s.cant_block(t.mine)),
        ("cant_attack", |src| ContinuousEffect::filtered_cant_attack(src, opponents(), TURN),
            |t| t.s.cant_attack(t.theirs) && !t.s.cant_attack(t.mine)),
        ("must_attack", |src| ContinuousEffect::filtered_must_attack(src, opponents(), TURN),
            |t| t.s.must_attack(t.theirs) && !t.s.must_attack(t.mine)),
        ("skips_untap", |src| ContinuousEffect::filtered_dont_untap(src, opponents(), TURN),
            |t| t.s.skips_untap(t.theirs) && !t.s.skips_untap(t.mine)),
        ("untaps_in_others_untap_step", |src| ContinuousEffect::untap_in_others_untap_step(src, you(), TURN),
            |t| {
                let mut s = t.s.clone();
                s.turn.active_player = 1;
                s.untaps_in_others_untap_step(t.mine) && !s.untaps_in_others_untap_step(t.theirs)
            }),
        ("untap_caps", |src| ContinuousEffect::untap_cap(src, ObjectFilter::creature(), 1, TURN),
            |t| t.s.untap_caps().iter().map(|c| c.3).collect::<Vec<_>>() == [0]),
        ("effective_max_hand_size", |src| ContinuousEffect::max_hand_size(src, MaxHandSizeMod::NoMaximum, TURN),
            |t| t.s.effective_max_hand_size(0) == usize::MAX && t.s.effective_max_hand_size(1) != usize::MAX),
        ("can_cast_as_though_flash", |src| ContinuousEffect::cast_as_though_flash(src, ObjectFilter::default(), TURN),
            |t| {
                let spell = t.s.objects.get(t.mine).unwrap();
                t.s.can_cast_as_though_flash(spell, 0) && !t.s.can_cast_as_though_flash(spell, 1)
            }),
        ("spell_cast_limit_reached", |src| ContinuousEffect::spell_cast_limit(
                src, ObjectFilter::default(), ControllerConstraint::Opponent, 0, TURN),
            |t| {
                let spell = t.s.objects.get(t.mine).unwrap();
                t.s.spell_cast_limit_reached(spell, 1) && !t.s.spell_cast_limit_reached(spell, 0)
            }),
        ("can_play_from_top_of_library", |src| ContinuousEffect::play_from_top_of_library(src, TURN),
            |t| t.s.can_play_from_top_of_library(0) && !t.s.can_play_from_top_of_library(1)),
        ("spell_cost_delta", |src| ContinuousEffect::spell_cost_modifier(
                src, ObjectFilter::default(), ControllerConstraint::You, -1, TURN),
            |t| t.s.spell_cost_delta(&creature_chars(), 0) == -1 && t.s.spell_cost_delta(&creature_chars(), 1) == 0),
        ("ability_cost_delta", |src| ContinuousEffect::ability_cost_modifier(src, you(), -1, TURN),
            |t| t.s.ability_cost_delta(t.mine, false) == -1 && t.s.ability_cost_delta(t.theirs, false) == 0),
        ("attack_tax_total", |src| ContinuousEffect::attack_tax(src, 2, TURN),
            |t| t.s.attack_tax_total(0) == 2 && t.s.attack_tax_total(1) == 0),
        ("granted_activated_for", |src| ContinuousEffect::filtered_grant_activated(src, you(), ActivatedAbilityDef {
                text: "{T}: Nothing.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: nothing,
            }, TURN),
            |t| t.s.granted_activated_for(t.mine).len() == 1 && t.s.granted_activated_for(t.theirs).is_empty()),
        ("block_constraints", |src| ContinuousEffect::filtered_max_blockers(src, you(), 1, TURN),
            |t| t.s.block_constraints(t.mine).max_blockers == Some(1)
                && t.s.block_constraints(t.theirs).max_blockers.is_none()),
        ("the layers, a filtered pump", |src| ContinuousEffect::filtered_pump(src, you(), 1, 1, TURN),
            |t| t.s.computed_power(t.mine) == Some(3) && t.s.computed_power(t.theirs) == Some(2)),
        ("the layers, a filtered keyword", |src| ContinuousEffect::filtered_keyword(src, you(), KeywordAbility::Flying, TURN),
            |t| t.s.has_keyword(t.mine, &KeywordAbility::Flying) && !t.s.has_keyword(t.theirs, &KeywordAbility::Flying)),
        ("the layers, a count", |src| ContinuousEffect::filtered_pump_per_match(
                src, ObjectFilter::creature(), opponents(), 1, 0, TURN),
            // One creature of player 1's, so +1.
            |t| t.s.computed_power(t.mine) == Some(3)),
        ("a granted trigger", |src| ContinuousEffect::filtered_grant_triggered(src, you(), TriggeredAbilityDef {
                id: GRANTED_TRIGGER_ID_BASE + 40,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: gain_a_life,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }, TURN),
            |t| {
                let r = CardRegistry::new();
                let mut s = t.s.clone();
                let life = [s.player(0).life, s.player(1).life];
                for (attacker, defender) in [(t.mine, 1), (t.theirs, 0)] {
                    s.emit(GameEvent::CreatureAttacks { attacker, defending: DefendingEntity::Player(defender) });
                }
                s = step(s, Action::PassPriority, &r).0;
                for _ in 0..8 {
                    if s.stack.is_empty() { break; }
                    s = step(s, Action::PassPriority, &r).0;
                }
                [s.player(0).life, s.player(1).life] == [life[0] + 1, life[1]]
            }),
    ]
}

/// The effect of a spell that has left the stack as a new object.
#[test]
fn every_reader_answers_for_a_spell_that_has_gone() {
    let mut wrong = Vec::new();
    for (name, build, ask) in readers() {
        let mut t = table();
        let effect = build(t.source);
        made_by(&mut t, 0, effect);
        if !ask(&t) { wrong.push(format!("{name}: wrong while the source is there")); }
        t.s.objects.remove(t.source);
        if !ask(&t) { wrong.push(format!("{name}: wrong once the source has gone")); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// The effect of an ability that has resolved is the player's who
/// controlled the ability then, whoever has its source now.
#[test]
fn every_reader_answers_for_the_resolver_when_the_source_changes_hands() {
    let mut wrong = Vec::new();
    for (name, build, ask) in readers() {
        let mut t = table();
        // The source is an object neither player's creatures are counted
        // with: it goes to player 1 and stays out of the filters' way.
        t.s.objects.get_mut(t.source).unwrap().characteristics.types = TypeLine::ARTIFACT.into();
        let effect = build(t.source);
        made_by(&mut t, 0, effect);
        t.s.objects.get_mut(t.source).unwrap().controller = 1;
        if !ask(&t) { wrong.push(name); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A static ability's effect is its source's controller's at every moment
/// (CR 611.3a), by whatever road it was installed: a duration bound to the
/// source keeps no controller, even when a trigger installs it.
#[test]
fn an_effect_bound_to_its_source_follows_the_source() {
    let mut t = table();
    let effect = ContinuousEffect::filtered_cant_block(t.source, opponents(), Duration::WhileSourceOnBattlefield);
    made_by(&mut t, 0, effect);
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_block(id)), [false, true]);
    t.s.objects.get_mut(t.source).unwrap().controller = 1;
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_block(id)), [true, false]);
}

/// An emblem's effect is the emblem's controller's, whoever controlled the
/// ability that made the emblem: here player 0's ability gives player 1 one.
#[test]
fn an_emblems_effect_is_its_controllers() {
    let mut t = table();
    let name = t.s.objects.get(t.mine).unwrap().characteristics.name;
    t.s.currently_resolving_controller = Some(0);
    Effect::CreateEmblem {
        controller: 1,
        emblem: EmblemDefinition {
            name,
            statics: vec![ContinuousEffect::filtered_pump(NULL_OBJECT_ID, you(), 1, 1, Duration::Permanent)],
            abilities: Vec::new(),
        },
    }.execute(&mut t.s);
    t.s.currently_resolving_controller = None;
    assert_eq!([t.mine, t.theirs].map(|id| t.s.computed_power(id)), [Some(2), Some(3)]);
}

/// An effect added outside any resolution has only its source to ask, as
/// before.
#[test]
fn an_effect_added_outside_resolution_asks_its_source() {
    let mut t = table();
    t.s.add_continuous_effect(ContinuousEffect::filtered_cant_block(t.source, opponents(), TURN));
    assert_eq!(t.s.effect_controller(&t.s.continuous_effects[0]), Some(0));
    t.s.objects.get_mut(t.source).unwrap().controller = 1;
    assert_eq!(t.s.effect_controller(&t.s.continuous_effects[0]), Some(1));
    t.s.objects.remove(t.source);
    assert_eq!(t.s.effect_controller(&t.s.continuous_effects[0]), None);
}

/// Two effects of two players' spells, each kept apart, and the first gone
/// at cleanup without disturbing the second.
#[test]
fn each_effect_keeps_its_own_controller_until_it_ends() {
    let mut t = table();
    let turn = ContinuousEffect::filtered_cant_block(t.source, opponents(), TURN);
    let longer = ContinuousEffect::filtered_cant_attack(t.source, opponents(), Duration::UntilYourNextTurn(1));
    made_by(&mut t, 0, turn);
    made_by(&mut t, 1, longer);
    t.s.objects.remove(t.source);
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_block(id)), [false, true]);
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_attack(id)), [true, false]);
    t.s.expire_end_of_turn_effects();
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_block(id)), [false, false]);
    assert_eq!([t.mine, t.theirs].map(|id| t.s.cant_attack(id)), [true, false]);
    t.s.expire_until_next_turn_effects(1);
    assert!(t.s.continuous_effects.is_empty());
}
