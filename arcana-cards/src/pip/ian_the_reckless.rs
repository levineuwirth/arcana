// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ian the Reckless — `{1}{R}` 2/1 red Legendary Human Warrior.
//! "Whenever Ian the Reckless attacks, if it's modified, you may have it deal
//! damage equal to its power to you and any target."

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectOrPlayer, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, PlayerId, PtValue, SmallString, SubtypeSet, SupertypeSet,
    TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ian the Reckless");
    let human = reg.interner_mut().intern("Human");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(warrior);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: Some(if_modified),
                effect: attacks_deal_power_damage,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::AnyTarget,
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

const EQUIPMENT: SmallString = listed_subtype("Equipment");
const AURA: SmallString = listed_subtype("Aura");

/// "If it's modified": it has a counter on it, is equipped, or is enchanted
/// by an Aura its controller controls (CR 700.9).
fn if_modified(s: &GameState, src: ObjectId, _you: PlayerId, _reg: &CardRegistry) -> bool {
    let Some(ian) = s.object_or_lki(src) else { return false; };
    ian.has_any_counter()
        || ian.attachments.iter().any(|&a| {
            s.has_subtype_now(a, EQUIPMENT)
                || (s.has_subtype_now(a, AURA)
                    && s.objects.get(a).is_some_and(|o| o.controller == ian.controller))
        })
}

fn attacks_deal_power_damage(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let amount = script::power_of(state, trig.source).max(0) as u32;
    let Some(target) = trig.targets.targets.first() else { return Vec::new(); };
    let target_effect = match target {
        TargetChoice::Object(id)
        | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Effect::DealDamage {
            target: DamageTarget::Object(*id),
            amount,
            source: trig.source,
        },
        TargetChoice::Player(p)
        | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => Effect::DealDamage {
            target: DamageTarget::Player(*p),
            amount,
            source: trig.source,
        },
    };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::DealDamage {
                target: DamageTarget::Player(trig.controller),
                amount,
                source: trig.source,
            },
            target_effect,
        ])),
        otherwise: None,
    }]
}
