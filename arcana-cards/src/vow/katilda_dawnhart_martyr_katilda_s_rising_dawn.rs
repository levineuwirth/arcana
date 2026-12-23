// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Katilda, Dawnhart Martyr // Katilda's Rising Dawn
//!
//! Front face: `{1}{W}{W}` Legendary Creature — Spirit Warlock
//! Flying, lifelink, protection from Vampires (GAP: Protection not modeled).
//! Power and toughness each equal to the number of permanents you control
//! that are Spirits and/or enchantments.
//! The `*` is a printed static: one count over two filters, a Spirit you
//!   control or an enchantment you control, a permanent that is both once.
//! Disturb {3}{W}{W} (GAP: Disturb cast-from-graveyard not modeled).
//!
//! Back face (transform): Legendary Enchantment — Aura
//! Enchant creature; enchanted creature has flying, lifelink, protection from
//! Vampires, and gets +X/+X where X = number of Spirits and/or enchantments
//! you control (GAP: all of back-face Aura abilities not modeled via
//! back-face triggered/static system; back-face-only triggered ability not
//! modeled).

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, StarTerm};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Katilda, Dawnhart Martyr");
    let spirit_sub = reg.interner_mut().intern("Spirit");
    let warlock_sub = reg.interner_mut().intern("Warlock");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit_sub);
    subtypes.0.insert(warlock_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        // GAP: Protection from Vampires not modeled (Protection keyword not in engine surface).
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Lifelink],
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Katilda's Rising Dawn");
    let aura_sub = reg.interner_mut().intern("Aura");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(aura_sub);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::white(),
            types: TypeLine::ENCHANTMENT.into(),
            subtypes: back_subtypes,
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            // GAP: back face is an Aura — enchant creature, flying/lifelink/protection/+X/+X
            // not modeled; back-face-only triggered ability not modeled.
            ..Default::default()
        },
        spell_ability: None,
    };

    // GAP: Disturb (cast from graveyard transformed) not modeled.
    // GAP: "If Katilda's Rising Dawn would be put into a graveyard from anywhere,
    // exile it instead" — replacement effect not modeled.
    // GAP: back-face-only triggered ability not modeled.

    // The printed `*`: the permanents you control that are Spirits and/or
    // enchantments, each once. The front face's alone.
    let star = vec![ContinuousEffect::self_pt_from_sum(
        NULL_OBJECT_ID,
        0,
        vec![StarTerm::Matching(vec![
            ObjectFilter::permanent().with_subtype_sym(spirit_sub).controlled_by(ControllerConstraint::You),
            ObjectFilter::permanent().with_types(TypeLine::ENCHANTMENT.into()).controlled_by(ControllerConstraint::You),
        ])],
        Duration::WhileSourceShowsFace(0),
    )];

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(star)
            .with_transform_back(back),
    )
}
