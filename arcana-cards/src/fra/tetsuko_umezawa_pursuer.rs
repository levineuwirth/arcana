// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Tetsuko Umezawa, Pursuer — `{3}{R}` 2/4 Legendary Human Mercenary with Double Strike and Prowess.
//! "Double strike
//! Prowess
//! Whenever a creature an opponent controls with power or toughness 1 or less blocks, Tetsuko Umezawa deals 1 damage to that creature's controller."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Tetsuko Umezawa, Pursuer");
    let human = reg.interner_mut().intern("Human");
    let mercenary = reg.interner_mut().intern("Mercenary");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(mercenary);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::DoubleStrike, KeywordAbility::Prowess],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(opponent_small_creature_blocks),
                intervening_if: None,
                effect: ping_blocker_controller,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn opponent_small_creature_blocks(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::CreatureBlocks { blocker, .. } = event else {
        return false;
    };
    let Some(src_ctrl) = state.objects.get(source).map(|o| o.controller) else {
        return false;
    };
    let Some(blk_obj) = state.objects.get(*blocker) else {
        return false;
    };
    if blk_obj.controller == src_ctrl || !state.is_creature_now(*blocker) {
        return false;
    }
    let p = script::power_of(state, *blocker);
    let t = script::toughness_of(state, *blocker);
    p <= 1 || t <= 1
}

fn ping_blocker_controller(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::CreatureBlocks { blocker, .. } = &trig.trigger_event else {
        return Vec::new();
    };
    let Some(ctrl) = state.object_or_lki(*blocker).map(|o| o.controller) else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: trig.source,
        target: DamageTarget::Player(ctrl),
        amount: 1,
    }]
}
