// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nibelheim Aflame — `{2}{R}{R}` Sorcery.
//! "Choose target creature you control. It deals damage equal to its power to
//! each other creature. If this spell was cast from a graveyard, discard your
//! hand and draw four cards.
//! Flashback `{5}{R}{R}`."

use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nibelheim Aflame");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{5}{R}{R}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Choose target creature you control. It deals damage equal to its power to each other creature. If this spell was cast from a graveyard, discard your hand and draw four cards."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(
    state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(chosen)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let mut effects = Vec::new();
    let power = script::power_of(state, *chosen).max(0) as u32;
    if power > 0 {
        for other in script::ids_matching(
            state,
            &ObjectFilter::creature(),
            entry.controller,
        ) {
            if other != *chosen {
                effects.push(Effect::DealDamage {
                    source: *chosen,
                    target: DamageTarget::Object(other),
                    amount: power,
                });
            }
        }
    }
    let is_copy = state.objects.get(entry.id).is_some_and(|o| o.is_spell_copy);
    if matches!(entry.cast_from_zone, Zone::Graveyard(_)) && !is_copy {
        let hand_n = script::hand_size(state, entry.controller);
        if hand_n > 0 {
            effects.push(Effect::Discard {
                player: entry.controller,
                count: hand_n,
                choice: DiscardChoice::ControllerChooses,
            });
        }
        effects.push(Effect::DrawCards {
            player: entry.controller,
            count: 4,
        });
    }
    effects
}
