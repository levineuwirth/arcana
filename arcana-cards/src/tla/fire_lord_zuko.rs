// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fire Lord Zuko — `{R}{W}{B}` 2/4 Legendary Creature — Human Noble Ally.
//! "Firebending X, where X is Fire Lord Zuko's power. (Whenever this creature
//! attacks, add X {R}. This mana lasts until end of combat.)
//! Whenever you cast a spell from exile and whenever a permanent you control
//! enters from exile, put a +1/+1 counter on each creature you control."
//!
//! The last ability is one trigger for each of its two events. A permanent
//! spell cast from exile enters from the stack, so it is only the first.

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fire Lord Zuko");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{W}{B}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Human", "Noble", "Ally"]),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: firebending,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SpellCastFromZone {
                    filter: None,
                    caster: ControllerConstraint::You,
                    from_zone: Zone::Exile,
                },
                intervening_if: None,
                effect: counter_on_each_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 3,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::permanent().controlled_by(ControllerConstraint::You),
                    from: Some(Zone::Exile),
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: counter_on_each_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// X is Fire Lord Zuko's power as the ability resolves, or as he last existed
/// on the battlefield if he has left.
fn firebending(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let x = script::power_of(state, trig.source).max(0) as usize;
    vec![Effect::AddMana {
        player: trig.controller,
        mana: vec![
            ManaUnit::plain(ManaColor::Red, trig.source).keep_until_end_of_combat();
            x
        ],
    }]
}

fn counter_on_each_creature(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::ids_matching(state, &creatures, trig.controller)
        .into_iter()
        .map(|target| Effect::AddCounters {
            target,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        })
        .collect()
}
