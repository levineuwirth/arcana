// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Worf, Intelligence Contractor — `{2}{R}` 3/2 red Legendary Creature —
//! Klingon Warrior Spy.
//! "When Worf enters, for each opponent, gain control of up to one target
//! creature that player controls with mana value 3 or less until end of turn.
//! Untap those creatures. Until end of turn, they become Warriors in addition
//! to their other types and gain haste."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ILLEGAL_TARGET_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Worf, Intelligence Contractor");
    let klingon = reg.interner_mut().intern("Klingon");
    let warrior = reg.interner_mut().intern("Warrior");
    let spy = reg.interner_mut().intern("Spy");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(klingon);
    subtypes.0.insert(warrior);
    subtypes.0.insert(spy);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_steal_and_make_warriors,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_targets(1, targets_for_each_opponent),
    )
}

fn targets_for_each_opponent(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<TargetRequirement>,
) {
    for opp in script::opponents(state, trig.controller) {
        if !state.player(opp).is_alive() {
            continue;
        }
        requirements.push(TargetRequirement {
            filter: TargetFilter::Permanent(
                ObjectFilter::creature()
                    .controlled_by(ControllerConstraint::Player(opp))
                    .with_max_cmc(3),
            ),
            count: TargetCount::UpTo(1),
            controller: None,
        });
    }
}

fn etb_steal_and_make_warriors(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let warrior = reg
        .interner()
        .lookup("Warrior")
        .expect("Warrior interned during register()");
    let mut warrior_subtypes = SubtypeSet::default();
    warrior_subtypes.0.insert(warrior);

    let mut effects = Vec::new();
    for target in &trig.targets.targets {
        let TargetChoice::Object(id) = target else {
            continue;
        };
        if *id == ILLEGAL_TARGET_ID {
            continue;
        }
        effects.push(Effect::ChangeControlEot {
            target: *id,
            new_controller: trig.controller,
        });
        effects.push(Effect::Untap { target: *id });
        effects.push(Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(
                trig.source,
                *id,
                warrior_subtypes.clone(),
                Duration::EndOfTurn,
            ),
        });
        effects.push(Effect::GrantKeyword {
            target: *id,
            keyword: KeywordAbility::Haste,
            duration: Duration::EndOfTurn,
        });
    }
    effects
}
