// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fire of Orthanc — `{3}{R}` sorcery. "Destroy target artifact or land.
//! Creatures without flying can't block this turn." Each creature
//! without flying is forbidden to block until end of turn.
//! GAP: a creature that arrives later may block (CR 611.2c); a filtered
//! effect installed by a spell dies with the spell (A1.5lz).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fire of Orthanc");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Destroy target artifact or land. Creatures without flying can't block this turn.".into(),
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::LAND))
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
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    let mut effects = vec![Effect::DestroyPermanent { target: *id }];
    // "Creatures without flying can't block this turn."
    // GAP: a creature that arrives later may block (CR 611.2c). A filtered
    // effect would cover it, but one installed by a spell dies with the
    // spell (A1.5lz).
    let grounded = script::ids_matching(
        state,
        &ObjectFilter::creature().without_keyword(KeywordAbility::Flying),
        entry.controller,
    );
    effects.extend(grounded.into_iter().map(|id| Effect::ForbidBlocking {
        target: id,
        duration: Duration::EndOfTurn,
    }));
    effects
}
