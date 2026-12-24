// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Jet's Brainwashing — `{R}` sorcery.
//! "Kicker {3} (You may pay an additional {3} as you cast this spell.)
//! Target creature can't block this turn. If this spell was kicked, gain
//! control of that creature until end of turn, untap it, and it gains haste
//! until end of turn.
//! Create a Clue token. (It's an artifact with "{2}, Sacrifice this token:
//! Draw a card.")"

use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Jet's Brainwashing");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        keywords: vec![KeywordAbility::Kicker(
            ManaCost::parse("{3}").expect("valid cost"),
        )],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Target creature can't block this turn. If this spell was kicked, gain control of that creature until end of turn, untap it, and it gains haste until end of turn.\nCreate a Clue token.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(_state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let id = *id;
    let mut effects = vec![Effect::ForbidBlocking {
        target: id,
        duration: Duration::EndOfTurn,
    }];
    if entry.kicked {
        effects.push(Effect::ChangeControlEot {
            target: id,
            new_controller: entry.controller,
        });
        effects.push(Effect::Untap { target: id });
        effects.push(Effect::GrantKeyword {
            target: id,
            keyword: KeywordAbility::Haste,
            duration: Duration::EndOfTurn,
        });
    }
    effects.push(Effect::CreateCommodityToken {
        controller: entry.controller,
        kind: CommodityToken::Clue,
        count: 1,
    });
    effects
}
