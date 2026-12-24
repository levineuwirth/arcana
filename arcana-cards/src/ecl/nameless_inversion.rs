// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nameless Inversion — `{1}{B}` Kindred Instant — Shapeshifter.
//! "Changeling (This card is every creature type.)
//! Target creature gets +3/-3 and loses all creature types until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nameless Inversion");
    let shapeshifter = reg.interner_mut().intern("Shapeshifter");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(shapeshifter);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::INSTANT),
        subtypes,
        keywords: vec![KeywordAbility::Changeling],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target creature gets +3/-3 and loses all creature types until end of turn."
                .into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::Pump {
            target: *id,
            power: 3,
            toughness: -3,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        },
        // Setting its creature types to none removes every one it has, a
        // changeling's included, and leaves its other subtypes.
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_creature_types(
                entry.source,
                *id,
                SubtypeSet::default(),
                Duration::EndOfTurn,
            ),
        },
    ]
}
