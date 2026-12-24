// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Wanderwine Farewell — `{5}{U}{U}` Kindred Sorcery — Merfolk.
//! "Convoke
//!  Return one or two target nonland permanents to their owners' hands. Then
//!  if you control a Merfolk, create a 1/1 white and blue Merfolk creature
//!  token for each permanent returned to its owner's hand this way."

use arcana_core::effects::{Condition, Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Wanderwine Farewell");
    let merfolk = reg.interner_mut().intern("Merfolk");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(merfolk);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::SORCERY),
        subtypes,
        keywords: vec![KeywordAbility::Convoke],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Return one or two target nonland permanents to their owners' hands. Then if you control a Merfolk, create a 1/1 white and blue Merfolk creature token for each permanent returned to its owner's hand this way.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent().without_types(TypeLine::LAND.into()),
                ),
                count: TargetCount::Between(1, 2),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    // A target that has become illegal names no permanent: it is not
    // returned and makes no token.
    let returned: Vec<ObjectId> = entry
        .targets
        .targets
        .iter()
        .filter_map(|t| match t {
            TargetChoice::Object(id) if script::on_battlefield(state, *id, 1) == 1 => Some(*id),
            _ => None,
        })
        .collect();
    let merfolk = reg.interner().lookup("Merfolk").expect("interned in register");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(merfolk);
    let token = Effect::CreateToken {
        controller: entry.controller,
        token: TokenDefinition {
            name: merfolk,
            colors: ColorSet::white() | ColorSet::blue(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        },
    };
    let tokens = vec![token; returned.len()];
    vec![
        Effect::ForEach {
            targets: returned,
            effect: Box::new(Effect::ReturnToHand { target: NULL_OBJECT_ID }),
        },
        // Looked at after the return, so a Merfolk returned this way does
        // not count.
        Effect::Conditional {
            condition: Condition::ControlPermanentMatching(
                script::subtype_filter(reg, "Merfolk")
                    .controlled_by(ControllerConstraint::Player(entry.controller)),
            ),
            then: Box::new(Effect::Sequence(tokens)),
            otherwise: None,
        },
    ]
}
