// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Vengevine — `{2}{G}{G}` 4/3 Elemental with Haste.
//! "Whenever you cast a spell, if it's the second creature spell you cast this
//! turn, you may return this card from your graveyard to the battlefield."
//!
//! Decomposition:
//! * Haste — keyword.
//! * Graveyard recursion — a `SpellCast` (you) trigger that fires from the
//!   graveyard on the second creature spell you cast each turn, returning this card from the graveyard
//!   to the battlefield. ("may" is a resolution-time choice; minor fidelity
//!   gap.)

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Vengevine");
    let elemental = reg.interner_mut().intern("Elemental");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elemental);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(your_second_creature_spell),
            intervening_if: None,
            effect: return_self_from_graveyard,
            trigger_zones: vec![Zone::Graveyard(0)],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// "Whenever you cast a spell, if it's the second creature spell you cast this
/// turn": that stays true of the spell whatever is cast after it.
fn your_second_creature_spell(event: &arcana_core::events::GameEvent, s: &GameState, source: ObjectId) -> bool {
    script::spell_ordinal(s, event, &ObjectFilter::creature()).is_some_and(|(player, n)|
        n == 2 && s.object_or_lki(source).is_some_and(|o| o.controller == player))
}

fn return_self_from_graveyard(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::ReturnFromGraveyardToBattlefield { target: trig.source }]
}
