// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Odd Acorn Gang — `{3}{B}{G}` 5/5 Legendary Squirrel Warrior with
//! Menace, Trample, Reach.
//! "Squirrels you control have '{T}: Target Squirrel gets +2/+2 and gains
//! trample until end of turn. Activate only as a sorcery.'"
//! "Whenever one or more Squirrels you control deal combat damage to a player,
//! draw a card."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Odd Acorn Gang");
    let squirrel = reg.interner_mut().intern("Squirrel");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(squirrel);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{G}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![
            KeywordAbility::Menace,
            KeywordAbility::Trample,
            KeywordAbility::Reach,
        ],
        ..Default::default()
    };

    // GAP: "Squirrels you control have '{T}: Target Squirrel gets +2/+2 …'".
    // `filtered_grant_activated` can grant it, but the engine reads the targets
    // of a resolving ability off the card that has it, finds none for a granted
    // ability, and counters it.
    // GAP: "one or more Squirrels ... deal combat damage to a player" is one
    // trigger. Here each of them triggers and one draws; a trigger condition
    // for the group needs the engine.
    let squirrels = ObjectFilter::permanent()
        .with_subtype_sym(squirrel)
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::DamageDealt {
                source_filter: squirrels,
                target_filter: TargetFilter::Player,
                combat_only: true,
            },
            intervening_if: None,
            effect: draw_a_card,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// It triggers for each Squirrel; the first one to hit that player in this
/// combat damage step draws for them all.
fn draw_a_card(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let squirrels =
        script::subtype_filter(reg, "Squirrel").controlled_by(ControllerConstraint::You);
    let hit = |event: &GameEvent| match event {
        GameEvent::DamageDealt {
            source,
            target: DamageTarget::Player(p),
            amount: 1..,
            is_combat: true,
        } if script::was(state, *source, &squirrels, trig.controller) => Some((*source, *p)),
        _ => None,
    };
    let Some((this, player)) = hit(&trig.trigger_event) else {
        return Vec::new();
    };
    let first = state
        .event_log
        .iter()
        .rev()
        .take_while(|e| !matches!(e, GameEvent::StepBegins { .. }))
        .filter_map(hit)
        .filter(|(_, p)| *p == player)
        .last();
    if first != Some((this, player)) {
        return Vec::new();
    }
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }]
}
