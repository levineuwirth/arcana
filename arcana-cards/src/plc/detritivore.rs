// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Detritivore — `{2}{R}{R}` */* Lhurgoyf.
//!
//! Oracle:
//! * Detritivore's power and toughness are each equal to the number of
//!   nonbasic land cards in your opponents' graveyards. — a
//!   characteristic-defining ability (symmetric `*/*`), wired at Layer 7a
//!   via a printed-static self_pt_cda whose compute counts nonbasic
//!   land cards across every opponent's graveyard and returns `(n, n)`.
//!   (`self_pt_from_match` counts BATTLEFIELD permanents, not graveyard
//!   cards, so the scalar compute fn is used.) Bones use `PtValue::Star`.
//! * Suspend X—`{X}{3}{R}`. (GAP: Suspend is not in the supported keyword
//!   surface and the X-suspend cost is not expressible.)
//! * Whenever a time counter is removed from this card while it's exiled,
//!   destroy target nonbasic land. (GAP: there is no counter-removal /
//!   exile-zone time-counter trigger condition variant.)

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Detritivore");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        // GAP: Suspend X (unsupported keyword + X-suspend cost).
        keywords: vec![],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // GAP: the "time counter removed while exiled → destroy target nonbasic
    // land" trigger has no matching TriggerCondition variant (no
    // counter-removal / exile-zone time-counter trigger).
    reg.register(
        CardDefinition::new(name, chars).with_static(star),
    )
}

// Power and toughness each = nonbasic land cards in your opponents'
// graveyards.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let mut n = 0i32;
    for opp in script::opponents(s, who) {
        n += s
            .objects
            .objects_in_zone(Zone::Graveyard(opp))
            .filter(|o| {
                o.characteristics.types.is_land() && !o.characteristics.supertypes.is_basic()
            })
            .count() as i32;
    }
    (n, n)
}
