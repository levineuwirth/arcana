// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Disciple of Perdition — `{1}{B}` 1/3 Human Warlock.
//! "When this creature dies, choose one. If you have exactly 13 life, you may
//! choose both instead.
//!  • You draw a card and you lose 1 life.
//!  • Exile target opponent's graveyard. That player loses 1 life."
//!
//! The death trigger fires a MODAL choice ("choose one … choose both if you
//! have exactly 13 life"), but modal dispatch is only available for spell
//! abilities (dispatch_modal_effect / with_mode_effects), not triggered
//! abilities. There is also no "exile an entire graveyard" primitive. The
//! trigger is wired so the death event is recognized, but its body is GAP'd
//! rather than emit a non-modal best-of-one that would always pick one mode
//! and mis-resolve the card.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Disciple of Perdition");
    let human = reg.interner_mut().intern("Human");
    let warlock = reg.interner_mut().intern("Warlock");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(warlock);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfDies,
            intervening_if: None,
            effect: dies_modal,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn dies_modal(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "choose one (or both if exactly 13 life)" modal death trigger —
    // triggered-ability modal dispatch is not available, and "exile target
    // opponent's graveyard" has no whole-graveyard-exile primitive.
    Vec::new()
}
