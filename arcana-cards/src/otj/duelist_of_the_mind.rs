// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Duelist of the Mind — `{1}{U}` */3 Creature — Human Advisor (blue).
//!
//! Oracle:
//! * Flying, vigilance — evergreen keywords.
//! * "Duelist of the Mind's power is equal to the number of cards you've drawn
//!   this turn." — an ASYMMETRIC characteristic-defining ability (power `*`,
//!   toughness fixed 3) wired at Layer 7a via a printed-static `self_pt_cda`:
//!   the compute reads cards drawn this turn for power and
//!   returns the printed fixed toughness 3 on the non-`*` axis → `(drawn, 3)`.
//! * "Whenever you commit a crime, you may draw a card. If you do, discard a
//!   card. This ability triggers only once each turn." — GAP: "commit a crime"
//!   has no matching `TriggerCondition` variant.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Duelist of the Mind");
    let human = reg.interner_mut().intern("Human");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(advisor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA — power = cards drawn this turn; toughness fixed 3 — at 7a.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: "Whenever you commit a crime ..." has no matching TriggerCondition.
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

// Power = cards drawn this turn by the controller; toughness is the fixed 3.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let p = script::cards_drawn_this_turn(s, who) as i32;
    (p, 3)
}
