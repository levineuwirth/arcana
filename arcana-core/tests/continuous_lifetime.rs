// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ax: a continuous effect bound to its source is never installed once
//! the source has left, as A1.5ab already holds for replacement effects.
//! Effects whose printed duration outlives the source are untouched.
//!
//! Also verifies the four swept few-shot static cards (`Glorious Anthem`,
//! `Holy Strength`, `Pacifism`, `Bonesplitter`) apply immediately on entry
//! via `.with_static` with zero ETB trigger, and that `Glorious Anthem`'s
//! bonus follows control changes.

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::{EngineYield, ObjectId};

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

fn pass(s: GameState, y: &EngineYield, reg: &CardRegistry) -> (GameState, EngineYield) {
    let EngineYield::PendingDecision { legal_actions, .. } = y else { panic!("a decision") };
    let a = legal_actions.iter().find(|a| a.is_pass()).cloned().expect("a pass");
    step(s, a, reg)
}

/// Synthetic ETB-installing anthem for the A1.5ax regression test (source
/// removed in response to its own ETB `InstallContinuousEffect` trigger).
fn register_etb_anthem(reg: &mut CardRegistry) -> CardId {
    fn etb_install(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
        vec![Effect::InstallContinuousEffect {
            effect: ContinuousEffect::anthem(
                trig.source,
                trig.controller,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            ),
        }]
    }
    let name = reg.interner_mut().intern("Synthetic ETB Anthem");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").unwrap()),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_install,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        },
    ))
}

/// Cast an ETB-installing anthem and pass until its enters trigger is on the
/// stack; if `remove`, the enchantment leaves in response. Returns Grizzly
/// Bears' power once the stack is empty.
fn bears_power(remove: bool) -> i32 {
    let mut reg = CardRegistry::new();
    let anthem = register_etb_anthem(&mut reg);
    let bears = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 3, 0);
    let b = add(&mut s, &reg, 0, bears, Zone::Battlefield);
    let card = add(&mut s, &reg, 0, anthem, Zone::Hand(0));
    let a = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).expect("castable");
    let (mut s, mut y) = step(s, a, &reg);
    // Pass until the Anthem is on the battlefield with its trigger waiting.
    for _ in 0..10 {
        let on_bf = s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.card_id == anthem);
        if on_bf && !s.stack_is_empty() { break; }
        (s, y) = pass(s, &y, &reg);
    }
    let on = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == anthem).map(|o| o.id)
        .expect("the Anthem resolved");
    assert!(!s.stack_is_empty(), "its enters trigger waits on the stack");
    if remove {
        s.move_object_to_zone(on, Zone::Graveyard(0), MoveCause::SpellResolution);
    }
    for _ in 0..10 {
        if s.stack_is_empty() { break; }
        (s, y) = pass(s, &y, &reg);
    }
    arcana_core::script::power_of(&s, b)
}

#[test]
fn etb_anthem_pumps_while_it_stays() {
    assert_eq!(bears_power(false), 3);
}

#[test]
fn etb_anthem_removed_in_response_installs_nothing() {
    assert_eq!(bears_power(true), 2);
}

/// The guard refuses only the source-bound lifetime: an end-of-turn effect
/// from a source that has gone still installs.
#[test]
fn an_effect_that_outlives_its_source_still_installs() {
    let mut s = GameState::new(2, 0);
    let before = s.continuous_effects.len();
    s.add_continuous_effect(ContinuousEffect::anthem(999, 0, 1, 1, Duration::EndOfTurn));
    assert_eq!(s.continuous_effects.len(), before + 1);
    s.add_continuous_effect(ContinuousEffect::anthem(999, 0, 1, 1, Duration::WhileSourceOnBattlefield));
    assert_eq!(s.continuous_effects.len(), before + 1, "a phantom source's static is refused");
}

