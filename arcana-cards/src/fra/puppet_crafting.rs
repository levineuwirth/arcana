// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Puppet Crafting — `{1}{G}` Enchantment — Aura.
//! "Enchant artifact or non-Aura enchantment
//! Enchanted permanent is a Construct creature with base power and
//! toughness 5/5 in addition to its other types.
//! {4}{G}: Return this card from your graveyard to your hand."

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Puppet Crafting");
    let aura = reg.interner_mut().intern("Aura");
    let construct_subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Construct"]);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    let enchant_filter = TargetFilter::Permanent(ObjectFilter {
        types_any: Some(TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT)),
        custom: Some(is_artifact_or_non_aura_enchantment),
        ..ObjectFilter::default()
    });
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(enchant_filter)
            .with_static(vec![
                ContinuousEffect::attached_types(
                    NULL_OBJECT_ID,
                    TypeLine::CREATURE.into(),
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_subtypes(
                    NULL_OBJECT_ID,
                    construct_subtypes,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::attached_set_pt(
                    NULL_OBJECT_ID,
                    5,
                    5,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_activated_ability(ActivatedAbilityDef {
                text: "{4}{G}: Return this card from your graveyard to your hand.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{4}{G}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Graveyard,
                is_instant_speed: true,
                face_gate: None,
                effect: return_self_to_hand,
            }),
    )
}

fn is_artifact_or_non_aura_enchantment(obj: &GameObject, state: &GameState) -> bool {
    let (types, is_aura) = state
        .characteristics_view(obj.id)
        .map(|c| (c.types, c.is_aura))
        .unwrap_or((obj.characteristics.types, obj.characteristics.is_aura));
    types.is_artifact() || (types.is_enchantment() && !is_aura)
}

fn return_self_to_hand(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardToHand { target: ctx.source }]
}
