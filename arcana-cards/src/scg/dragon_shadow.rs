// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dragon Shadow — `{1}{B}` enchantment — Aura.
//! "Enchant creature. Enchanted creature gets +1/+0 and has fear. When a
//!  creature with mana value 6 or greater enters, you may return this card
//!  from your graveyard to the battlefield attached to that creature."
//!
//! Buff Aura: +1/+0 and Fear are ETB-installed `attached_pt` + `attached_keyword`
//! continuous effects following `source.attached_to`. The graveyard-return
//! trigger keys on an unrelated creature entering (not an `AttachedCreatureDoes`
//! Self* condition) and asks to return the Aura from the graveyard onto that
//! creature — not expressible with the demonstrated API; that clause is GAP'd.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dragon Shadow");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_enchant(TargetFilter::Creature)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_install_grants,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_install_grants(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_pt(
                trig.source,
                1,
                0,
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_keyword(
                trig.source,
                KeywordAbility::Fear,
                Duration::WhileSourceOnBattlefield,
            ),
        },
    ]
    // GAP: "When a creature with mana value 6+ enters, you may return this card
    // from your graveyard to the battlefield attached to that creature" — keyed
    // on an unrelated permanent entering (not a Self* host condition) plus a
    // graveyard-to-battlefield reattach; not expressible with the shown API.
}
