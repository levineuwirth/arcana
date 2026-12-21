// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5dx: what the game remembers of the spells cast this turn.
//!
//! A spell that has left the stack was still cast this turn. Before, the count
//! looked each one up among the last-known snapshots, which are dropped at the
//! next sweep after the stack empties, so Rule of Law let a second spell
//! through once anything else had happened. The count is also one player's: "your second spell each
//! turn" does not count an opponent's.

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const X_SPELL: &str = "Test X Spell";
const CREATURE: &str = "Test Creature";
const CHANGELING: &str = "Test Changeling";

fn nothing(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::bbd::sentinel_tower::register,
        arcana_cards::clu::thunder_drake::register,
        arcana_cards::dmr::storm_entity::register,
        arcana_cards::m20::nightpack_ambusher::register,
        arcana_cards::m20::rule_of_law::register,
        arcana_cards::rvr::arclight_phoenix::register,
        arcana_cards::soc::monologue_tax::register,
    ] {
        register(&mut reg);
    }
    for (name, cost, types) in [
        (INSTANT, "{0}", TypeLine::INSTANT),
        (X_SPELL, "{X}", TypeLine::INSTANT),
        (CREATURE, "{0}", TypeLine::CREATURE),
        (CHANGELING, "{0}", TypeLine::CREATURE),
    ] {
        let sym = reg.interner_mut().intern(name);
        let card = CardDefinition::new(sym, Characteristics {
            name: sym,
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: types.into(),
            keywords: if name == CHANGELING { vec![KeywordAbility::Changeling] } else { Vec::new() },
            power: (types == TypeLine::CREATURE).then_some(arcana_core::types::PtValue::Fixed(1)),
            toughness: (types == TypeLine::CREATURE).then_some(arcana_core::types::PtValue::Fixed(1)),
            ..Default::default()
        });
        reg.register(if types == TypeLine::CREATURE { card } else {
            card.with_spell_ability(SpellAbilityDef {
                text: name.into(), target_requirements: Vec::new(), modal: None, effect: nothing,
            })
        });
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); } }
    s.priority.give_to(0);
    s
}

/// Is casting `name` from `p`'s hand among `p`'s legal actions? The card is
/// added to the hand, and `p` is given priority.
fn offered(s: &GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> Option<(GameState, Action)> {
    let mut s = s.clone();
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let cast = legal_actions(&s, reg).into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .last()?;
    Some((s, cast))
}

/// `p` casts `name`, and the stack empties.
fn cast(s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    let (s, action) = offered(&s, reg, p, name).unwrap_or_else(|| panic!("{name} is castable"));
    let (s, _) = engine::step(s, action, reg);
    settle(s, reg)
}

fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..60 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass()).or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("the stack did not empty");
}

/// Pass, or take the first action where there is no passing, until `stop`.
fn pass_until(mut s: GameState, reg: &CardRegistry, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if stop(&s) { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass())
            .or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("never reached");
}

fn on_battlefield(s: &GameState, reg: &CardRegistry, name: &str) -> usize {
    let sym = reg.interner().lookup(name).unwrap();
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.characteristics.name == sym).count()
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
}

#[test]
fn rule_of_law_counts_a_spell_that_has_resolved() {
    let reg = registry();
    let mut s = table(&reg);
    let law = put(&mut s, &reg, 0, Zone::Battlefield, "Rule of Law");
    s.add_continuous_effect(ContinuousEffect::spell_cast_limit(
        law, ObjectFilter::default(), ControllerConstraint::Any, 1, Duration::WhileSourceOnBattlefield));
    let s = cast(s, &reg, 0, INSTANT);
    assert!(s.stack_is_empty());
    assert!(offered(&s, &reg, 0, INSTANT).is_none(), "the one spell is spent");
    let s = cast(s, &reg, 1, INSTANT);
    assert!(offered(&s, &reg, 0, INSTANT).is_none(), "still spent once the game has moved on");
    assert!(offered(&s, &reg, 1, INSTANT).is_none(), "the limit is each player's own");

    let s = pass_until(s, &reg, |s| s.turn.active_player == 1 && s.turn.step == Step::Upkeep);
    assert!(offered(&s, &reg, 0, INSTANT).is_some(), "the count starts again with the turn");
}

#[test]
fn your_second_spell_is_not_an_opponents() {
    let reg = registry();
    let mut s = table(&reg);
    let drake = put(&mut s, &reg, 0, Zone::Battlefield, "Thunder Drake");
    let s = cast(s, &reg, 1, INSTANT);
    let s = cast(s, &reg, 0, INSTANT);
    assert_eq!(counters(&s, drake), 0, "player 0's first spell");
    let s = cast(s, &reg, 0, CREATURE);
    assert_eq!(counters(&s, drake), 1, "player 0's second spell");
    let s = cast(s, &reg, 0, INSTANT);
    assert_eq!(counters(&s, drake), 1, "player 0's third spell");
}

