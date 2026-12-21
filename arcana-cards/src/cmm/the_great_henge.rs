// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Great Henge — `{7}{G}{G}` Legendary Artifact.
//! "This spell costs {X} less to cast, where X is the greatest power among
//! creatures you control."
//! "{T}: Add {G}{G}. You gain 2 life."
//! "Whenever a nontoken creature you control enters, put a +1/+1 counter on it
//! and draw a card."

use arcana_core::effects::Effect;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Great Henge");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{7}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ARTIFACT.into(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(greatest_power_reduction)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Add {G}{G}. You gain 2 life.".into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: tap_add_gg_gain_life,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .nontoken()
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: on_nontoken_creature_enters,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn greatest_power_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    script::max_power_of(state, &filter, caster).max(0) as u32
}

fn tap_add_gg_gain_life(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::AddMana {
            player: ctx.controller,
            mana: vec![ManaUnit::plain(ManaColor::Green, ctx.source); 2],
        },
        Effect::GainLife {
            player: ctx.controller,
            amount: 2,
        },
    ]
}

fn on_nontoken_creature_enters(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut out = Vec::new();
    if let Some(entering) = trig.entering_object() {
        out.push(Effect::AddCounters {
            target: entering,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
    }
    out.push(Effect::DrawCards {
        player: trig.controller,
        count: 1,
    });
    out
}
