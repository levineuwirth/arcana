// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Rani — `{1}{U}{B}{R}` 3/4 Legendary Time Lord Scientist.
//!
//! Oracle:
//! * Whenever The Rani enters or attacks, create a red Aura enchantment
//!   token named Mark of the Rani attached to another target creature.
//!   That token has enchant creature and "Enchanted creature gets +2/+2 and
//!   is goaded."
//! * Whenever a goaded creature deals combat damage to one of your
//!   opponents, investigate.
//!
//! "Enters or attacks" decomposes into two triggers (SelfEntersBattlefield
//! + SelfAttacks). Each should mint an Aura token attached to the target. A
//! token can carry the static (`TokenDefinition::with_static` with
//! `attached_pt` + `attached_goad`), but no effect creates a token attached
//! to a permanent, so the token itself is a GAP. What it does is wired on
//! the target with no end: goaded by you (`Effect::Goad`) and +2/+2
//! (`Effect::Pump`). Nothing can remove it, as removing the Aura would.
//!
//! The combat-damage trigger investigates (creates a Clue) when a goaded
//! creature, whoever goaded it, deals combat damage to one of your
//! opponents.

use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Rani");
    let time_lord = reg.interner_mut().intern("Time Lord");
    let scientist = reg.interner_mut().intern("Scientist");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(time_lord);
    subtypes.0.insert(scientist);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{B}{R}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        // Investigate / Goad are mechanics expressed by the abilities
        // below, not creature keyword abilities — keywords vec stays empty.
        ..Default::default()
    };

    let mark_target = || TargetRequirement {
        filter: TargetFilter::Permanent(ObjectFilter::creature().excluding_source()),
        count: TargetCount::Exactly(1),
        controller: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            // Ability 1a: ETB — mark/goad another target creature.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: mark_of_the_rani,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![mark_target()],
            })
            // Ability 1b: attacks — mark/goad another target creature.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: mark_of_the_rani,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![mark_target()],
            })
            // Ability 2: goaded creature deals combat damage to an opponent
            // → investigate.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 3,
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter { custom: Some(goaded), ..ObjectFilter::creature() },
                    target_filter: TargetFilter::PlayerIs(arcana_core::targets::ControllerConstraint::Opponent),
                    combat_only: true,
                },
                intervening_if: None,
                effect: investigate,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// A creature some player has goaded (CR 701.15b).
fn goaded(obj: &GameObject, state: &GameState) -> bool {
    !state.goaders_of(obj.id).is_empty()
}

/// Mark of the Rani: the printed effect attaches an Aura token that gives
/// +2/+2 and goads. What the Aura does is put on the target directly.
fn mark_of_the_rani(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    // GAP: the Aura token "Mark of the Rani" — no effect creates a token
    // attached to a permanent. Its "+2/+2 and is goaded" lasts as long as
    // the creature does, and can't be removed as an Aura could.
    vec![
        Effect::Goad {
            target: *id,
            goader: trig.controller,
            duration: Duration::Permanent,
        },
        Effect::Pump {
            target: *id,
            power: 2,
            toughness: 2,
            duration: Duration::Permanent,
            keywords: Vec::new(),
        },
    ]
}

fn investigate(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::CreateCommodityToken {
        controller: trig.controller,
        kind: CommodityToken::Clue,
        count: 1,
    }]
}