#[test]
fn glorious_anthem_uses_printed_static_and_follows_control_change() {
    let mut reg = CardRegistry::new();
    let anthem = arcana_cards::po2::glorious_anthem::register(&mut reg);
    let bears = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 3, 0);
    let p0_bear = add(&mut s, &reg, 0, bears, Zone::Battlefield);
    let p1_bear = add(&mut s, &reg, 1, bears, Zone::Battlefield);
    let card = add(&mut s, &reg, 0, anthem, Zone::Hand(0));

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
        .expect("castable");
    let (mut s, mut y) = step(s, cast, &reg);
    (s, y) = pass(s, &y, &reg);
    (s, _) = pass(s, &y, &reg);

    // No ETB trigger: stack is immediately empty and P0's bear is already 3/3.
    assert!(s.stack_is_empty(), "printed static leaves no ETB trigger on stack");
    assert_eq!(arcana_core::script::power_of(&s, p0_bear), 3);
    assert_eq!(arcana_core::script::power_of(&s, p1_bear), 2);

    // Stealing Glorious Anthem transfers the +1/+1 bonus to P1's creatures.
    let anthem_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == anthem)
        .map(|o| o.id)
        .expect("Glorious Anthem on battlefield");
    Effect::ChangeControl {
        target: anthem_bf,
        new_controller: 1,
    }
    .execute(&mut s);
    assert_eq!(arcana_core::script::power_of(&s, p0_bear), 2);
    assert_eq!(arcana_core::script::power_of(&s, p1_bear), 3);
}

#[test]
fn holy_strength_pacifism_and_bonesplitter_use_printed_statics_with_no_etb_trigger() {
    let mut reg = CardRegistry::new();
    let hs = arcana_cards::lea::holy_strength::register(&mut reg);
    let pac = arcana_cards::mir::pacifism::register(&mut reg);
    let bones = arcana_cards::mrd::bonesplitter::register(&mut reg);
    let bears = arcana_cards::lea::grizzly_bears::register(&mut reg);

    // Holy Strength: immediately +1/+2 on resolution with empty stack.
    {
        let mut s = GameState::new(2, 0);
        s.turn.active_player = 0;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::White, 1, 0);
        let b = add(&mut s, &reg, 0, bears, Zone::Battlefield);
        let card = add(&mut s, &reg, 0, hs, Zone::Hand(0));
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
            .expect("castable");
        let (mut s, mut y) = step(s, cast, &reg);
        (s, y) = pass(s, &y, &reg);
        (s, _) = pass(s, &y, &reg);
        assert!(s.stack_is_empty(), "Holy Strength leaves no ETB trigger");
        assert_eq!(arcana_core::script::power_of(&s, b), 3);
        assert_eq!(arcana_core::script::toughness_of(&s, b), 4);
    }

    // Pacifism: immediately restricts attack/block with empty stack.
    {
        let mut s = GameState::new(2, 0);
        s.turn.active_player = 0;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::White, 2, 0);
        let b = add(&mut s, &reg, 1, bears, Zone::Battlefield);
        let card = add(&mut s, &reg, 0, pac, Zone::Hand(0));
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
            .expect("castable");
        let (mut s, mut y) = step(s, cast, &reg);
        (s, y) = pass(s, &y, &reg);
        (s, _) = pass(s, &y, &reg);
        assert!(s.stack_is_empty(), "Pacifism leaves no ETB trigger");
        assert!(s.cant_attack(b));
        assert!(s.cant_block(b));
    }

    // Bonesplitter: resolves with empty stack (no ETB trigger).
    {
        let mut s = GameState::new(2, 0);
        s.turn.active_player = 0;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 1, 0);
        let card = add(&mut s, &reg, 0, bones, Zone::Hand(0));
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card))
            .expect("castable");
        let (mut s, mut y) = step(s, cast, &reg);
        (s, y) = pass(s, &y, &reg);
        (s, _) = pass(s, &y, &reg);
        assert!(s.stack_is_empty(), "Bonesplitter leaves no ETB trigger");
    }
}
