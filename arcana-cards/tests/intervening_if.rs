// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! CR 603.4: a triggered ability with an intervening "if" clause is checked as
//! it triggers and again as it resolves (A1.5ea), and what only looks like
//! such a clause is checked once.

use arcana_core::actions::Action;
use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::MoveCause;
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::{StackEntry, StackEntryKind};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    DelayedTrigger, PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode,
    TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const DRAW: [&str; 4] = ["Draw One", "Draw Two", "Draw Three", "Draw Four"];
const GAIN: &str = "Gain Five";
const GRANT: &str = "Grant The Ability";
const CREATURE: &str = "Test Creature";
const PRINTED: &str = "Printed Ability";
const MODAL: &str = "Modal Ability";
const ONCE: &str = "Trigger-Time Ability";

fn draws(entry: &StackEntry, count: u32) -> Vec<Effect> {
    vec![Effect::DrawCards { player: entry.controller, count }]
}

fn draw_one(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}

fn nothing_triggered(_: &GameState, _: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn twenty_five_life(s: &GameState, _: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    conditions::life_at_least(s, you, 25)
}

/// "Whenever you gain life, if you have 25 or more life, draw a card."
fn ability(id: u32) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        id,
        trigger_condition: TriggerCondition::LifeGained { player: ControllerConstraint::You },
        intervening_if: Some(twenty_five_life),
        effect: draw_one,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }
}

