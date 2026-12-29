// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Floating Shield — `{2}{W}` enchantment — Aura.
//! "Enchant creature. As this Aura enters, choose a color. Enchanted creature
//!  has protection from the chosen color. This effect doesn't remove this Aura.
//!  Sacrifice this Aura: Target creature gains protection from the chosen
//!  color until end of turn."

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::layers::{ContinuousEffect, Duration, ProtectionExemption};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry, EntersWithSpec,
};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetFilter, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Floating Shield");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_enters_with(EntersWithSpec::ChooseColor)
            .with_static(vec![ContinuousEffect::attached_protection(
                NULL_OBJECT_ID,
                ProtectionQuality::ChosenColor,
                ProtectionExemption::SourceAura,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_activated_ability(ActivatedAbilityDef {
                text: "Sacrifice this Aura: Target creature gains protection from the chosen color until end of turn.".into(),
                cost: ActivationCost { sacrifice: true, ..ActivationCost::default() },
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: grant_protection,
            }),
    )
}

fn grant_protection(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    // The Aura was sacrificed for the cost, so its color is last known
    // information. It has none if it never entered with a choice.
    let Some(color) = state.object_or_lki(ctx.source).and_then(|aura| aura.chosen_color) else {
        return Vec::new();
    };
    vec![Effect::GrantKeyword {
        target: *id,
        keyword: KeywordAbility::Protection(ProtectionQuality::Color(color)),
        duration: Duration::EndOfTurn,
    }]
}
