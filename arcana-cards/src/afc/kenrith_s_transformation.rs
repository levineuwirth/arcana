// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kenrith's Transformation — `{1}{G}` enchantment — Aura.
//! "Enchant creature. When this Aura enters, draw a card. Enchanted
//!  creature loses all abilities and is a green Elk creature with base
//!  power and toughness 3/3."
//!
//! ETB draws a card. The animation portion is wired via attached_set_pt
//! (base 3/3), attached_set_colors (green), and attached_set_creature_types (Elk). The
//! "loses all abilities" clause has no attached builder, so it is GAP'd;
//! the card types and the creature types are set.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kenrith's Transformation");
    let aura = reg.interner_mut().intern("Aura");
    let _elk = reg.interner_mut().intern("Elk");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_install,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_install(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "loses all abilities" has no attached_* builder; the draw, base
    // 3/3, green color, creature card type and Elk creature type are wired.
    let mut elk_set = SubtypeSet::default();
    if let Some(e) = reg.interner().lookup("Elk") {
        elk_set.0.insert(e);
    }
    vec![
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_pt(
                trig.source,
                3,
                3,
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_colors(
                trig.source,
                ColorSet::green(),
                Duration::WhileSourceOnBattlefield,
            ),
        },
        // "Is a [type] creature": its other card types go, and the subtypes
        // that went with them (CR 205.1a).
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_card_types(
                trig.source,
                TypeLine::CREATURE.into(),
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_creature_types(
                trig.source,
                elk_set,
                Duration::WhileSourceOnBattlefield,
            ),
        },
    ]
}