fn grant(s: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    s.objects.objects_in_zone(Zone::Battlefield).map(|o| Effect::GrantTriggeredAbility {
        target: o.id, ability: Box::new(ability(GRANTED_TRIGGER_ID_BASE + 1)), duration: Duration::EndOfTurn,
    }).collect()
}

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::bfz::dominator_drone::register,
        arcana_cards::chk::gutwrencher_oni::register,
        arcana_cards::clu::colossal_majesty::register,
        arcana_cards::clu::thunder_drake::register,
        arcana_cards::clu::turret_ogre::register,
        arcana_cards::dst::nim_abomination::register,
        arcana_cards::ecc::oft_nabbed_goat::register,
        arcana_cards::fdn::erudite_wizard::register,
        arcana_cards::fra::edgar_moonlit_sovereign::register,
        arcana_cards::inr::apothecary_geist::register,
        arcana_cards::s2xm::vengevine::register,
        arcana_cards::soc::monologue_tax::register,
        arcana_cards::spm::lady_octopus_inspired_inventor::register,
        arcana_cards::tmc::krang_the_all_powerful::register,
        arcana_cards::tsr::deadly_grub::register,
        arcana_cards::znr::expedition_diviner::register,
    ] {
        register(&mut reg);
    }
    type Resolve = fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>;
    let spells: [(&str, Resolve); 7] = [
        (INSTANT, |_, _, _| Vec::new()),
        (DRAW[0], |_, e, _| draws(e, 1)),
        (DRAW[1], |_, e, _| draws(e, 2)),
        (DRAW[2], |_, e, _| draws(e, 3)),
        (DRAW[3], |_, e, _| draws(e, 4)),
        (GAIN, |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 5 }]),
        (GRANT, grant),
    ];
    for (name, effect) in spells {
        let name_sym = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(name_sym, Characteristics {
            name: name_sym,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: name.into(), target_requirements: Vec::new(), modal: None, effect,
        }));
    }
    for name in [CREATURE, PRINTED, MODAL, ONCE] {
        let name_sym = reg.interner_mut().intern(name);
        let card = CardDefinition::new(name_sym, Characteristics {
            name: name_sym,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        });
        let mode = |description: &str| TriggerMode {
            description: description.into(), target_requirements: Vec::new(), effect: draw_one,
        };
        reg.register(match name {
            PRINTED => card.with_triggered_ability(ability(1)),
            ONCE => card.with_triggered_ability(ability(1)).with_trigger_time_condition(1),
            MODAL => card
                .with_triggered_ability(TriggeredAbilityDef { effect: nothing_triggered, ..ability(1) })
                .with_trigger_modes(1, vec![mode("one"), mode("other")]),
            _ => card,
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

/// `name` enters the battlefield under `p`'s control.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    let owner = s.objects.get(id).expect("on the battlefield").owner;
    s.move_object_to_zone(id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
}

/// `p` casts `name`, which is now on the stack.
fn announce(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .unwrap_or_else(|| panic!("{name} is castable"));
    engine::step(s, action, reg).0
}

/// `p` casts `name`, and the stack empties.
fn cast(s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    resolve_all(announce(s, reg, p, name), reg)
}

fn resolve_all(s: GameState, reg: &CardRegistry) -> GameState {
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn ability_waits(s: &GameState) -> bool {
    s.pending_choice.is_none()
        && s.stack.iter().any(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }))
}

/// Pass until a triggered ability is on the stack.
fn until_triggered(s: GameState, reg: &CardRegistry) -> GameState { pass_until(s, reg, ability_waits) }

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

fn hand(s: &GameState, p: PlayerId) -> u32 { script::hand_size(s, p) }

/// However an ability with an intervening "if" comes to be, it does nothing
/// when the condition has stopped being true by the time it resolves.
#[test]
fn every_kind_of_ability_checks_its_condition_again() {
    for kind in [PRINTED, MODAL, GRANT, "delayed", ONCE] {
        for still_true in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let source = enters(&mut s, &reg, 0, if reg.card_id_by_name(kind).is_some() && kind != GRANT { kind } else { CREATURE });
            if kind == GRANT { s = cast(s, &reg, 0, GRANT); }
            if kind == "delayed" {
                s.delayed_triggers.push(DelayedTrigger {
                    intervening_if: Some(twenty_five_life),
                    ..DelayedTrigger::one_shot(source, 0,
                        TriggerCondition::LifeGained { player: ControllerConstraint::You }, draw_one)
                });
            }
            let mut s = until_triggered(announce(s, &reg, 0, GAIN), &reg);
            assert_eq!(s.player(0).life, 25, "{kind}");
            let before = hand(&s, 0);
            if !still_true { s.player_mut(0).life = 24; }
            let s = resolve_all(s, &reg);
            let drawn = u32::from(still_true || kind == ONCE);
            assert_eq!(hand(&s, 0) - before, drawn, "{kind}, still true: {still_true}");
        }
    }
}

/// Edgar, Moonlit Sovereign: "At the beginning of your end step, if you didn't
/// cast a spell this turn, …". An instant cast in response undoes it.
#[test]
fn a_spell_cast_in_response_stops_edgar() {
    for (respond, counters) in [(false, 2), (true, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let edgar = put(&mut s, &reg, 0, Zone::Battlefield, "Edgar, Moonlit Sovereign");
        let mut s = until_triggered(s, &reg);
        assert_eq!(s.turn.step, Step::End);
        if respond { s = announce(s, &reg, 0, INSTANT); }
        let s = resolve_all(s, &reg);
        let on_it: u32 = s.objects.get(edgar).unwrap().count_counters(CounterKind::PlusOnePlusOne);
        assert_eq!(on_it, counters, "responded: {respond}");
    }
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
}

/// "Whenever you draw your second card each turn" is about one draw, whether
/// the cards come one at a time or together.
#[test]
fn the_second_draw_triggers_once() {
    for spells in [&[0, 0][..], &[1], &[2], &[3], &[0, 1], &[0, 3], &[1, 1]] {
        let reg = registry();
        let mut s = table(&reg);
        let wizard = put(&mut s, &reg, 0, Zone::Battlefield, "Erudite Wizard");
        let krang = put(&mut s, &reg, 1, Zone::Battlefield, "Krang, the All-Powerful");
        for &n in spells { s = cast(s, &reg, 0, DRAW[n]); }
        assert_eq!(counters(&s, wizard), 1, "{spells:?}");
        assert_eq!(counters(&s, krang), 1, "any player's second card, {spells:?}");
    }
    let reg = registry();
    let mut s = table(&reg);
    let wizard = put(&mut s, &reg, 0, Zone::Battlefield, "Erudite Wizard");
    let s = cast(s, &reg, 0, DRAW[0]);
    let s = cast(s, &reg, 1, DRAW[2]);
    assert_eq!(counters(&s, wizard), 0, "one card, and the opponent's are not yours");
}

/// Lady Octopus: "your first or second card each turn", each for itself.
#[test]
fn the_first_and_second_draws_both_trigger() {
    for (n, expected) in [(0, 1), (1, 2), (3, 2)] {
        let mut reg = registry();
        let kind = CounterKind::Named(reg.interner_mut().intern("ingenuity"));
        let mut s = table(&reg);
        let lady = put(&mut s, &reg, 0, Zone::Battlefield, "Lady Octopus, Inspired Inventor");
        let s = cast(s, &reg, 0, DRAW[n]);
        assert_eq!(s.objects.get(lady).unwrap().count_counters(kind), expected, "{} cards", n + 1);
    }
}

/// "Whenever you cast your second spell each turn": a third spell in response
/// changes nothing, and triggers nothing.
#[test]
fn a_third_spell_in_response_leaves_the_second_alone() {
    let reg = registry();
    let mut s = table(&reg);
    let drake = put(&mut s, &reg, 0, Zone::Battlefield, "Thunder Drake");
    let s = cast(s, &reg, 0, INSTANT);
    let s = cast(s, &reg, 1, INSTANT);
    assert_eq!(counters(&s, drake), 0);
    let s = announce(s, &reg, 0, INSTANT);
    assert!(ability_waits(&s));
    let s = resolve_all(announce(s, &reg, 0, INSTANT), &reg);
    assert_eq!(counters(&s, drake), 1);
}

/// Monologue Tax watches an opponent's second spell, not yours.
#[test]
fn an_opponents_second_spell_is_theirs_alone() {
    let reg = registry();
    let mut s = table(&reg);
    put(&mut s, &reg, 0, Zone::Battlefield, "Monologue Tax");
    let mut made = Vec::new();
    for p in [0, 1, 0, 1, 1] {
        s = cast(s, &reg, p, INSTANT);
        made.push(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count());
    }
    assert_eq!(made, [0, 0, 0, 1, 1]);
}

/// Vengevine counts creature spells, as they were cast.
#[test]
fn vengevine_returns_on_the_second_creature_spell() {
    for (spells, returns) in [
        (&[CREATURE, CREATURE][..], true),
        (&[CREATURE, INSTANT, CREATURE], true),
        (&[CREATURE, INSTANT], false),
        (&[INSTANT, CREATURE], false),
    ] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Graveyard(0), "Vengevine");
        for name in spells { s = cast(s, &reg, 0, name); }
        let card = reg.card_id_by_name("Vengevine").unwrap();
        let back = s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.card_id == card);
        assert_eq!(back, returns, "{spells:?}");
    }
}

