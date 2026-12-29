// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Malignus — `{3}{R}{R}` */* red Elemental Spirit.
//!
//! Oracle:
//! * "Malignus's power and toughness are each equal to half the highest life
//!   total among your opponents, rounded up." — a characteristic-defining
//!   ability wired at Layer 7a via a printed-static `self_pt_cda`: the
//!   compute takes the maximum life total among the controller's opponents and
//!   halves it rounding up (`(max + 1) / 2`), setting base P/T to `(n, n)`
//!   (symmetric scalar). Reads life-total state scalars (recursion-proof).
//! * "Damage that would be dealt by this creature can't be prevented."

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::replacement::{
    ReplacementCondition, ReplacementDuration, ReplacementEffect, ReplacementKind,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Malignus");
    let elemental = reg.interner_mut().intern("Elemental");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // CDA — P/T each = ceil(highest opponent life / 2) — resolved at 7a.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_replacement(ReplacementEffect {
            source: NULL_OBJECT_ID,
            id: 0,
            condition: ReplacementCondition::WouldDealDamage {
                source_filter: ObjectFilter::this_object(),
                target_filter: TargetFilter::AnyTarget,
                combat: None,
            },
            kind: ReplacementKind::DamageCantBePrevented,
            is_self_replacement: false,
            duration: ReplacementDuration::WhileSourceOnBattlefield,
            state_gate: None,
        }).with_static(star),
    )
}

// Power and toughness each = half the highest life total among the
// controller's opponents, rounded up.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let highest = script::opponents(s, who)
        .into_iter()
        .map(|p| script::life(s, p))
        .max()
        .unwrap_or(0)
        .max(0);
    let n = (highest + 1) / 2;
    (n, n)
}
