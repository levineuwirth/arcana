// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! How to Start a Riot — `{2}{R}` Instant — Lesson.
//! "Target creature gains menace until end of turn.
//! Creatures target player controls get +2/+0 until end of turn."
//!
//! The creatures pumped are those the player controls as this resolves
//! (CR 611.2c).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("How to Start a Riot");
    let lesson = reg.interner_mut().intern("Lesson");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lesson);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target creature gains menace until end of turn. Creatures target player controls get +2/+0 until end of turn."
                .into(),
            target_requirements: vec![
                TargetRequirement::target_creature(),
                TargetRequirement::target_player(),
            ],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    // One target per clause, in clause order. A target that has become illegal
    // keeps its place as an id that names nothing, so the other is unaffected.
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        effects.push(Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Menace,
            duration: Duration::EndOfTurn,
        });
    }
    if let Some(TargetChoice::Player(player)) = entry.targets.targets.get(1) {
        let their_creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
        // "You" in the filter is the targeted player.
        effects.extend(script::ids_matching(state, &their_creatures, *player).into_iter().map(
            |target| Effect::Pump {
                target,
                power: 2,
                toughness: 0,
                duration: Duration::EndOfTurn,
                keywords: vec![],
            },
        ));
    }
    effects
}
