// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Enter the Avatar State — `{W}` Instant — Lesson.
//! "Until end of turn, target creature you control becomes an Avatar in
//! addition to its other types and gains flying, first strike, lifelink, and
//! hexproof."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Enter the Avatar State");
    let lesson = reg.interner_mut().intern("Lesson");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lesson);
    reg.interner_mut().intern("Avatar");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Until end of turn, target creature you control becomes an Avatar in addition to its other types and gains flying, first strike, lifelink, and hexproof."
                .into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let mut avatar = SubtypeSet::default();
    avatar.0.insert(reg.interner().lookup("Avatar").expect("Avatar interned during register()"));
    let mut effects = vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_subtypes(entry.source, *id, avatar, Duration::EndOfTurn),
    }];
    for keyword in [
        KeywordAbility::Flying,
        KeywordAbility::FirstStrike,
        KeywordAbility::Lifelink,
        KeywordAbility::Hexproof,
    ] {
        effects.push(Effect::GrantKeyword { target: *id, keyword, duration: Duration::EndOfTurn });
    }
    effects
}
