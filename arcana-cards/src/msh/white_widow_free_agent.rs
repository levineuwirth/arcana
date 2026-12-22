// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! White Widow, Free Agent — `{3}{W}` 2/3 Legendary Creature — Human Hero Villain.
//! "When White Widow enters, choose one —
//! • Put a +1/+1 counter on each of up to two target creatures.
//! • Return target artifact or enchantment card from your graveyard to your hand."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("White Widow, Free Agent");
    let human = reg.interner_mut().intern("Human");
    let hero = reg.interner_mut().intern("Hero");
    let villain = reg.interner_mut().intern("Villain");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(hero);
    subtypes.0.insert(villain);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_modal_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Put a +1/+1 counter on each of up to two target creatures."
                            .into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Creature,
                            count: TargetCount::UpTo(2),
                            controller: None,
                        }],
                        effect: mode_put_counters,
                    },
                    TriggerMode {
                        description: "Return target artifact or enchantment card from your graveyard to your hand.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Card {
                                zone: Zone::Graveyard(0),
                                filter: ObjectFilter::new()
                                    .with_types_any(TypeLine(
                                        TypeLine::ARTIFACT | TypeLine::ENCHANTMENT,
                                    ))
                                    .controlled_by(ControllerConstraint::You),
                            },
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: mode_return_from_graveyard,
                    },
                ],
            ),
    )
}

fn etb_modal_placeholder(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_put_counters(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    trig.targets
        .targets
        .iter()
        .filter_map(|t| {
            t.object_id().map(|id| Effect::AddCounters {
                target: id,
                kind: CounterKind::PlusOnePlusOne,
                count: 1,
            })
        })
        .collect()
}

fn mode_return_from_graveyard(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}
