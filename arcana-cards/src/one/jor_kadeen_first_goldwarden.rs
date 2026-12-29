// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jor Kadeen, First Goldwarden — `{R}{W}` 2/2 Legendary Human Rebel. Trample.
//! "Whenever Jor Kadeen attacks, it gets +X/+X until end of turn, where X is the
//! number of equipped creatures you control. Then if Jor Kadeen's power is 4 or
//! greater, draw a card."

use arcana_core::effects::Effect;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::effects::KeywordAbility;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jor Kadeen, First Goldwarden");
    let human = reg.interner_mut().intern("Human");
    let rebel = reg.interner_mut().intern("Rebel");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rebel);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfAttacks,
            intervening_if: None,
            effect: attack_pump,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn attack_pump(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let equipped = ObjectFilter::creature().equipped().controlled_by(ControllerConstraint::You);
    let x = script::count_matching(state, &equipped, trig.controller) as i32;
    let mut effects = Vec::new();
    if x > 0 {
        effects.push(Effect::Pump {
            target: trig.source,
            power: x,
            toughness: x,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        });
    }
    // "Then if Jor Kadeen's power is 4 or greater": with the +X/+X on it.
    if script::power_of(state, trig.source) + x >= 4 {
        effects.push(Effect::DrawCards { player: trig.controller, count: 1 });
    }
    effects
}
