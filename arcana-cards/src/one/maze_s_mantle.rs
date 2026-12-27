// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Maze's Mantle — `{2}{G}` enchantment — Aura.
//! "Flash. Enchant creature. When this Aura enters, if enchanted creature has
//!  toxic, that creature gains hexproof until end of turn. Enchanted creature
//!  gets +2/+2."
//!
//! +2/+2 is a static ability, so it doesn't wait on the trigger, which has
//! an intervening-if (CR 603.4).

use arcana_core::effects::{Effect, KeywordAbility, KeywordKind};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Maze's Mantle");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_static(vec![ContinuousEffect::attached_pt(
                NULL_OBJECT_ID,
                2,
                2,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: Some(enchanted_creature_has_toxic),
                effect: hexproof_this_turn,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// The creature the Aura is on, or was on as it left.
fn enchanted(state: &GameState, aura: ObjectId) -> Option<ObjectId> {
    state.object_or_lki(aura).and_then(|o| o.attached_to)
}

fn enchanted_creature_has_toxic(
    state: &GameState,
    source: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    enchanted(state, source).is_some_and(|c| state.has_keyword_kind(c, KeywordKind::Toxic))
}

fn hexproof_this_turn(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = enchanted(state, trig.source) else { return Vec::new(); };
    vec![Effect::GrantKeyword {
        target,
        keyword: KeywordAbility::Hexproof,
        duration: Duration::EndOfTurn,
    }]
}
