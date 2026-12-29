// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Pull Through the Weft — `{3}{G}{G}` sorcery. "Return up to two target
//! nonland permanent cards from your graveyard to your hand, then return up
//! to two target land cards from your graveyard to the battlefield tapped."
//! A card cannot be in both groups (nonland, land), so its type says which it
//! was chosen for: to hand first, then the lands onto the battlefield tapped.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Pull Through the Weft");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Return up to two target nonland permanent cards from your graveyard to your hand, then return up to two target land cards from your graveyard to the battlefield tapped.".into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::permanent().without_types(TypeLine::LAND.into()),
                    },
                    count: TargetCount::UpTo(2),
                    controller: Some(ControllerConstraint::You),
                },
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new().with_types(TypeLine::LAND.into()),
                    },
                    count: TargetCount::UpTo(2),
                    controller: Some(ControllerConstraint::You),
                },
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = Vec::new();
    let mut lands = Vec::new();
    for t in entry.targets.targets.iter() {
        let TargetChoice::Object(id) = t else { continue; };
        if state.objects.get(*id).is_some_and(|o| o.characteristics.types.is_land()) {
            lands.push(Effect::ReturnFromGraveyardAs { target: *id, controller: None, tapped: true, transformed: false, counters: Vec::new(), becomes: Vec::new() });
        } else {
            effects.push(Effect::ReturnFromGraveyardToHand { target: *id });
        }
    }
    effects.extend(lands);
    effects
}
