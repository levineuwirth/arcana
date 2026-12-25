// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! True Ancestry — `{1}{G}` sorcery — Lesson.
//! "Return up to one target permanent card from your graveyard to your hand.
//! Create a Clue token. (It's an artifact with "{2}, Sacrifice this token:
//! Draw a card.")"

use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("True Ancestry");
    let lesson = reg.interner_mut().intern("Lesson");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lesson);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::SORCERY.into(),
        subtypes,
        ..Default::default()
    };
    // `ObjectFilter::permanent()` asks nothing of a card's types, so the
    // permanent types are named (CR 110.4a).
    let permanent_card_of_yours = ObjectFilter::new()
        .with_types_any(TypeLine(
            TypeLine::ARTIFACT
                | TypeLine::BATTLE
                | TypeLine::CREATURE
                | TypeLine::ENCHANTMENT
                | TypeLine::LAND
                | TypeLine::PLANESWALKER,
        ))
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Return up to one target permanent card from your graveyard to your hand.\nCreate a Clue token. (It's an artifact with \"{2}, Sacrifice this token: Draw a card.\")".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Card {
                    zone: Zone::Graveyard(0),
                    filter: permanent_card_of_yours,
                },
                count: TargetCount::UpTo(1),
                controller: Some(ControllerConstraint::You),
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

/// The Clue is made whether or not a card was targeted.
fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(id)) = entry.targets.targets.first() {
        effects.push(Effect::ReturnFromGraveyardToHand { target: *id });
    }
    effects.push(Effect::CreateCommodityToken {
        controller: entry.controller,
        kind: CommodityToken::Clue,
        count: 1,
    });
    effects
}
