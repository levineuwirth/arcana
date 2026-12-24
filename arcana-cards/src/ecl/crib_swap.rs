// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Crib Swap — `{2}{W}` Kindred Instant — Shapeshifter.
//! "Changeling (This card is every creature type.)
//! Exile target creature. Its controller creates a 1/1 colorless Shapeshifter
//! creature token with changeling."

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Crib Swap");
    let shapeshifter = reg.interner_mut().intern("Shapeshifter");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::INSTANT),
        subtypes,
        keywords: vec![KeywordAbility::Changeling],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Exile target creature. Its controller creates a 1/1 colorless Shapeshifter creature token with changeling.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    // Read before the exile: the creature's controller as it left.
    let controller = script::target_controller(state, *id, entry.controller);
    let shapeshifter = reg.interner().lookup("Shapeshifter").expect("interned in register");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);
    vec![
        Effect::ExilePermanent { target: *id },
        Effect::CreateToken {
            controller,
            token: TokenDefinition {
                name: shapeshifter,
                colors: ColorSet::colorless(),
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                keywords: vec![KeywordAbility::Changeling],
                abilities: vec![],
            },
        },
    ]
}
