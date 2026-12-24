// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Barrowgoyf — `{2}{B}` Lhurgoyf with Deathtouch and Lifelink. Power/toughness are
//! a characteristic-defining `*/1+*` (count of card types among cards in all
//! graveyards / that number + 1), a printed static. "Whenever this creature deals combat damage to a player, you may
//! mill that many cards. If you do, you may put a creature card from among them into
//! your hand." We mill the damage amount; the "put a creature card from among them"
//! rider is GAP'd (no among-milled-into-hand primitive).

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::{Zone, ZoneKind};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Barrowgoyf");
    let lhurgoyf = reg.interner_mut().intern("Lhurgoyf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(lhurgoyf);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Star),
        toughness: Some(PtValue::StarPlus(1)),
        keywords: vec![KeywordAbility::Deathtouch, KeywordAbility::Lifelink],
        ..Default::default()
    };

    // The printed `*`: the number of card types among cards in all graveyards.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::DamageDealt {
                source_filter: ObjectFilter::this_object(),
                target_filter: TargetFilter::Player,
                combat_only: true,
            },
            intervening_if: None,
            effect: mill_that_many,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn mill_that_many(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let n = trig.damage_amount().unwrap_or(0);
    // GAP: "you may put a creature card from among them into your hand" — no
    // among-milled-selection primitive.
    vec![Effect::Mill { player: trig.controller, count: n }]
}

/// Power: the number of card types among cards in all graveyards. Toughness:
/// that number plus 1.
fn star_value(s: &GameState, _source: ObjectId) -> (i32, i32) {
    // Kindred is a card type too (CR 300.1); a token is not a card (CR 111.6).
    let mut seen: u16 = 0;
    for o in s.objects.objects_in_zone_kind(ZoneKind::Graveyard).filter(|o| !o.is_token) {
        seen |= o.characteristics.types.0;
    }
    let n = TypeLine(seen).card_type_count() as i32;
    (n, n + 1)
}
