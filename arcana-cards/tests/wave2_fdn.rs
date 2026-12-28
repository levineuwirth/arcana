// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Targeted regression tests for Wave 2 Foundations cards.

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{ActivationContext, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::turn::Step;
use arcana_core::types::{CounterKind, PtValue, TypeLine};
use arcana_core::zones::Zone;

#[test]
fn mazemind_tome_exiles_at_four_counters_and_guards_removed_source() {
    let mut reg = CardRegistry::new();
    let tome_cid = arcana_cards::fdn::mazemind_tome::register(&mut reg);
    let tome_def = reg.get(tome_cid).expect("Mazemind Tome registered");
    let trigger = &tome_def.triggered_abilities[0];
    let page = CounterKind::Named(reg.interner().lookup("page").expect("page interned"));

    let mut state = GameState::new(2, 0);
    let tome_id = state.allocate_object_id();
    let mut obj = GameObject::new(
        tome_id,
        0,
        Zone::Battlefield,
        tome_cid,
        tome_def.base_characteristics.clone(),
    );
    obj.counters.insert(page, 3);
    state.objects.insert(obj);

    let event = GameEvent::CounterAdded {
        object_id: tome_id,
        kind: page,
        before: 2,
        count: 1,
    };

    // At 3 page counters, intervening-if is false.
    assert!(
        trigger
            .should_fire(&event, tome_id, 0, &state, &reg)
            .is_none(),
        "must not trigger below 4 page counters"
    );

    // At 4 page counters on the battlefield, triggers and emits ExilePermanent + GainLife(4).
    state
        .objects
        .get_mut(tome_id)
        .unwrap()
        .counters
        .insert(page, 4);
    let pending = trigger
        .should_fire(&event, tome_id, 0, &state, &reg)
        .expect("must trigger at 4 page counters");
    let effects = (trigger.effect)(&state, &pending, &reg);
    assert_eq!(effects.len(), 2);
    assert!(matches!(effects[0], Effect::ExilePermanent { target } if target == tome_id));
    assert!(matches!(effects[1], Effect::GainLife { player: 0, amount: 4 }));

    // If Mazemind Tome left the battlefield before resolution, "If you do, gain 4 life" does nothing.
    state.objects.get_mut(tome_id).unwrap().zone = Zone::Graveyard(0);
    let effects_after_removal = (trigger.effect)(&state, &pending, &reg);
    assert!(
        effects_after_removal.is_empty(),
        "must not gain 4 life if Mazemind Tome left the battlefield before resolution"
    );
}

#[test]
fn sylvan_scavenging_mode2_reads_layer_computed_power() {
    let mut reg = CardRegistry::new();
    let scav_cid = arcana_cards::fdn::sylvan_scavenging::register(&mut reg);
    let scav_def = reg.get(scav_cid).expect("Sylvan Scavenging registered");
    let trigger = &scav_def.triggered_abilities[0];
    let mode2 = &scav_def
        .trigger_modes
        .iter()
        .find(|(id, _)| *id == 1)
        .expect("modal trigger modes")
        .1[1];

    let mut state = GameState::new(2, 0);
    let scav_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        scav_id,
        0,
        Zone::Battlefield,
        scav_cid,
        scav_def.base_characteristics.clone(),
    ));

    // A base 2/2 creature controlled by player 0.
    let bear_id = state.allocate_object_id();
    let mut bear_chars = Characteristics::default();
    bear_chars.types = TypeLine::CREATURE.into();
    bear_chars.power = Some(PtValue::Fixed(2));
    bear_chars.toughness = Some(PtValue::Fixed(2));
    state.objects.insert(GameObject::new(
        bear_id,
        0,
        Zone::Battlefield,
        0,
        bear_chars,
    ));

    let event = GameEvent::StepBegins { step: Step::End };
    let pending = trigger
        .should_fire(&event, scav_id, 0, &state, &reg)
        .expect("triggers on controller's end step");

    // Without pump, 2/2 does not satisfy power >= 4.
    assert!((mode2.effect)(&state, &pending, &reg).is_empty());

    // Pump the 2/2 via a Layer 7c continuous effect (+2/+2 → 4/4): must now create the 3/3 Raccoon.
    let ts = state.next_timestamp();
    let mut pump = ContinuousEffect::pump(scav_id, bear_id, 2, 2, Duration::EndOfTurn);
    pump.timestamp = ts;
    state.continuous_effects.push(pump);

    let effects = (mode2.effect)(&state, &pending, &reg);
    assert_eq!(effects.len(), 1, "layer-pumped 4/4 must satisfy ferocious");
    assert!(matches!(
        &effects[0],
        Effect::CreateToken { controller: 0, token }
            if token.power == Some(PtValue::Fixed(3)) && token.toughness == Some(PtValue::Fixed(3))
    ));
}

