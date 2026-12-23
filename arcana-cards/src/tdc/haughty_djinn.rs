// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Haughty Djinn — `{1}{U}{U}` */4 Djinn with Flying.
//!
//! Oracle:
//! * Flying — keyword.
//! * Haughty Djinn's power is equal to the number of instant and sorcery cards
//!   in your graveyard — a characteristic-defining ability, a printed static
//!   at Layer 7a (`self_pt_cda`). Power `*` resolves to the count of
//!   instant/sorcery cards in the controller's graveyard; toughness is the
//!   printed fixed 4.
//! * Instant and sorcery spells you cast cost {1} less to cast — a printed
//!   static, a Layer 6 `spell_cost_modifier` (caster = You, generic_delta =
//!   -1).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Haughty Djinn");
    let djinn = reg.interner_mut().intern("Djinn");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(djinn);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // `*/4` — power is a CDA (`*` = instant/sorcery cards in your
        // graveyard), toughness is the printed fixed 4. Resolved at Layer 7a by
        // the printed static below.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // Instant and sorcery spells you cast cost {1} less.
    let cheaper = vec![ContinuousEffect::spell_cost_modifier(
        NULL_OBJECT_ID,
        ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)),
        ControllerConstraint::You,
        -1,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(CardDefinition::new(name, chars).with_static(star).with_static(cheaper))
}

/// Power = number of instant and sorcery cards in your graveyard; toughness =
/// printed 4.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s
        .objects
        .objects_in_zone(Zone::Graveyard(who))
        .filter(|o| {
            let t = o.characteristics.types;
            t.has(TypeLine::INSTANT) || t.has(TypeLine::SORCERY)
        })
        .count() as i32;
    (n, 4)
}
