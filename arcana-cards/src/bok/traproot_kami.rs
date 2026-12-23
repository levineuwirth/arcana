// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Traproot Kami — `{G}` 0/* Creature — Spirit.
//! Defender, Reach.
//! Traproot Kami's toughness is equal to the number of Forests on the battlefield.
//!
//! Asymmetric subtype CDA (power fixed 0, toughness = the count): wired at
//! Layer 7a via `self_pt_from_match_asym` over a Forest-subtype filter (the
//! filter is built in `register`, which has the interner to name "Forest").

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Traproot Kami");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Star),
        keywords: vec![KeywordAbility::Defender, KeywordAbility::Reach],
        ..Default::default()
    };

    // Toughness = Forests on the battlefield (all controllers); power fixed 0.
    let star = {
        let forests = ObjectFilter::permanent().with_subtype_sym(reg.interner_mut().intern("Forest"));
        vec![ContinuousEffect::self_pt_from_match_asym(
            NULL_OBJECT_ID,
            forests,
            /*count_is_power=*/ false,
            /*other_fixed=*/ 0,
            Duration::WhileSourceOnBattlefield,
        )]
    };
    reg.register(CardDefinition::new(name, chars).with_static(star))
}
