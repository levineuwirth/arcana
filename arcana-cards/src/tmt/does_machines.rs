// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Does Machines — `{1}{U}` blue Enchantment — Class.
//! Level 1: When this Class enters, mill 2, draw 2, then discard 2.
//! {1}{U}: Level 2. When this Class becomes level 2, return up to two target
//!   artifact cards from your graveyard to your hand.
//! {4}{U}: Level 3. At the beginning of combat on your turn, put three +1/+1
//!   counters on target artifact you control. If it isn't a creature, it becomes
//!   a 0/0 Robot creature in addition to its other types.
//!
//! Level 3 "If it isn't a creature, it becomes a 0/0 Robot creature in addition
//! to its other types" — resolution-time creature check, then Effect::AddType
//! (Creature) + Effect::SetBasePT 0/0 + a targeted Robot subtype-add continuous
//! effect, all Duration::Permanent (the oracle text has no duration).

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::script;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry, EntersWithSpec,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerSelf, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, CounterKind, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Does Machines");
    let class_sub = reg.interner_mut().intern("Class");
    let _robot = reg.interner_mut().intern("Robot"); // looked up in begin_combat_counters
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(class_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::Level,
                count: 1,
            })
            // Level 1: ETB trigger — mill 2, draw 2, discard 2.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_trigger,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            })
            // Level 2 activation: {1}{U}.
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{U}: Level 2. When this Class becomes level 2, return up to two target artifact cards from your graveyard to your hand.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{U}").unwrap(),
                    class_level: Some(1),
                    ..ActivationCost::default()
                },
                target_requirements: vec![],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: level_up_to_2,
            })
            // Level 3 activation: {4}{U}.
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{U}: Level 3.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{U}").unwrap(),
                    class_level: Some(2),
                    ..ActivationCost::default()
                },
                target_requirements: vec![],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: level_up_to_3,
            })
            // Level 3 ability: at beginning of combat on your turn.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::BeginCombat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: begin_combat_counters,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::new()
                            .with_types(TypeLine::ARTIFACT.into())
                            .controlled_by(ControllerConstraint::You),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_trigger_level(2, 3)
            // "When this Class becomes level 2"
            .with_triggered_ability(TriggeredAbilityDef {
                id: 3,
                trigger_condition: TriggerCondition::CounterAdded {
                    on: TriggerSelf::Source,
                    kind: Some(CounterKind::Level),
                    chapter: Some(2),
                },
                intervening_if: None,
                effect: on_become_level_2,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new()
                            .with_types(TypeLine::ARTIFACT.into()),
                    },
                    count: TargetCount::UpTo(2),
                    controller: Some(ControllerConstraint::You),
                }],
            }),
    )
}

fn etb_trigger(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::Mill { player: trig.controller, count: 2 },
        Effect::DrawCards { player: trig.controller, count: 2 },
        Effect::Discard {
            player: trig.controller,
            count: 2,
            choice: DiscardChoice::ControllerChooses,
        },
    ]
}

fn level_up_to_2(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::Level,
        count: 1,
    }]
}

fn level_up_to_3(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: ctx.source,
        kind: CounterKind::Level,
        count: 1,
    }]
}

fn begin_combat_counters(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let mut effects = vec![Effect::AddCounters {
        target: *id,
        kind: CounterKind::PlusOnePlusOne,
        count: 3,
    }];
    // "If it isn't a creature, it becomes a 0/0 Robot creature in addition to
    // its other types." — resolution-time check; Duration::Permanent (no
    // stated duration).
    let is_creature =
        script::ids_matching(state, &ObjectFilter::creature(), trig.controller).contains(id);
    if !is_creature {
        let mut subs = SubtypeSet::default();
        if let Some(robot) = reg.interner().lookup("Robot") {
            subs.0.insert(robot);
        }
        effects.push(Effect::AddType {
            target: *id,
            types: TypeLine::CREATURE.into(),
            duration: Duration::Permanent,
        });
        effects.push(Effect::SetBasePT {
            target: *id,
            power: 0,
            toughness: 0,
            duration: Duration::Permanent,
        });
        effects.push(Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(trig.source, *id, subs, Duration::Permanent),
        });
    }
    effects
}

/// "Return up to two target artifact cards from your graveyard to your hand."
fn on_become_level_2(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    trig.targets.targets.iter().filter_map(|target| match target {
        TargetChoice::Object(id) => Some(Effect::ReturnFromGraveyardToHand { target: *id }),
        _ => None,
    }).collect()
}
