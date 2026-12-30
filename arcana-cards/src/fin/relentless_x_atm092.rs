// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Relentless X-ATM092 — `{6}` 6/5 Artifact Creature — Robot Spider.
//! "This creature can't be blocked except by three or more creatures."
//! (blocker-count restriction — GAP'd)
//! "{8}: Return this card from your graveyard to the battlefield
//! tapped with a finality counter on it."

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::effects::Effect;
use arcana_core::state::GameState;

pub fn register(reg: &mut CardRegistry) -> CardId {
    reg.interner_mut().intern("finality");
    let name = reg.interner_mut().intern("Relentless X-ATM092");
    let robot = reg.interner_mut().intern("Robot");
    let spider = reg.interner_mut().intern("Spider");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(robot);
    subtypes.0.insert(spider);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(5)),
        ..Default::default()
    };

    // GAP: "can't be blocked except by three or more creatures" — no menace-N / blocker-count static primitive.
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{8}: Return this card from your graveyard to the battlefield tapped with a finality counter on it.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{8}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: true,
                face_gate: None,
                effect: return_from_graveyard,
            }),
    )
}

fn return_from_graveyard(_state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    // The counter is put; the engine has no rule for it yet (A1.5os).
    let Some(finality) = reg.interner().lookup("finality") else { return Vec::new(); };
    vec![Effect::ReturnFromGraveyardAs { target: ctx.source, controller: None, tapped: true, transformed: false, counters: vec![(CounterKind::Named(finality), 1)], becomes: Vec::new() }]
}
