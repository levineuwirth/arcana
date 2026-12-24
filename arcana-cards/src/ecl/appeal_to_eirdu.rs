// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Appeal to Eirdu — `{3}{W}` instant.
//! "Convoke (Your creatures can help cast this spell. Each creature you tap
//! while casting this spell pays for {1} or one mana of that creature's
//! color.)
//! One or two target creatures each get +2/+1 until end of turn."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Appeal to Eirdu");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        keywords: vec![KeywordAbility::Convoke],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "One or two target creatures each get +2/+1 until end of turn.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Between(1, 2),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    entry
        .targets
        .targets
        .iter()
        .filter_map(|target| match target {
            TargetChoice::Object(id) => Some(Effect::Pump {
                target: *id,
                power: 2,
                toughness: 1,
                duration: Duration::EndOfTurn,
                keywords: vec![],
            }),
            _ => None,
        })
        .collect()
}
