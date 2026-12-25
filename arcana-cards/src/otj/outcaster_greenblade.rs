// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Outcaster Greenblade — `{2}{G}` 1/2 Human Mercenary.
//!
//! Oracle:
//! * When this creature enters, search your library for a basic land card or
//!   a Desert card, reveal it, put it into your hand, then shuffle.
//! * This creature gets +1/+1 for each Desert you control.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, PtValue, SmallString, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Outcaster Greenblade");
    let human = reg.interner_mut().intern("Human");
    let merc = reg.interner_mut().intern("Mercenary");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(merc);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_tutor_land,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_static(vec![ContinuousEffect::filtered_pump_per_match(
                NULL_OBJECT_ID,
                ObjectFilter::this_object(),
                ObjectFilter::new()
                    .with_types(TypeLine::LAND.into())
                    .with_subtype_sym(DESERT)
                    .controlled_by(ControllerConstraint::You),
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}

const DESERT: SmallString = listed_subtype("Desert");

fn is_basic_land_or_desert(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic()) || chars.subtypes.contains(DESERT)
}

fn etb_tutor_land(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let filter = ObjectFilter {
        custom: Some(is_basic_land_or_desert),
        ..ObjectFilter::default()
    };
    vec![Effect::TutorToHand { player: trig.controller, filter, reveal: true }]
}
