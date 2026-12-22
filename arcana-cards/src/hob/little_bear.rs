// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Little Bear — `{2}{G}` 3/2 Bear.
//! Flash.
//! "When this creature enters, untap another target creature you control. If
//! that creature is a Bear, put a +1/+1 counter on it."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Little Bear");
    let bear = reg.interner_mut().intern("Bear");

    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bear);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };

    let another_creature = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .excluding_source();

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_untap_and_buff_bear,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(another_creature),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        }),
    )
}

fn etb_untap_and_buff_bear(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let target = *id;
    let mut effects = vec![Effect::Untap { target }];
    let bear_filter = script::subtype_filter(reg, "Bear");
    if state
        .objects
        .get(target)
        .is_some_and(|o| bear_filter.matches(o, state, trig.controller))
    {
        effects.push(Effect::AddCounters {
            target,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
    }
    effects
}
