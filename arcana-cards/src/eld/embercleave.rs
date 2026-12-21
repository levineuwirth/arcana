// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Embercleave — `{4}{R}{R}` Legendary Artifact — Equipment (red).
//! "Flash. This spell costs {1} less to cast for each attacking creature
//! you control. When Embercleave enters, attach it to target creature you
//! control. Equipped creature gets +1/+1 and has double strike and
//! trample. Equip {3}."
//!
//! The reduction is the card's own spell cost reduction (CR 601.2f),
//! counted as the spell is cast. The equipped creature's bonus is three
//! printed statics, in effect from the moment it enters (CR 611.3); the
//! attach is a targeted trigger. Oracle text from the printed card, not
//! checked against Scryfall.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Embercleave");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::ARTIFACT.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Equipment"]),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    let equipped = |keyword| ContinuousEffect::attached_keyword(
        NULL_OBJECT_ID, keyword, Duration::WhileSourceOnBattlefield);
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(one_less_per_attacker)
            .with_equip(ManaCost::parse("{3}").expect("valid cost"))
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID, 1, 1, Duration::WhileSourceOnBattlefield),
                equipped(KeywordAbility::DoubleStrike),
                equipped(KeywordAbility::Trample),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: attach_on_entering,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

/// "This spell costs {1} less to cast for each attacking creature you
/// control."
fn one_less_per_attacker(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _: &CardRegistry,
) -> u32 {
    let attacking = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .attacking_only();
    arcana_core::script::count_matching(state, &attacking, caster)
}

/// "When Embercleave enters, attach it to target creature you control."
fn attach_on_entering(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(target)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::Attach { equipment_or_aura: trig.source, target: *target }]
}
