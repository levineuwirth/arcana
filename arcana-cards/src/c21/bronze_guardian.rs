// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bronze Guardian — `{4}{W}` */5 Artifact Creature — Golem.
//! "Double strike
//!  Ward {2}
//!  Other artifacts you control have ward {2}.
//!  Bronze Guardian's power is equal to the number of artifacts you
//!  control."
//!
//! Double strike and Ward {2} are keywords. The characteristic-defining "power equal to the
//! number of artifacts you control" is set at Layer 7a by a printed static
//! (scalar compute); toughness is the printed fixed 5, returned
//! unchanged so the 7a SET preserves it.

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bronze Guardian");
    let golem = reg.interner_mut().intern("Golem");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(golem);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![
            KeywordAbility::DoubleStrike,
            KeywordAbility::Ward(ManaCost::parse("{2}").expect("valid cost")),
        ],
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        cda_pt,
        Duration::WhileSourceOnBattlefield,
    )];
    // "Other artifacts you control have ward {2}."
    let other_artifacts = ObjectFilter::permanent()
        .with_types(TypeLine::ARTIFACT.into())
        .excluding_source()
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                other_artifacts,
                KeywordAbility::Ward(ManaCost::parse("{2}").expect("valid cost")),
                Duration::WhileSourceOnBattlefield,
            )])
            .with_static(star),
    )
}

fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let n = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == who && o.characteristics.types.is_artifact())
        .count() as i32;
    // Only power is `*`; the SET overwrites both, so return the printed 5.
    (n, 5)
}
