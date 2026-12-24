// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Brigid's Command — `{1}{G}{W}` Kindred Sorcery — Kithkin.
//! "Choose two —
//! • Create a token that's a copy of target Kithkin you control.
//! • Target player creates a 1/1 green and white Kithkin creature token.
//! • Target creature you control gets +3/+3 until end of turn.
//! • Target creature you control fights target creature an opponent controls."
//!
//! The first three modes have one target each and the fourth, last in card
//! order, has two, so a chosen mode's targets start at that mode's position
//! among the chosen modes.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    dispatch_modal_effect, CardDefinition, CardRegistry, ModalSpec, ModeClause, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Brigid's Command");
    let kithkin = reg.interner_mut().intern("Kithkin");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kithkin);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::SORCERY),
        subtypes,
        ..Default::default()
    };
    let spell = SpellAbilityDef {
        text: "Choose two —\n• Create a token that's a copy of target Kithkin you control.\n• Target player creates a 1/1 green and white Kithkin creature token.\n• Target creature you control gets +3/+3 until end of turn.\n• Target creature you control fights target creature an opponent controls.".into(),
        target_requirements: vec![],
        modal: Some(ModalSpec {
            min_modes: 2,
            max_modes: 2,
            clauses: vec![
                ModeClause {
                    text: "Create a token that's a copy of target Kithkin you control.".into(),
                    target_requirements: vec![TargetRequirement {
                        filter: TargetFilter::Permanent(
                            ObjectFilter::permanent()
                                .with_subtype_sym(kithkin)
                                .controlled_by(ControllerConstraint::You),
                        ),
                        count: TargetCount::Exactly(1),
                        controller: None,
                    }],
                },
                ModeClause {
                    text: "Target player creates a 1/1 green and white Kithkin creature token.".into(),
                    target_requirements: vec![TargetRequirement::target_player()],
                },
                ModeClause {
                    text: "Target creature you control gets +3/+3 until end of turn.".into(),
                    target_requirements: vec![target_creature_of(ControllerConstraint::You)],
                },
                ModeClause {
                    text: "Target creature you control fights target creature an opponent controls.".into(),
                    target_requirements: vec![
                        target_creature_of(ControllerConstraint::You),
                        target_creature_of(ControllerConstraint::Opponent),
                    ],
                },
            ],
        }),
        effect: dispatch_modal_effect,
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(spell)
            .with_mode_effects(vec![mode_copy, mode_token, mode_pump, mode_fight]),
    )
}

fn target_creature_of(controller: ControllerConstraint) -> TargetRequirement {
    TargetRequirement {
        filter: TargetFilter::Permanent(ObjectFilter::creature().controlled_by(controller)),
        count: TargetCount::Exactly(1),
        controller: None,
    }
}

/// The targets from the first one of mode `mode` on.
fn targets_from_mode(entry: &StackEntry, mode: usize) -> &[TargetChoice] {
    entry
        .modes
        .first()
        .and_then(|choice| choice.mode_indices.iter().position(|&m| m == mode))
        .and_then(|start| entry.targets.targets.get(start..))
        .unwrap_or(&[])
}

fn mode_copy(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = targets_from_mode(entry, 0).first() else {
        return Vec::new();
    };
    vec![Effect::CopyPermanent { target: *id }]
}

fn mode_token(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Player(p)) = targets_from_mode(entry, 1).first() else {
        return Vec::new();
    };
    let kithkin = reg.interner().lookup("Kithkin").expect("interned in register");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kithkin);
    vec![Effect::CreateToken {
        controller: *p,
        token: TokenDefinition {
            name: kithkin,
            colors: ColorSet::green() | ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}

fn mode_pump(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = targets_from_mode(entry, 2).first() else {
        return Vec::new();
    };
    vec![Effect::Pump {
        target: *id,
        power: 3,
        toughness: 3,
        duration: Duration::EndOfTurn,
        keywords: vec![],
    }]
}

fn mode_fight(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let [TargetChoice::Object(yours), TargetChoice::Object(theirs), ..] =
        targets_from_mode(entry, 3)
    else {
        return Vec::new();
    };
    vec![Effect::Fight { a: *yours, b: *theirs }]
}
