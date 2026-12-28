// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Awaken the Inferno — `{4}{R}` Sorcery.
//! "Awaken the Inferno deals 6 damage to target creature or planeswalker
//! an opponent controls. Put a +1/+1 counter on up to one target creature
//! you control.
//! Basic landcycling {2} ({2}, Discard this card: Search your library for
//! a basic land card, reveal it, put it into your hand, then shuffle.)"

use arcana_core::effects::{CyclingFor, Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Awaken the Inferno");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::typecycling(
            ManaCost::parse("{2}").expect("valid cost"),
            CyclingFor::BASIC_LAND,
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Awaken the Inferno deals 6 damage to target creature or planeswalker an opponent controls. Put a +1/+1 counter on up to one target creature you control.".into(),
                target_requirements: vec![
                    TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .with_types_any(TypeLine(
                                    TypeLine::CREATURE | TypeLine::PLANESWALKER,
                                ))
                                .controlled_by(ControllerConstraint::Opponent),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    },
                    TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::UpTo(1),
                        controller: None,
                    },
                ],
                modal: None,
                effect: resolve,
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(dmg_target)) = entry.targets.targets.first() {
        effects.push(Effect::DealDamage {
            source: entry.source,
            target: DamageTarget::Object(*dmg_target),
            amount: 6,
        });
    }
    if let Some(TargetChoice::Object(counter_target)) = entry.targets.targets.get(1) {
        effects.push(Effect::AddCounters {
            target: *counter_target,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
    }
    effects
}
