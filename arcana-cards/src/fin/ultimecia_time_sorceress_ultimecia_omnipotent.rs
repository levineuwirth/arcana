// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ultimecia, Time Sorceress // Ultimecia, Omnipotent — `{3}{U}{B}` Legendary
//! Creature — Human Warlock 4/5. Whenever she enters or attacks, surveil 2.
//! At beginning of your end step, you may pay {4}{U}{U}{B}{B} and exile eight
//! cards from your graveyard; if you do, transform Ultimecia.
//!
//! Back face: Legendary Creature — Nightmare Warlock with Menace.
//!
//! Back face also has Time Compression — "When this creature transforms into
//! Ultimecia, Omnipotent, take an extra turn after this one." Wired as a
//! back-face SelfTransforms trigger (gated to face 1) emitting
//! `Effect::ExtraTurn { player: controller }`.

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::{Effect, KeywordAbility, PickAction};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::script;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::state::GameState;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ultimecia, Time Sorceress");
    let human_sub = reg.interner_mut().intern("Human");
    let warlock_sub = reg.interner_mut().intern("Warlock");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human_sub);
    subtypes.0.insert(warlock_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Ultimecia, Omnipotent");
    let nightmare_sub = reg.interner_mut().intern("Nightmare");
    let warlock_back = reg.interner_mut().intern("Warlock");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(nightmare_sub);
    back_subtypes.0.insert(warlock_back);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::blue() | ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            subtypes: back_subtypes,
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            power: Some(PtValue::Fixed(7)),
            toughness: Some(PtValue::Fixed(7)),
            keywords: vec![KeywordAbility::Menace],
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            // Trigger 1: whenever Ultimecia enters, surveil 2.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: surveil_2_trigger,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            // Trigger 2: whenever Ultimecia attacks, surveil 2.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: surveil_2_trigger,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            // Trigger 3: at beginning of your end step, optionally pay to transform.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 3,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::End,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: end_step_transform,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            // Back face — Time Compression: "When this creature transforms into
            // Ultimecia, Omnipotent, take an extra turn after this one."
            .with_triggered_ability(TriggeredAbilityDef {
                id: 4,
                trigger_condition: TriggerCondition::SelfTransforms { to_face: Some(1) },
                intervening_if: None,
                effect: time_compression_extra_turn,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            .with_trigger_face_gate(4, 1),
    )
}

fn time_compression_extra_turn(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ExtraTurn {
        player: trig.controller,
    }]
}

fn surveil_2_trigger(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Surveil {
        player: trig.controller,
        count: 2,
    }]
}

fn end_step_transform(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // "Pay {4}{U}{U}{B}{B} and exile eight cards" is one cost: without the
    // eight cards it can't be paid at all (CR 118.3). They are picked one at a
    // time, so that any eight can be chosen.
    if script::graveyard_size(state, trig.controller) < 8 {
        return Vec::new();
    }
    let mut then = vec![
        Effect::ChooseNFromZone {
            chooser: trig.controller,
            zone: Zone::Graveyard(trig.controller),
            filter: ObjectFilter::new(),
            min: 1,
            max: 1,
            action: PickAction::Exile,
        };
        8
    ];
    then.push(Effect::Transform { target: trig.source });
    vec![Effect::OptionalPayment {
        chooser: trig.controller,
        cost: OptionalPaymentKind::Mana(ManaCost::parse("{4}{U}{U}{B}{B}").expect("valid cost")),
        then: Box::new(Effect::Sequence(then)),
        else_effect: None,
    }]
}
