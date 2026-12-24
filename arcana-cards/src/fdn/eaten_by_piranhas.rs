// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Eaten by Piranhas — `{1}{U}` enchantment — Aura.
//! "Flash. Enchant creature. Enchanted creature loses all abilities and is a
//!  black Skeleton creature with base power and toughness 1/1."
//!
//! Flash on the Aura itself. The "becomes a black Skeleton 1/1" animation:
//! `attached_set_pt(1, 1)` + `attached_set_colors(black)` +
//! `attached_set_creature_types(Skeleton)`. "Loses all abilities" has no attached
//! lose-all-abilities builder. GAP: "loses all abilities".

use arcana_core::effects::{Effect, KeywordAbility};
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
    let name = reg.interner_mut().intern("Eaten by Piranhas");
    let aura = reg.interner_mut().intern("Aura");
    let _skeleton = reg.interner_mut().intern("Skeleton");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        keywords: vec![KeywordAbility::Flash],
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
    let skeleton = reg.interner().lookup("Skeleton").expect("Skeleton interned");
    let mut skel_set = SubtypeSet::default();
    skel_set.0.insert(skeleton);
    // GAP: "loses all abilities" — no attached lose-all-abilities builder.
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_pt(
                trig.source,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_set_colors(
                trig.source,
                ColorSet::black(),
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
                skel_set,
                Duration::WhileSourceOnBattlefield,
            ),
        },
    ]
}
