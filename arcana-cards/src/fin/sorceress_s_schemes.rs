// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sorceress's Schemes — `{3}{R}` Sorcery.
//! Return target instant or sorcery card from your graveyard or exiled card
//! with flashback you own to your hand. Add `{R}`.
//! Flashback `{4}{R}`.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef, dispatch_modal_effect,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, ManaColor, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sorceress's Schemes");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Flashback(
            ManaCost::parse("{4}{R}").expect("valid cost"),
        )],
        ..Default::default()
    };

    let graveyard_clause = ModeClause {
        text: "Return target instant or sorcery card from your graveyard to your hand. Add {R}."
            .into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Card {
                zone: Zone::Graveyard(0),
                filter: ObjectFilter::new()
                    .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))
                    .excluding_source(),
            }
            .owned_by(ControllerConstraint::You),
            count: TargetCount::Exactly(1),
            controller: Some(ControllerConstraint::You),
        }],
    };
    let exile_clause = ModeClause {
        text: "Return target exiled card with flashback you own to your hand. Add {R}.".into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Card {
                zone: Zone::Exile,
                filter: ObjectFilter {
                    custom: Some(is_face_up_flashback),
                    ..ObjectFilter::default()
                }
                .excluding_source(),
            }
            .owned_by(ControllerConstraint::You),
            count: TargetCount::Exactly(1),
            controller: None,
        }],
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Return target instant or sorcery card from your graveyard or exiled card with flashback you own to your hand. Add {R}.".into(),
                target_requirements: Vec::new(),
                modal: Some(ModalSpec {
                    min_modes: 1,
                    max_modes: 1,
                    clauses: vec![graveyard_clause, exile_clause],
                }),
                effect: dispatch_modal_effect,
            })
            .with_mode_effects(vec![resolve, resolve]),
    )
}

fn is_face_up_flashback(obj: &GameObject, _state: &GameState) -> bool {
    !obj.status.face_down
        && obj
            .characteristics
            .keywords
            .iter()
            .any(|kw| matches!(kw, KeywordAbility::Flashback(_)))
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::ReturnToHand { target: *id },
        Effect::AddMana {
            player: entry.controller,
            mana: vec![ManaUnit::plain(ManaColor::Red, entry.source)],
        },
    ]
}
