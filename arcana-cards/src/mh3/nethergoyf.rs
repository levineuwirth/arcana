// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nethergoyf — `{B}` */1+* Lhurgoyf.
//! "Nethergoyf's power is equal to the number of card types among cards
//! in your graveyard and its toughness is equal to that number plus 1."
//! Escape—{2}{B}, exile any number of other cards from your graveyard
//! with four or more card types among them.
//!
//! P/T are captured as `*` / `*+1` (PtValue::Star / StarPlus(1)); the
//! characteristic-defining ability (power = # card types in your graveyard,
//! toughness = that + 1) is wired at Layer 7a via a `self_pt_cda` as a printed
//! static. Escape is not in the usable keyword surface — GAP'd.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nethergoyf");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA: power `*` = # card types in your graveyard, toughness `*+1`,
        // resolved at Layer 7a by the printed static.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        // GAP: Escape—{2}{B}, exile any number of other cards … — not in
        // the usable keyword surface.
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

// Power = number of card types among cards in YOUR graveyard;
// toughness = that number plus 1.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    // The delirium count: Kindred is a card type, a token is not a card.
    let n = arcana_core::conditions::graveyard_card_type_count(s, who) as i32;
    (n, n + 1)
}
