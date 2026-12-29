// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Faerie Tauntings — `{2}{B}` Kindred Enchantment — Faerie.
//!
//! Whenever you cast a spell during an opponent's turn, you may have each
//! opponent lose 1 life.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Faerie Tauntings");
    let faerie = reg.interner_mut().intern("Faerie");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(faerie);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::ENCHANTMENT),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: None,
                    caster: ControllerConstraint::You,
                },
                intervening_if: Some(during_an_opponents_turn),
                effect: taunt,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        )
        // "during an opponent's turn" says which spells trigger it; it is no "if".
        .with_trigger_time_condition(1),
    )
}

/// "during an opponent's turn"
fn during_an_opponents_turn(s: &GameState, src: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    !conditions::is_your_turn(s, src, you)
}

/// "…you may have each opponent lose 1 life."
fn taunt(state: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    let effects = script::opponents(state, trig.controller)
        .into_iter()
        .map(|p| Effect::LoseLife { player: p, amount: 1 })
        .collect();
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(effects)),
        otherwise: None,
    }]
}
