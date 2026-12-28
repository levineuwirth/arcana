// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Eye of Nidhogg — `{2}{B}` legendary enchantment — Aura.
//! "Enchant creature. Enchanted creature is a black Dragon with base power and
//!  toughness 4/2, has flying and deathtouch, and is goaded. When Eye of
//!  Nidhogg is put into a graveyard from the battlefield, return it to its
//!  owner's hand."
//!
//! One static ability: `attached_set_pt(4,2)` + `attached_set_colors(black)` +
//! `attached_set_creature_types(Dragon)` + `attached_keyword(Flying)` +
//! `attached_keyword(Deathtouch)` + `attached_goad`, whose goading player is
//! this Aura's controller for as long as it is attached (CR 701.15b). A
//! `SelfPutIntoGraveyardFromBattlefield` trigger returns this card to its
//! owner's hand.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Eye of Nidhogg");
    let aura = reg.interner_mut().intern("Aura");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut dragon_set = SubtypeSet::default();
    dragon_set.0.insert(dragon);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    // "Enchanted creature is a black Dragon with base power and toughness
    // 4/2, has flying and deathtouch, and is goaded."
    let attached = vec![
        ContinuousEffect::attached_set_pt(NULL_OBJECT_ID, 4, 2, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_set_colors(NULL_OBJECT_ID, ColorSet::black(), Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_set_creature_types(NULL_OBJECT_ID, dragon_set, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Deathtouch, Duration::WhileSourceOnBattlefield),
        ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield),
    ];
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(attached)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfPutIntoGraveyardFromBattlefield,
                intervening_if: None,
                effect: return_to_owner,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn return_to_owner(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    // The id it had on the battlefield: the engine finds the card in the
    // graveyard, and nothing returns once it has left.
    vec![Effect::ReturnFromGraveyardToHand { target: trig.source }]
}
