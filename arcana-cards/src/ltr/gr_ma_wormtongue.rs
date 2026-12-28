// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gríma Wormtongue — `{2}{B}` 1/4 Legendary Human Advisor.
//! "Your opponents can't gain life.
//!  {T}, Sacrifice another creature: Target player loses 1 life. If the
//!  sacrificed creature was legendary, amass Orcs 2."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gríma Wormtongue");
    let _orc = reg.interner_mut().intern("Orc");
    let _army = reg.interner_mut().intern("Army");
    let human = reg.interner_mut().intern("Human");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(advisor);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    // GAP: "Your opponents can't gain life" is a pure static continuous ability
    // with no blessed Effect in this surface — omitted.
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}, Sacrifice another creature: Target player loses 1 life. If the sacrificed creature was legendary, amass Orcs 2.".into(),
                cost: ActivationCost {
                    tap: true,
                    sacrifice_other: Some(ObjectFilter {
                        exclude_source: true,
                        types: Some(TypeLine::CREATURE.into()),
                        ..ObjectFilter::default()
                    }),
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_player()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: drain_one,
            }),
    )
}

fn drain_one(state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(player) = ctx.targets.targets.first().and_then(|t| t.player_id()) {
        effects.push(Effect::LoseLife { player, amount: 1 });
    }
    let legendary = ObjectFilter::new().with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY));
    if ctx.sacrificed.iter().any(|&paid| script::was(state, paid, &legendary, ctx.controller)) {
        effects.push(Effect::Amass {
            controller: ctx.controller,
            count: 2,
            army_subtype: reg.interner().lookup("Army").unwrap_or_default(),
            race_subtype: reg.interner().lookup("Orc").unwrap_or_default(),
        });
    }
    effects
}
