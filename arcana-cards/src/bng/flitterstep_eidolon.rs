// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Flitterstep Eidolon — `{1}{U}` 1/1 Enchantment Creature — Spirit.
//! "This creature can't be blocked." (a printed static).
//!
//! GAP: "Bestow {5}{U}" — `Bestow` is not in the usable `KeywordAbility`
//! surface; the alternate aura-cast mode is not modeled. Omitted.
//!
//! "Enchanted creature gets +1/+1 and can't be blocked." — a second printed
//! static (`attached_pt` + `attached_cant_be_blocked`), inert until the
//! bestowed mode exists: it reads what this permanent is attached to.

use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Flitterstep Eidolon");
    let spirit = reg.interner_mut().intern("Spirit");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spirit);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // "This creature can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    // "Enchanted creature gets +1/+1 and can't be blocked." Both parts follow the
    // creature this is attached to, so they do nothing until Bestow is modeled.
    let bestowed = vec![
        ContinuousEffect::attached_pt(NULL_OBJECT_ID, 1, 1, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_cant_be_blocked(
            NULL_OBJECT_ID,
            Duration::WhileSourceOnBattlefield,
        ),
    ];
    reg.register(
        CardDefinition::new(name, chars).with_static(unblockable).with_static(bestowed),
    )
}
