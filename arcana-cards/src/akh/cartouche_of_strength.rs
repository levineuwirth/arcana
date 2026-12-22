// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cartouche of Strength — `{2}{G}` enchantment — Aura Cartouche.
//! "Enchant creature you control.
//! When this Aura enters, you may have enchanted creature fight target creature
//! an opponent controls.
//! Enchanted creature gets +1/+1 and has trample."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Cartouche of Strength");
    let aura = reg.interner_mut().intern("Aura");
    let cartouche = reg.interner_mut().intern("Cartouche");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    subtypes.0.insert(cartouche);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Permanent(
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            ))
            .with_static(vec![
                ContinuousEffect::attached_pt(
                    NULL_OBJECT_ID,
                    1,
                    1,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_keyword(
                    NULL_OBJECT_ID,
                    KeywordAbility::Trample,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_may_fight,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

fn etb_may_fight(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(opp_creature)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let host = state
        .object_or_lki(trig.source)
        .and_then(|o| o.attached_to)
        .filter(|&h| {
            state.objects.get(h).is_some_and(|o| o.zone.is_battlefield())
                && state.is_creature_now(h)
        });
    let then = match host {
        Some(host) => Effect::Fight {
            a: host,
            b: *opp_creature,
        },
        None => Effect::Sequence(Vec::new()),
    };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(then),
        otherwise: None,
    }]
}
