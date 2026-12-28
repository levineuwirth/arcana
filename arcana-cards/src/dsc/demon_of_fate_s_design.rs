// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Demon of Fate's Design — `{4}{B}{B}` 6/6 Enchantment Creature — Demon with Flying, Trample.
//!
//! * Flying, Trample (keywords).
//! * "Once during each of your turns, you may cast an enchantment spell by
//!   paying life equal to its mana value rather than its mana cost." —
//!   alternative-cost casting permission; no primitive. GAP'd.
//! * "{2}{B}, Sacrifice another enchantment: This creature gets +X/+0 until end
//!   of turn, where X is the sacrificed enchantment's mana value."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Demon of Fate's Design");
    let demon = reg.interner_mut().intern("Demon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(demon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(6)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Trample],
        ..Default::default()
    };

    let enchantment_filter = ObjectFilter::new().with_types(TypeLine::ENCHANTMENT.into());

    // GAP: "cast an enchantment spell by paying life equal to its mana value"
    // alternative-cost permission — no primitive.
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{B}, Sacrifice another enchantment: This creature gets +X/+0 until end of turn, where X is the sacrificed enchantment's mana value.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{B}").expect("valid cost"),
                    sacrifice_other: Some(enchantment_filter.excluding_source()),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: pump_by_sacrificed_mv,
            }),
    )
}

fn pump_by_sacrificed_mv(state: &GameState, ctx: &ActivationContext, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(&paid) = ctx.sacrificed.first() else { return Vec::new() };
    let x = script::mana_value_of(state, paid);
    vec![Effect::Pump {
        target: ctx.source, power: x as i32, toughness: 0, duration: Duration::EndOfTurn, keywords: Vec::new(),
    }]
}
