// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rankle, Master of Pranks — `{2}{B}{B}` Legendary 3/3 Faerie Rogue.
//! Flying, haste. "Whenever Rankle deals combat damage to a player, choose any
//! number —" of three symmetric modes. A trigger's modes are chosen one at a
//! time as it goes on the stack, so each of the eight sets of modes is
//! registered as a mode of its own, the empty set last.

use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::effects::KeywordAbility;
use arcana_core::triggers::{
    EffectFn, PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode,
    TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::targets::ObjectFilter;
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rankle, Master of Pranks");
    let faerie = reg.interner_mut().intern("Faerie");
    let rogue = reg.interner_mut().intern("Rogue");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(faerie);
    subtypes.0.insert(rogue);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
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
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: ObjectFilter::this_object(),
                    target_filter: TargetFilter::Player,
                    combat_only: true,
                },
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(1, sets_of_modes()),
    )
}

const DISCARD: u8 = 1;
const DRAIN: u8 = 2;
const EDICT: u8 = 4;

/// The printed modes, in printed order, each with its bit.
const PRINTED: [(u8, &str); 3] = [
    (DISCARD, "Each player discards a card."),
    (DRAIN, "Each player loses 1 life and draws a card."),
    (EDICT, "Each player sacrifices a creature of their choice."),
];

/// "Choose any number —": one registered mode for each set of printed modes.
fn sets_of_modes() -> Vec<TriggerMode> {
    let sets: [(u8, EffectFn); 8] = [
        (1, chosen::<1>), (2, chosen::<2>), (3, chosen::<3>), (4, chosen::<4>),
        (5, chosen::<5>), (6, chosen::<6>), (7, chosen::<7>), (0, chosen::<0>),
    ];
    sets.into_iter().map(|(set, effect)| {
        let texts: Vec<&str> = PRINTED.iter()
            .filter(|(bit, _)| set & bit != 0).map(|(_, text)| *text).collect();
        TriggerMode {
            description: if texts.is_empty() { "Choose no mode.".into() } else { texts.join(" ") },
            target_requirements: Vec::new(),
            effect,
        }
    }).collect()
}

fn modal_dispatch_placeholder(_state: &GameState, _trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    Vec::new()
}

/// The modes in `SET`, performed in printed order (CR 700.2).
fn chosen<const SET: u8>(state: &GameState, _trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let players = script::all_players(state);
    let mut effects = Vec::new();
    if SET & DISCARD != 0 {
        effects.push(Effect::Sequence(players.iter().map(|&p| Effect::Discard {
            player: p, count: 1, choice: DiscardChoice::ControllerChooses,
        }).collect()));
    }
    if SET & DRAIN != 0 {
        effects.push(Effect::Sequence(players.iter()
            .map(|&p| Effect::LoseLife { player: p, amount: 1 })
            .chain(players.iter().map(|&p| Effect::DrawCards { player: p, count: 1 }))
            .collect()));
    }
    if SET & EDICT != 0 {
        effects.push(Effect::Sequence(players.iter().map(|&p| Effect::Sacrifice {
            player: p, filter: ObjectFilter::creature(), count: 1,
        }).collect()));
    }
    effects
}
