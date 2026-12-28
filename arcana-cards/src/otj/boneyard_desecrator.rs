// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Boneyard Desecrator — `{3}{B}` 3/4 Zombie Mercenary with Menace.
//! "{1}{B}, Sacrifice another creature: Put a +1/+1 counter on this
//!  creature. If an outlaw was sacrificed this way, create a Treasure
//!  token."
//!
//! Menace is a base keyword (the Treasure entry on the keyword line is
//! a mechanic marker, not a `KeywordAbility`). The activated ability
//! costs {1}{B} + sacrifice another creature (`sacrifice_other`) and
//! puts a +1/+1 counter on this creature.

use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Boneyard Desecrator");
    let _warlock = reg.interner_mut().intern("Warlock");
    let _rogue = reg.interner_mut().intern("Rogue");
    let _pirate = reg.interner_mut().intern("Pirate");
    let _assassin = reg.interner_mut().intern("Assassin");
    let zombie = reg.interner_mut().intern("Zombie");
    let mercenary = reg.interner_mut().intern("Mercenary");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    subtypes.0.insert(mercenary);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{1}{B}, Sacrifice another creature: Put a +1/+1 counter on this creature.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{1}{B}").expect("valid cost"),
                sacrifice_other: Some(ObjectFilter::creature().excluding_source()),
                ..ActivationCost::default()
            },
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: add_counter,
        }),
    )
}

fn add_counter(state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = vec![Effect::AddCounters {
        target: ctx.source, kind: CounterKind::PlusOnePlusOne, count: 1,
    }];
    // Outlaws are Assassins, Mercenaries, Pirates, Rogues and Warlocks.
    let outlaw = ObjectFilter::new().with_subtypes_any(
        ["Assassin", "Mercenary", "Pirate", "Rogue", "Warlock"].iter()
            .filter_map(|name| reg.interner().lookup(name))
            .collect(),
    );
    if ctx.sacrificed.iter().any(|&paid| script::was(state, paid, &outlaw, ctx.controller)) {
        effects.push(Effect::CreateCommodityToken {
            controller: ctx.controller, kind: CommodityToken::Treasure, count: 1,
        });
    }
    effects
}