#[test]
fn arclight_phoenix_counts_three_resolved_spells() {
    for (casters, back) in [(&[0, 0, 0][..], 1), (&[0, 0], 0), (&[0, 0, 1], 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Graveyard(0), "Arclight Phoenix");
        for &p in casters { s = cast(s, &reg, p, INSTANT); }
        s.priority.give_to(0);
        let s = pass_until(s, &reg, |s| s.turn.phase == Phase::PostCombatMain);
        assert_eq!(on_battlefield(&s, &reg, "Arclight Phoenix"), back, "casts by {casters:?}");
    }
}

#[test]
fn nightpack_ambusher_sees_a_spell_cast_before_the_end_step() {
    for (caster, wolves) in [(None, 1), (Some(0), 0), (Some(1), 1)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Nightpack Ambusher");
        if let Some(p) = caster { s = cast(s, &reg, p, INSTANT); }
        s.priority.give_to(0);
        let s = pass_until(s, &reg, |s| s.turn.active_player == 1);
        let tokens = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
        assert_eq!(tokens, wolves, "a spell cast by {caster:?}");
    }
}

/// "For each other spell cast this turn", "an opponent casts their second
/// spell": these do count other players' spells.
#[test]
fn some_cards_count_every_players_spells() {
    let reg = registry();
    let mut s = table(&reg);
    put(&mut s, &reg, 0, Zone::Battlefield, "Monologue Tax");
    let treasures = |s: &GameState| s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
    s = cast(s, &reg, 1, INSTANT);
    assert_eq!(treasures(&s), 0);
    s = cast(s, &reg, 1, INSTANT);
    assert_eq!(treasures(&s), 1, "the opponent's second spell");

    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 2, 0);
    let s = cast(s, &reg, 0, "Storm Entity");
    let sym = reg.interner().lookup("Storm Entity").unwrap();
    let entity = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.characteristics.name == sym).unwrap().id;
    assert_eq!(counters(&s, entity), 2, "both of the opponent's spells");
}

#[test]
fn sentinel_tower_counts_every_players_spells() {
    let reg = registry();
    let mut s = table(&reg);
    put(&mut s, &reg, 0, Zone::Battlefield, "Sentinel Tower");
    let lost = |s: &GameState| 40 - s.player(0).life - s.player(1).life;
    s = cast(s, &reg, 1, INSTANT);
    assert_eq!(lost(&s), 1);
    s = cast(s, &reg, 0, INSTANT);
    assert_eq!(lost(&s), 1 + 2, "1 plus the one spell cast before it");
    s = cast(s, &reg, 1, INSTANT);
    assert_eq!(lost(&s), 1 + 2 + 3, "1 plus the two spells cast before it");
}

/// CR 202.3e: the X chosen for a spell is part of what was cast.
#[test]
fn a_spell_keeps_the_x_it_was_cast_for() {
    let reg = registry();
    let mut s = table(&reg);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 5, 0);
    let (s, _) = offered(&s, &reg, 0, X_SPELL).expect("castable");
    let casts: Vec<_> = legal_actions(&s, &reg).into_iter()
        .filter(|a| matches!(a, Action::CastSpell { x_value: Some(5), .. })).collect();
    let (s, _) = engine::step(s, casts.first().expect("X can be 5").clone(), &reg);
    let big = |s: &GameState| script::spells_cast_this_turn(s, &ObjectFilter::new().with_min_cmc(5), 0);
    assert_eq!(big(&s), 1, "on the stack");
    let s = settle(s, &reg);
    assert_eq!(big(&s), 1, "after it has resolved");
    let bigger = ObjectFilter::new().with_min_cmc(6);
    assert_eq!(script::spells_cast_this_turn(&s, &bigger, 0), 0);
}

/// CR 702.73a: Changeling applies in every zone, so the spell was a Goblin.
#[test]
fn a_changeling_spell_was_every_creature_type() {
    let mut reg = registry();
    reg.interner_mut().intern("Goblin");
    let goblin = script::subtype_filter(&reg, "Goblin");
    let s = cast(table(&reg), &reg, 0, CHANGELING);
    let s = cast(s, &reg, 0, CREATURE);
    let s = cast(s, &reg, 1, INSTANT);
    assert_eq!(script::spells_cast_this_turn(&s, &goblin, 0), 1);
}
