// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Angry Mob — `{2}{W}{W}` Human with Trample.
//! Power/toughness are 2 plus the number of Swamps your opponents
//! control during your turn, and 2 on other turns.
//!
//! The `2+*` is two printed statics: 2 while it is on the battlefield, and
//! over that, during your turn, 2 plus the Swamps your opponents control.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, StarTerm};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Angry Mob");
    let human = reg.interner_mut().intern("Human");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::StarPlus(2)),
        toughness: Some(PtValue::StarPlus(2)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    // The printed `2+*`. The second static applies after the first and only
    // during your turn; on other turns the first leaves 2/2.
    let swamp = reg.interner_mut().intern("Swamp");
    let swamps = StarTerm::Matching(vec![ObjectFilter::permanent()
        .with_subtype_sym(swamp)
        .controlled_by(ControllerConstraint::Opponent)]);
    let other_turns = vec![ContinuousEffect::self_pt_from_sum(
        NULL_OBJECT_ID, 2, vec![], Duration::WhileSourceOnBattlefield)];
    let your_turn = vec![ContinuousEffect::self_pt_from_sum(
        NULL_OBJECT_ID, 2, vec![swamps], Duration::WhileControllerTurn)];

    reg.register(CardDefinition::new(name, chars).with_static(other_turns).with_static(your_turn))
}
