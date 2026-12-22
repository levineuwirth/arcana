// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dathon and Picard at El-Adrel — `{2}{G}` instant.
//!
//! Choose one —
//! • Temba, His Arms Wide — Target creature gets +3/+3 and gains trample until
//!   end of turn.
//! • Shaka, When the Walls Fell — Each opponent sacrifices a nontoken artifact
//!   or enchantment of their choice.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dathon and Picard at El-Adrel");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose one —\n\
               • Temba, His Arms Wide — Target creature gets +3/+3 and gains trample until end \
               of turn.\n\
               • Shaka, When the Walls Fell — Each opponent sacrifices a nontoken artifact or \
               enchantment of their choice."
            .into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 1,
            max_modes: 1,
            clauses: vec![
                ModeClause {
                    text: "Temba, His Arms Wide — Target creature gets +3/+3 and gains trample \
                           until end of turn."
                        .into(),
                    target_requirements: vec![TargetRequirement::target_creature()],
                },
                ModeClause {
                    text: "Shaka, When the Walls Fell — Each opponent sacrifices a nontoken \
                           artifact or enchantment of their choice."
                        .into(),
                    target_requirements: vec![],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_temba, mode_shaka]),
    )
}

fn mode_temba(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Pump {
        target: *id,
        power: 3,
        toughness: 3,
        duration: Duration::EndOfTurn,
        keywords: vec![KeywordAbility::Trample],
    }]
}

fn mode_shaka(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let filter = ObjectFilter::permanent()
        .with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT))
        .nontoken();
    script::opponents(state, entry.controller)
        .into_iter()
        .filter(|&opp| state.player(opp).is_alive())
        .map(|opp| Effect::Sacrifice {
            player: opp,
            filter: filter.clone(),
            count: 1,
        })
        .collect()
}
