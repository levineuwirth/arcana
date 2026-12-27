// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cosmotronic Wave — `{3}{R}` sorcery. "Cosmotronic Wave deals 1 damage
//! to each creature your opponents control. Creatures your opponents
//! control can't block this turn." Each of those creatures is forbidden to
//! block until end of turn.
//! GAP: a creature that arrives later may block (CR 611.2c); a filtered
//! effect installed by a spell dies with the spell (A1.5lz).

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::layers::Duration;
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
    let theirs = script::ids_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
        entry.controller,
    );
    let mut effects = vec![Effect::ForEach {
        targets: theirs.clone(),
        effect: Box::new(Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(NULL_OBJECT_ID),
            amount: 1,
        }),
    }];
    // "Creatures your opponents control can't block this turn."
    // GAP: a creature that arrives later may block (CR 611.2c). A filtered
    // effect would cover it, but one installed by a spell dies with the
    // spell (A1.5lz).
    effects.extend(theirs.into_iter().map(|id| Effect::ForbidBlocking {
        target: id,
        duration: Duration::EndOfTurn,
    }));
    effects
}
