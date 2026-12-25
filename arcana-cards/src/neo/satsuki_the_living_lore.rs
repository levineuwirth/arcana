// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Satsuki, the Living Lore — `{G}{W}` 1/3 Legendary Human Druid.
//!
//! * `{T}: Put a lore counter on each Saga you control. Activate only as
//!   a sorcery.`
//! * When Satsuki dies, choose up to one —
//!     • Return target Saga or enchantment creature you control to its
//!       owner's hand.  (implemented as the trigger's effect; both Sagas
//!       and enchantment creatures are enchantments, so the target filter
//!       is "enchantment you control")
//!     • Return target Saga card from your graveyard to your hand.
//!   Each mode, and choosing none, is a mode of the trigger.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Satsuki, the Living Lore");
    let saga = reg.interner_mut().intern("Saga");
    let human = reg.interner_mut().intern("Human");
    let druid = reg.interner_mut().intern("Druid");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(druid);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Put a lore counter on each Saga you control. Activate only as a sorcery.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: lore_on_each_saga,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfDies,
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(1, vec![
                arcana_core::triggers::TriggerMode {
                    description: "Return target Saga or enchantment creature you control to its owner's hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::new()
                                .with_types(TypeLine::ENCHANTMENT.into())
                                .controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                    effect: return_permanent,
                },
                arcana_core::triggers::TriggerMode {
                    description: "Return target Saga card from your graveyard to your hand.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Card {
                            zone: Zone::Graveyard(0),
                            filter: ObjectFilter::new()
                                .with_types(TypeLine::ENCHANTMENT.into())
                                .with_subtypes_any(vec![saga])
                                .controlled_by(ControllerConstraint::You),
                        },
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                    effect: return_saga_card,
                },
                arcana_core::triggers::TriggerMode {
                    description: "Choose no mode.".into(),
                    target_requirements: Vec::new(),
                    effect: modal_dispatch_placeholder,
                },
            ]),
    )
}

fn modal_dispatch_placeholder(_state: &GameState, _trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    Vec::new()
}

fn return_saga_card(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    match trig.targets.targets.first() {
        Some(TargetChoice::Object(id)) => vec![Effect::ReturnFromGraveyardToHand { target: *id }],
        _ => Vec::new(),
    }
}

fn lore_on_each_saga(
    state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let saga_filter =
        script::subtype_filter(reg, "Saga").controlled_by(ControllerConstraint::You);
    let ids = script::ids_matching(state, &saga_filter, ctx.controller);
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::AddCounters {
            target: NULL_OBJECT_ID,
            kind: CounterKind::Lore,
            count: 1,
        }),
    }]
}

fn return_permanent(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    vec![Effect::ReturnToHand { target: *id }]
}