/// "If you control another Spirit": with the source gone, the other one is
/// still another; with the other gone, the source is not.
#[test]
fn another_does_not_count_the_source() {
    for (source_dies, other_dies, gained) in
        [(false, false, 3), (true, false, 3), (false, true, 0), (true, true, 0)]
    {
        let reg = registry();
        let mut s = table(&reg);
        let other = put(&mut s, &reg, 0, Zone::Battlefield, "Apothecary Geist");
        let source = enters(&mut s, &reg, 0, "Apothecary Geist");
        let mut s = until_triggered(announce(s, &reg, 1, INSTANT), &reg);
        if source_dies { dies(&mut s, source); }
        if other_dies { dies(&mut s, other); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.player(0).life, 20 + gained, "source dies: {source_dies}, other dies: {other_dies}");
    }
}

/// Dominator Drone asks for another colorless creature, so it is not enough
/// alone, and neither is a colored one.
#[test]
fn a_lone_dominator_drone_drains_nobody() {
    for (other, life) in [(None, 20), (Some("Thunder Drake"), 20), (Some(CREATURE), 18)] {
        let reg = registry();
        let mut s = table(&reg);
        if let Some(other) = other { put(&mut s, &reg, 0, Zone::Battlefield, other); }
        enters(&mut s, &reg, 0, "Dominator Drone");
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(s.player(1).life, life, "{other:?}");
    }
}

