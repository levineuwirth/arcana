// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gran Pulse Ochu — `{G}` 1/1 Creature — Plant Beast.
//! "Deathtouch.
//! {8}: Until end of turn, this creature gets +1/+1 for each permanent card
//! in your graveyard."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gran Pulse Ochu");
    let plant = reg.interner_mut().intern("Plant");
    let beast = reg.interner_mut().intern("Beast");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(plant);
    subtypes.0.insert(beast);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Deathtouch],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
        text: "{8}: Until end of turn, this creature gets +1/+1 for each permanent card in \
               your graveyard."
            .into(),
        cost: ActivationCost {
            mana_cost: ManaCost::parse("{8}").expect("valid cost"),
            ..ActivationCost::default()
        },
        target_requirements: Vec::new(),
        is_mana_ability: false,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield,
        is_instant_speed: true,
        face_gate: None,
        effect: pump_for_graveyard_permanents,
    }))
}

fn pump_for_graveyard_permanents(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let permanent_card = ObjectFilter::new().with_types_any(TypeLine(
        TypeLine::ARTIFACT
            | TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER
            | TypeLine::BATTLE,
    ));
    let n = script::graveyard_matching(state, &permanent_card, ctx.controller, ctx.controller)
        as i32;
    if n == 0 {
        return Vec::new();
    }
    vec![Effect::Pump {
        target: ctx.source,
        power: n,
        toughness: n,
        duration: Duration::EndOfTurn,
        keywords: Vec::new(),
    }]
}
