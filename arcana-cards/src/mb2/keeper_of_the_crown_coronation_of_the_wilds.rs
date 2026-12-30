// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Keeper of the Crown // Coronation of the Wilds — `{2}{L}` / `{2}{G}` Adventure
//!
//! Creature: `{2}{L}` Creature — Human Noble (3/4)
//!   ({L} can be paid with one mana from a legendary source — not modeled.)
//!   Other legendary creatures you control get +1/+1 and have indestructible.
//!
//! Adventure: `{2}{G}` Sorcery — Coronation of the Wilds
//!   Target creature you control becomes a legendary Noble in addition to its
//!   other types and gains "{T}: Add one mana of any color." Draw a card.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivatedEffectFn, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardFace, CardRegistry, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{
    CardId, ColorSet, ManaColor, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Keeper of the Crown");
    let human_sub = reg.interner_mut().intern("Human");
    let noble_sub = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human_sub);
    subtypes.0.insert(noble_sub);
    // GAP: {L}, paid with one mana of any type from a legendary source, is no
    // mana symbol here. {G} stands in for it.
    let main_chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let adv_name = reg.interner_mut().intern("Coronation of the Wilds");
    let adv_chars = Characteristics {
        name: adv_name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        subtypes: SubtypeSet::from_names(reg.interner_mut(), ["Adventure"]),
        ..Default::default()
    };
    let adv_ability = SpellAbilityDef {
        text: "Target creature you control becomes a legendary Noble in addition to its other types and gains \"{T}: Add one mana of any color.\" Draw a card.".into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Permanent(
                ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            ),
            count: TargetCount::Exactly(1),
            controller: None,
        }],
        modal: None,
        effect: adv_resolve,
    };
    let adventure = CardFace {
        name: adv_name,
        characteristics: adv_chars,
        spell_ability: Some(adv_ability),
    };

    // "Other legendary creatures you control get +1/+1 and have indestructible."
    let other_legends = ObjectFilter::creature()
        .with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    reg.register(
        CardDefinition::new(name, main_chars)
            .with_static(vec![
                ContinuousEffect::filtered_pump(
                    NULL_OBJECT_ID,
                    other_legends.clone(),
                    1,
                    1,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    other_legends,
                    KeywordAbility::Indestructible,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_adventure(adventure),
    )
}

fn adv_resolve(_state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(&TargetChoice::Object(id)) = entry.targets.targets.first() {
        let mut noble = SubtypeSet::default();
        noble.0.extend(reg.interner().lookup("Noble"));
        let legendary = SupertypeSet(SupertypeSet::LEGENDARY);
        let mut gains = vec![
            ContinuousEffect::add_supertypes(id, id, legendary, Duration::Permanent),
            ContinuousEffect::add_subtypes(id, id, noble, Duration::Permanent),
        ];
        // "{T}: Add one mana of any color.", an ability for each color.
        gains.extend(ANY_COLOR.map(|(text, effect)| {
            let ability = ActivatedAbilityDef {
                text: text.into(),
                cost: ActivationCost::tap_only(),
                target_requirements: Vec::new(),
                is_mana_ability: true,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect,
            };
            ContinuousEffect::filtered_grant_activated(
                id,
                ObjectFilter::this_object(),
                ability,
                Duration::Permanent,
            )
        }));
        effects.extend(
            gains
                .into_iter()
                .map(|effect| Effect::InstallContinuousEffect { effect }),
        );
    }
    effects.push(Effect::DrawCards {
        player: entry.controller,
        count: 1,
    });
    effects
}

const ANY_COLOR: [(&str, ActivatedEffectFn); 5] = [
    ("{T}: Add {W}.", |_, ctx, _| add_one(ctx, ManaColor::White)),
    ("{T}: Add {U}.", |_, ctx, _| add_one(ctx, ManaColor::Blue)),
    ("{T}: Add {B}.", |_, ctx, _| add_one(ctx, ManaColor::Black)),
    ("{T}: Add {R}.", |_, ctx, _| add_one(ctx, ManaColor::Red)),
    ("{T}: Add {G}.", |_, ctx, _| add_one(ctx, ManaColor::Green)),
];

fn add_one(ctx: &ActivationContext, color: ManaColor) -> Vec<Effect> {
    vec![Effect::AddMana {
        player: ctx.controller,
        mana: vec![ManaUnit::plain(color, ctx.source)],
    }]
}