/// "When this dies, if it had a -1/-1 counter on it": the counters it died
/// with, read as it triggers and as it resolves.
#[test]
fn a_dead_source_is_asked_about_the_counters_it_had() {
    for (name, kind) in [("Oft-Nabbed Goat", CounterKind::MinusOneMinusOne), ("Deadly Grub", CounterKind::Time)] {
        for with in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let id = put(&mut s, &reg, 0, Zone::Battlefield, name);
            if with { s.objects.get_mut(id).unwrap().add_counters(kind.clone(), 1); }
            s = announce(s, &reg, 1, INSTANT);
            dies(&mut s, id);
            let before = hand(&s, 0);
            let s = resolve_all(s, &reg);
            let tokens = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
            match name {
                "Deadly Grub" => assert_eq!(tokens, usize::from(!with), "{name}, with: {with}"),
                _ => assert_eq!(hand(&s, 0) > before || s.player(1).life < 20, with, "{name}, with: {with}"),
            }
        }
    }
}

/// Nim Abomination: "if this creature is untapped" of a creature that left
/// untapped, or was tapped in response.
#[test]
fn an_untapped_source_is_read_as_it_left() {
    for (what, lost) in [("stays", 3), ("is tapped", 0), ("leaves untapped", 3), ("leaves tapped", 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let nim = put(&mut s, &reg, 0, Zone::Battlefield, "Nim Abomination");
        let mut s = until_triggered(s, &reg);
        if what.ends_with(" tapped") { s.objects.get_mut(nim).unwrap().status.tapped = true; }
        if what.starts_with("leaves") { dies(&mut s, nim); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.player(0).life, 20 - lost, "it {what}");
    }
}

/// Every mark names a triggered ability of its card that has a condition.
#[test]
fn each_trigger_time_mark_names_a_condition() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let mut marks = 0;
    for (_, def) in reg.iter() {
        for id in &def.trigger_time_conditions {
            marks += 1;
            assert!(def.triggered_abilities.iter().any(|t| t.id == *id && t.intervening_if.is_some()),
                "{:?}: {id}", reg.interner().resolve(def.name));
        }
    }
    assert!(marks >= 18, "{marks}");
}

/// Expedition Diviner has its dies-trigger "as long as you control another
/// Wizard": looked at as it dies, and not after.
#[test]
fn an_ability_had_as_it_died_stays() {
    for (wizard, drawn) in [(true, 1), (false, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let other = put(&mut s, &reg, 0, Zone::Battlefield, if wizard { "Erudite Wizard" } else { CREATURE });
        let diviner = put(&mut s, &reg, 0, Zone::Battlefield, "Expedition Diviner");
        s = announce(s, &reg, 1, INSTANT);
        dies(&mut s, diviner);
        let before = hand(&s, 0);
        if wizard { s = until_triggered(s, &reg); }
        dies(&mut s, other);
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 0) - before, drawn, "another Wizard: {wizard}");
    }
}

/// Gutwrencher Oni: "discard a card if you don't control an Ogre" has no
/// intervening "if". It triggers with an Ogre out and looks as it resolves.
#[test]
fn an_if_at_the_end_is_checked_on_resolution_only() {
    for ogre_leaves in [false, true] {
        let reg = registry();
        let mut s = table(&reg);
        let oni = put(&mut s, &reg, 1, Zone::Battlefield, "Gutwrencher Oni");
        put(&mut s, &reg, 1, Zone::Hand(1), CREATURE);
        let is_ogre = script::subtype_filter(&reg, "Ogre").matches(s.objects.get(oni).unwrap(), &s, 1);
        assert!(!is_ogre, "a Demon Spirit");
        let ogre = put(&mut s, &reg, 1, Zone::Battlefield, "Turret Ogre");
        let mut s = until_triggered(s, &reg);
        assert_eq!((s.turn.active_player, s.turn.step), (1, Step::Upkeep));
        if ogre_leaves { dies(&mut s, ogre); }
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 1), u32::from(!ogre_leaves));
    }
}

/// Colossal Majesty: "if you control a creature with power 4 or greater".
#[test]
fn the_creature_must_still_be_there() {
    for (leaves, drawn) in [(false, 1), (true, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 1, Zone::Battlefield, "Colossal Majesty");
        let big = put(&mut s, &reg, 1, Zone::Battlefield, "Edgar, Moonlit Sovereign");
        let mut s = until_triggered(s, &reg);
        assert_eq!((s.turn.active_player, s.turn.step), (1, Step::Upkeep));
        if leaves { dies(&mut s, big); }
        let before = hand(&s, 1);
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 1) - before, drawn, "leaves: {leaves}");
    }
}
