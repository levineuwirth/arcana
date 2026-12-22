// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Shiko and Narset, Unified — `{1}{U}{R}{W}` Legendary 4/4 Human Spirit Dragon.
//!
//! Oracle:
//! * Flying, vigilance.
//! * Flurry — Whenever you cast your second spell each turn, copy that spell if
//!   it targets a permanent or player, and you may choose new targets for the
//!   copy. If you don't copy a spell this way, draw a card.
//!
//! Flurry is an ability word (not a usable KeywordAbility). The trigger is
//! emitted, but its payload is GAP'd: there is no PendingTrigger accessor
//! for the triggering spell's stack object, so "copy THAT spell" cannot target,
//! and emitting only the "otherwise draw a card" fallback would be a materially
//! wrong card (it would always draw).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    your_nth_spell,
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Shiko and Narset, Unified");
    let human = reg.interner_mut().intern("Human");
    let spirit = reg.interner_mut().intern("Spirit");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(spirit);
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::blue() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(your_nth_spell::<2>),
                intervening_if: None,
                effect: flurry,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn flurry(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "copy that spell if it targets a permanent or player, ... If you
    // don't copy a spell this way, draw a card." There is no accessor for the
    // triggering spell's stack object, so "copy that spell" cannot target.
    // Emitting only the draw fallback would be materially wrong, so the whole
    // payload is GAP'd.
    Vec::new()
}
