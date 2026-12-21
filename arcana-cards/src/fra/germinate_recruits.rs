// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Germinate Recruits — `{2}{W}` instant, "Create X 2/2 colorless Wizard Soldier
//! creature tokens named Cadet, where X is the amount of life you gained this turn."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Germinate Recruits");
    let _cadet = reg.interner_mut().intern("Cadet");
    let _wizard = reg.interner_mut().intern("Wizard");
    let _soldier = reg.interner_mut().intern("Soldier");

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Create X 2/2 colorless Wizard Soldier creature tokens named Cadet, where X \
                   is the amount of life you gained this turn."
                .into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let x = script::life_gained_this_turn(state, entry.controller);
    if x == 0 {
        return Vec::new();
    }
    let cadet = reg
        .interner()
        .lookup("Cadet")
        .expect("Cadet interned during register()");
    let wizard = reg
        .interner()
        .lookup("Wizard")
        .expect("Wizard interned during register()");
    let soldier = reg
        .interner()
        .lookup("Soldier")
        .expect("Soldier interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wizard);
    subtypes.0.insert(soldier);
    let token = TokenDefinition {
        name: cadet,
        colors: ColorSet::colorless(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: Vec::new(),
        abilities: Vec::new(),
    };
    (0..x)
        .map(|_| Effect::CreateToken {
            controller: entry.controller,
            token: token.clone(),
        })
        .collect()
}
