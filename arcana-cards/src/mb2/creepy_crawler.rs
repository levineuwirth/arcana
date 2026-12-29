// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Creepy Crawler — `{3}{B}` Creature — Spider 2/4.
//!
//! Menace, reach
//! Whenever Creepy Crawler deals combat damage to a player who is afraid of
//! you, that player discards a card and you draw a card.
//!
//! An opponent is afraid of you if a Horror, Nightmare, enchantment, or
//! face-down creature you control entered the battlefield or attacked them this
//! turn.

use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Creepy Crawler");
    let spider = reg.interner_mut().intern("Spider");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(spider);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Reach, KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::DamageDealt {
                source_filter: ObjectFilter::this_object(),
                target_filter: TargetFilter::Player,
                combat_only: true,
            },
            intervening_if: Some(if_an_opponent_is_afraid),
            effect: damage_player_discard_draw,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        })
        // "a player who is afraid of you" says which damage triggers it; it is
        // no "if", and is not asked again as the ability resolves.
        .with_trigger_time_condition(1),
    )
}

/// "An opponent is afraid of you if a Horror, Nightmare, enchantment, or
/// face-down creature you control entered the battlefield or attacked them
/// this turn."
fn is_afraid(s: &GameState, player: PlayerId, you: PlayerId, reg: &CardRegistry) -> bool {
    let creature = || ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    let kinds = ["Horror", "Nightmare"].iter().filter_map(|t| reg.interner().lookup(t)).collect();
    [
        ObjectFilter { subtypes_any: Some(kinds), ..creature() },
        creature().with_types(TypeLine::ENCHANTMENT.into()),
        ObjectFilter { custom: Some(|o, _| o.status.face_down), ..creature() },
    ].iter().any(|frightening| script::entered_or_attacked_this_turn(s, frightening, you, player))
}

/// An opponent has to be afraid of you for one of them to be dealt the damage.
fn if_an_opponent_is_afraid(s: &GameState, _: ObjectId, you: PlayerId, reg: &CardRegistry) -> bool {
    script::opponents(s, you).into_iter().any(|p| is_afraid(s, p, you, reg))
}

fn damage_player_discard_draw(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(p) = trig.damaged_player() else { return Vec::new(); };
    // "…to a player who is afraid of you".
    if !is_afraid(state, p, trig.controller, reg) { return Vec::new(); }
    vec![
        Effect::Discard { player: p, count: 1, choice: DiscardChoice::ControllerChooses },
        Effect::DrawCards { player: trig.controller, count: 1 },
    ]
}
