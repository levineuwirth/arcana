// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Firkraag, Cunning Instigator — `{3}{U}{R}` Legendary Creature — Dragon 3/3.
//!
//! Flying, haste
//! Whenever one or more Dragons you control attack an opponent, goad target
//! creature that player controls.
//! Whenever a creature deals combat damage to one of your opponents, if that
//! creature had to attack this combat, you put a +1/+1 counter on Firkraag and
//! you draw a card.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Firkraag, Cunning Instigator");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{R}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(dragons_attack_an_opponent),
                intervening_if: None,
                effect: goad_their_creature,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter {
                        // "if that creature had to attack this combat"
                        custom: Some(|o, s| s.must_attack(o.id)),
                        ..ObjectFilter::creature()
                    },
                    target_filter: TargetFilter::PlayerIs(ControllerConstraint::Opponent),
                    combat_only: true,
                },
                intervening_if: None,
                effect: grow_and_draw,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_targets(1, that_players_creatures),
    )
}

/// "Whenever one or more Dragons you control attack an opponent". A trigger
/// function gets no registry to look the word up in, so "Dragon" is read off
/// this card, whose one printed creature type it is.
fn dragons_attack_an_opponent(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    let Some(this) = s.object_or_lki(src) else { return false };
    let dragon = this.characteristics.subtypes.0.iter().copied().collect();
    let dragons = ObjectFilter::creature()
        .with_subtypes_any(dragon)
        .controlled_by(ControllerConstraint::You);
    triggers::first_of_them_to_attack_a_player(event, s, src, &dragons)
}

/// "target creature that player controls": the player who was attacked.
fn that_players_creatures(_: &GameState, trig: &PendingTrigger, requirements: &mut Vec<TargetRequirement>) {
    let Some(them) = trig.defending_player() else { return };
    for r in requirements {
        r.filter = TargetFilter::Permanent(
            ObjectFilter::creature().controlled_by(ControllerConstraint::Player(them)));
    }
}

fn goad_their_creature(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let TargetChoice::Object(id) = target else {
        return Vec::new();
    };
    vec![Effect::Goad {
        target: *id,
        goader: trig.controller,
        duration: Duration::UntilYourNextTurn(trig.controller),
    }]
}

fn grow_and_draw(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::Sequence(vec![
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        },
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ])]
}
