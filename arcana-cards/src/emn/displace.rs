// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Displace — `{2}{U}` instant. "Exile up to two target creatures you control,
//! then return those cards to the battlefield under their owner's control."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Displace");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Exile up to two target creatures you control, then return those cards to the battlefield under their owner's control.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You)
                    ),
                    count: TargetCount::UpTo(2),
                    controller: None,
                }],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let ids: Vec<ObjectId> = entry.targets.targets.iter()
        .filter_map(|t| match t { TargetChoice::Object(id) => Some(*id), _ => None })
        .collect();
    if ids.is_empty() { return Vec::new(); }
    // They are exiled at once; then each return finds the card this
    // resolution exiled (CR 400.7j).
    let mut effects = vec![Effect::ForEach {
        targets: ids.clone(),
        effect: Box::new(Effect::ExilePermanent { target: NULL_OBJECT_ID }),
    }];
    effects.extend(ids.into_iter().map(|id| Effect::ReturnFromExileToBattlefield { target: id }));
    effects
}
