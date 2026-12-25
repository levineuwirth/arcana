// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Prishe's Wanderings — `{2}{G}` instant. "Search your library for a
//! basic land card or Town card, put it onto the battlefield tapped,
//! then shuffle." Plus a +1/+1 counter rider on a creature you control.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, CounterKind, SmallString, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Prishe's Wanderings");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Search your library for a basic land card or Town card, put it onto the battlefield tapped, then shuffle. When you search your library this way, put a +1/+1 counter on target creature you control.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

const TOWN: SmallString = listed_subtype("Town");

fn is_basic_land_or_town(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic()) || chars.subtypes.contains(TOWN)
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    // GAP: "When you search your library this way" is a triggered ability that
    // targets as it triggers; here the spell itself targets the creature.
    let mut effects = vec![Effect::TutorToBattlefield {
        player: entry.controller,
        filter: ObjectFilter {
            custom: Some(is_basic_land_or_town),
            ..ObjectFilter::default()
        },
        tapped: true,
    }];
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        effects.push(Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
    }
    effects
}
