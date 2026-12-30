// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Resurrected Cultist — `{2}{B}` 4/1 black Human Cleric. "Delirium —
//! {2}{B}{B}: Return this card from your graveyard to the battlefield with
//! a finality counter on it. Activate only if there are four or more card
//! types among cards in your graveyard and only as a sorcery."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::conditions;

pub fn register(reg: &mut CardRegistry) -> CardId {
    reg.interner_mut().intern("finality");
    let name = reg.interner_mut().intern("Resurrected Cultist");
    let human = reg.interner_mut().intern("Human");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(cleric);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "Delirium — {2}{B}{B}: Return this card from your graveyard to the battlefield with a finality counter on it. Activate only if there are four or more card types among cards in your graveyard and only as a sorcery.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{B}{B}").expect("valid cost"),
                    activation_condition: Some(delirium),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: false,
                face_gate: None,
                effect: return_from_graveyard,
            }),
    )
}

fn delirium(state: &GameState, _source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool {
    conditions::delirium(state, you)
}

fn return_from_graveyard(_state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    // The counter is put; the engine has no rule for it yet (A1.5os).
    let Some(finality) = reg.interner().lookup("finality") else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardAs { target: ctx.source, controller: None, tapped: false, transformed: false, counters: vec![(CounterKind::Named(finality), 1)], becomes: Vec::new() }]
}
