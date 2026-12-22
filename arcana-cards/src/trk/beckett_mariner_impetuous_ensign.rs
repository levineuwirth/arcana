// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Beckett Mariner, Impetuous Ensign — `{1}{R}` 2/1 red Legendary Creature —
//! Human Officer.
//! "First strike
//! Reckless Behavior — Whenever Beckett Mariner becomes tapped, put a promotion
//! counter on her. Then if there are three or more promotion counters on her,
//! remove those counters and she deals 2 damage to each opponent."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Beckett Mariner, Impetuous Ensign");
    let human = reg.interner_mut().intern("Human");
    let officer = reg.interner_mut().intern("Officer");
    let _promotion = reg.interner_mut().intern("promotion");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::FirstStrike],
        ..Default::default()
    };

    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfBecomesTapped,
            intervening_if: None,
            effect: reckless_behavior,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        },
    ))
}

fn reckless_behavior(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(promo_sym) = reg.interner().lookup("promotion") else {
        return Vec::new();
    };
    let promo = CounterKind::Named(promo_sym);
    let mut effects = vec![Effect::AddCounters {
        target: trig.source,
        kind: promo,
        count: 1,
    }];
    let after = script::source_counter_count(state, trig.source, promo)
        + script::on_battlefield(state, trig.source, 1);
    if after >= 3 {
        effects.push(Effect::RemoveCounters {
            target: trig.source,
            kind: promo,
            count: after,
        });
        for opp in script::opponents(state, trig.controller) {
            if state.player(opp).is_alive() {
                effects.push(Effect::DealDamage {
                    source: trig.source,
                    target: DamageTarget::Player(opp),
                    amount: 2,
                });
            }
        }
    }
    effects
}
