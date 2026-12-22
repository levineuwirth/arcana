// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dovin's Dismissal — `{2}{W}{U}` instant. "Put up to one target
//! tapped creature on top of its owner's library. You may search your
//! library and/or graveyard for a card named Dovin, Architect of
//! Law, ..."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dovin's Dismissal");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{U}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Put up to one target tapped creature on top of its \
                       owner's library. You may search your library and/or \
                       graveyard for a card named Dovin, Architect of Law, \
                       reveal it, and put it into your hand. If you search \
                       your library this way, shuffle.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().tapped_only(),
                    ),
                    count: TargetCount::UpTo(1),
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
    // GAP: the optional named-card search across library/graveyard is
    // not expressible; emit the put-on-top-of-library only.
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        vec![Effect::PutOnTopOfLibrary { target: *id }]
    } else {
        Vec::new()
    }
}
