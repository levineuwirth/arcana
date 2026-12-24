// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cyclopean Giant — `{2}{B}{B}` 4/2 black creature. "When this creature dies,
//! target land becomes a Swamp. Exile this card."
//!
//! The land's land types are set to Swamp, with no end (CR 305.7); GAP: it
//! keeps the abilities it was printed with. ExileFromGraveyard emitted for
//! self.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cyclopean Giant");
    let zombie = reg.interner_mut().intern("Zombie");
    let giant = reg.interner_mut().intern("Giant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    subtypes.0.insert(giant);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfDies,
                intervening_if: None,
                effect: dies_exile_self,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::new().with_types(TypeLine::LAND.into()),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn dies_exile_self(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "Target land becomes a Swamp": each land's land types are set,
    // with no end (CR 305.7). GAP: it keeps the abilities it was printed
    // with.
    let mut swamp = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Swamp") { swamp.0.insert(sym); }
    let mut effects: Vec<Effect> = trig.targets.targets.iter().filter_map(|t| match t {
        TargetChoice::Object(land) => Some(Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_land_types(
                trig.source, *land, swamp.clone(), Duration::Permanent),
        }),
        _ => None,
    }).collect();
    // Exile self from graveyard as per card text
    effects.push(Effect::ExileFromGraveyard { target: trig.source });
    effects
}
