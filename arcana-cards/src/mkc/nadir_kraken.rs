// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nadir Kraken — `{1}{U}{U}` 2/3 blue Kraken.
//! "Whenever you draw a card, you may pay {1}. If you do, put a +1/+1
//! counter on this creature and create a 1/1 blue Tentacle creature token."
//!
//! GAP: "you may pay {1}" optional mana cost on trigger resolution is not
//! expressible. Emitting counter + token unconditionally.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nadir Kraken");
    let kraken = reg.interner_mut().intern("Kraken");
    let _tentacle = reg.interner_mut().intern("Tentacle");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kraken);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::CardDrawn {
                player: ControllerConstraint::You,
            },
            // GAP: "you may pay {1}" optional cost not expressible; using None.
            intervening_if: None,
            effect: on_draw,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn on_draw(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let tentacle = reg
        .interner()
        .lookup("Tentacle")
        .expect("Tentacle interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(tentacle);
    let token = TokenDefinition {
        name: tentacle,
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::CreateToken {
            controller: trig.controller,
            token,
        },
    ]
}
