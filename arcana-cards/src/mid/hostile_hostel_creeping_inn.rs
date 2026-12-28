// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hostile Hostel // Creeping Inn — transforming DFC (CR 712).
//!
//! Front face (Hostile Hostel): Land.
//!   {T}: Add {C}.
//!   {1}, {T}, Sacrifice a creature: Put a soul counter on this land. Then if there are
//!   three or more soul counters on it, remove those counters, transform it, then untap it.
//!   Activate only as a sorcery.
//!
//! Back face (Creeping Inn): Artifact Creature — Horror Construct.
//!   Whenever this creature attacks, you may exile a creature card from your graveyard.
//!   If you do, each opponent loses X life and you gain X life, where X is the number of
//!   creature cards exiled with this creature.
//!   {4}: This creature phases out.
//!
//! # GAPs
//! - Back-face attack trigger uses a dynamic X = "creature cards exiled with this creature",
//!   a persistent per-permanent tally not available via the documented `script::*` helpers,
//!   and the "may exile a creature card from your graveyard" cost is also not expressible.
//!   Emitted as a no-op trigger body rather than a wrong literal.
//! - Back-face "{4}: This creature phases out" activated ability is not expressible (no
//!   activated-ability / phase-out effect in the documented surface).

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardFace, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, ManaColor, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hostile Hostel");
    let _soul = reg.interner_mut().intern("soul");

    // Front face: a colorless Land.
    let chars = Characteristics {
        name,
        colors: ColorSet::colorless(),
        types: TypeLine::LAND.into(),
        ..Default::default()
    };

    // Back face: Creeping Inn — black Artifact Creature — Horror Construct, 3/7.
    let back_name = reg.interner_mut().intern("Creeping Inn");
    let horror_sub = reg.interner_mut().intern("Horror");
    let construct_sub = reg.interner_mut().intern("Construct");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(horror_sub);
    back_subtypes.0.insert(construct_sub);
    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::black(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            subtypes: back_subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(7)),
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            // Back-face only: "Whenever this creature attacks, ..." (id 1, gated to face 1).
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: attack_drain,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_face_gate(1, 1)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add {C}.".into(),
                cost: ActivationCost {
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: Some(0),
                effect: add_colorless,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}, {T}, Sacrifice a creature: Put a soul counter on this land. Then if there are three or more soul counters on it, remove those counters, transform it, then untap it. Activate only as a sorcery.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}").expect("valid cost"),
                    tap: true,
                    sacrifice_other: Some(ObjectFilter::creature()),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: Some(0),
                effect: add_soul_counter,
            }),
    )
}

fn attack_drain(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "you may exile a creature card from your graveyard; if you do, each opponent loses
    // X life and you gain X, where X = creature cards exiled with this creature." Both the
    // optional graveyard-exile cost and the persistent per-permanent exile tally (dynamic X)
    // are outside the documented effect/script surface. An honest no-op beats a wrong literal.
    let _ = ControllerConstraint::You;
    Vec::new()
}

fn add_colorless(_state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, ctx.source)],
    }]
}

fn add_soul_counter(state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let Some(soul) = reg.interner().lookup("soul").map(CounterKind::Named) else { return Vec::new() };
    let Some(land) = state.objects.get(ctx.source) else { return Vec::new() };
    let mut effects = vec![Effect::AddCounters { target: ctx.source, kind: soul, count: 1 }];
    // Counted before the new counter is put on it, so with that one added.
    if land.counters.get(&soul).copied().unwrap_or(0) + 1 >= 3 {
        effects.push(Effect::RemoveCounters { target: ctx.source, kind: soul, count: u32::MAX });
        effects.push(Effect::Transform { target: ctx.source });
        effects.push(Effect::Untap { target: ctx.source });
    }
    effects
}
