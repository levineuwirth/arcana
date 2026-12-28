// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cosmotronic Wave — `{3}{R}` sorcery. "Cosmotronic Wave deals 1 damage
//! to each creature your opponents control. Creatures your opponents
//! control can't block this turn." The second sentence is a filtered
//! restriction until end of turn, so it also holds a creature that arrives
//! later (CR 611.2c).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cosmotronic Wave");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Cosmotronic Wave deals 1 damage to each creature your opponents control. Creatures your opponents control can't block this turn.".into(),
            target_requirements: vec![],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let theirs = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
    vec![
        Effect::ForEach {
            targets: script::ids_matching(state, &theirs, entry.controller),
            effect: Box::new(Effect::DealDamage {
                source: entry.source,
                target: DamageTarget::Object(NULL_OBJECT_ID),
                amount: 1,
            }),
        },
        // "Creatures your opponents control can't block this turn."
        // A rule for the turn, not a change to the creatures there: it also
        // holds one that arrives later (CR 611.2c).
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::filtered_cant_block(entry.source, theirs, Duration::EndOfTurn),
        },
    ]
}
