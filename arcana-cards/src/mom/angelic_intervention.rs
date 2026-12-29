// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Angelic Intervention — `{1}{W}` instant. "Target creature or
//! planeswalker you control gains protection from colorless or from the
//! color of your choice until end of turn. If it's a creature, put a
//! +1/+1 counter on it."

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, Color, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Angelic Intervention");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target creature or planeswalker you control gains protection from colorless or from the color of your choice until end of turn. If it's a creature, put a +1/+1 counter on it.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent()
                        .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER))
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

fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    // One choice of six, made as the spell resolves.
    let gains = |quality| Effect::GrantKeyword {
        target: *id,
        keyword: KeywordAbility::Protection(quality),
        duration: Duration::EndOfTurn,
    };
    let mut options = vec![("Colorless".to_string(), gains(ProtectionQuality::Colorless))];
    options.extend(Color::all().into_iter().map(|c| (format!("{c:?}"), gains(ProtectionQuality::Color(c)))));
    let mut effects = vec![Effect::ChooseOne { chooser: entry.controller, options }];
    if state.compute_characteristics(*id).is_some_and(|c| c.types.is_creature()) {
        effects.push(Effect::AddCounters {
            target: *id,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
    }
    effects
}
