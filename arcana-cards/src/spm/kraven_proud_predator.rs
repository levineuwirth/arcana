// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kraven, Proud Predator — `{1}{R}{G}` */4 legendary R/G Human Warrior
//! Villain.
//!
//! * Vigilance.
//! * Top of the Food Chain — Kraven's power is equal to the greatest mana
//!   value among permanents you control. (Self-CDA wired at Layer 7a via
//!   `ContinuousEffect::self_pt_cda` as a printed static; toughness stays the
//!   printed fixed 4.)

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::types::{
    CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kraven, Proud Predator");
    let human = reg.interner_mut().intern("Human");
    let warrior = reg.interner_mut().intern("Warrior");
    let villain = reg.interner_mut().intern("Villain");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(warrior);
    subtypes.0.insert(villain);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Vigilance],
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

// Power = greatest mana value among permanents you control; toughness = 4.
fn cda_pt(s: &GameState, source: ObjectId) -> (i32, i32) {
    let who = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    let max_mv = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == who)
        .map(|o| {
            o.characteristics
                .mana_cost
                .as_ref()
                .map_or(0, |mc| mc.mana_value())
        })
        .max()
        .unwrap_or(0) as i32;
    (max_mv, 4)
}