#[test]
fn gnarlback_rhino_draws_only_when_controller_targets_it() {
    let mut reg = CardRegistry::new();
    let rhino_cid = arcana_cards::fdn::gnarlback_rhino::register(&mut reg);
    let rhino_def = reg.get(rhino_cid).expect("Gnarlback Rhino registered");
    let trigger = &rhino_def.triggered_abilities[0];

    let mut state = GameState::new(2, 0);
    let rhino_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        rhino_id,
        0,
        Zone::Battlefield,
        rhino_cid,
        rhino_def.base_characteristics.clone(),
    ));
    let other_id = state.allocate_object_id();
    let mut other_chars = Characteristics::default();
    other_chars.types = TypeLine::CREATURE.into();
    state.objects.insert(GameObject::new(
        other_id,
        0,
        Zone::Battlefield,
        0,
        other_chars,
    ));

    // Controller casts a spell targeting Gnarlback Rhino → fires and draws 1.
    let targeting_self = GameEvent::SpellCast {
        object_id: 99,
        card_id: 1,
        controller: 0,
        targets: TargetSelection {
            targets: vec![TargetChoice::Object(rhino_id)],
            clause_lengths: vec![1],
        },
        mana_spent: 1,
    };
    let pending = trigger
        .should_fire(&targeting_self, rhino_id, 0, &state, &reg)
        .expect("must trigger when controller casts spell targeting Gnarlback Rhino");
    let effects = (trigger.effect)(&state, &pending, &reg);
    assert!(matches!(
        effects.as_slice(),
        [Effect::DrawCards { player: 0, count: 1 }]
    ));

    // Opponent targeting Gnarlback Rhino does NOT fire.
    let opp_targeting = GameEvent::SpellCast {
        object_id: 100,
        card_id: 1,
        controller: 1,
        targets: TargetSelection {
            targets: vec![TargetChoice::Object(rhino_id)],
            clause_lengths: vec![1],
        },
        mana_spent: 1,
    };
    assert!(trigger
        .should_fire(&opp_targeting, rhino_id, 0, &state, &reg)
        .is_none());

    // Controller targeting another creature does NOT fire.
    let targeting_other = GameEvent::SpellCast {
        object_id: 101,
        card_id: 1,
        controller: 0,
        targets: TargetSelection {
            targets: vec![TargetChoice::Object(other_id)],
            clause_lengths: vec![1],
        },
        mana_spent: 1,
    };
    assert!(trigger
        .should_fire(&targeting_other, rhino_id, 0, &state, &reg)
        .is_none());
}

#[test]
fn midnight_snack_skips_zero_life_loss_and_uses_turn_life_gained() {
    let mut reg = CardRegistry::new();
    let snack_cid = arcana_cards::fdn::midnight_snack::register(&mut reg);
    let snack_def = reg.get(snack_cid).expect("Midnight Snack registered");
    let ability = &snack_def.activated_abilities[0];

    let mut state = GameState::new(2, 0);
    let snack_id = state.allocate_object_id();
    state.objects.insert(GameObject::new(
        snack_id,
        0,
        Zone::Battlefield,
        snack_cid,
        snack_def.base_characteristics.clone(),
    ));

    let ctx = ActivationContext {
        source: snack_id,
        controller: 0,
        ability_index: 0,
        targets: TargetSelection {
            targets: vec![TargetChoice::Player(1)],
            clause_lengths: vec![1],
        },
        x_value: None,
        card_id: snack_cid,
        sacrificed: Vec::new(),
        exiled: Vec::new(),
    };

    // Zero life gained this turn → no effect emitted (no silent no-op).
    assert!((ability.effect)(&state, &ctx, &reg).is_empty());

    // After gaining 3 life this turn → opponent loses 3 life.
    state
        .event_log
        .push(GameEvent::LifeGained { player: 0, amount: 3 });
    let effects = (ability.effect)(&state, &ctx, &reg);
    assert!(matches!(
        effects.as_slice(),
        [Effect::LoseLife { player: 1, amount: 3 }]
    ));
}
