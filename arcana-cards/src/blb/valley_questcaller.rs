// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Valley Questcaller — `{1}{W}` 2/3 Rabbit Warrior.
//!
//! Oracle:
//! * Whenever one or more other Rabbits, Bats, Birds, and/or Mice you control
//!   enter, scry 1.
//! * Other Rabbits, Bats, Birds, and Mice you control get +1/+1.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Valley Questcaller");
    let rabbit = reg.interner_mut().intern("Rabbit");
    let warrior = reg.interner_mut().intern("Warrior");
    let bat = reg.interner_mut().intern("Bat");
    let bird = reg.interner_mut().intern("Bird");
    let mouse = reg.interner_mut().intern("Mouse");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(rabbit);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    // GAP: "one or more ... enter". It triggers for each of them; nothing says
    // which permanents entered at the same time.

    // "Other Rabbits, Bats, Birds, and Mice you control get +1/+1."
    let other_kin = ObjectFilter::permanent()
        .with_subtypes_any(vec![rabbit, bat, bird, mouse])
        .excluding_source()
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_kin.clone(),
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: other_kin,
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: scry_one,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn scry_one(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::Scry {
        player: trig.controller,
        count: 1,
    }]
}
