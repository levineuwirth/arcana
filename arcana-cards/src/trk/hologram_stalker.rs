// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hologram Stalker — `{4}{G}{G}` 2/2 Hirogen Warrior.
//! "When this creature enters, return target permanent card from your graveyard
//! to your hand."
//! "Whenever a card leaves your graveyard, create a 3/3 colorless Illusion
//! artifact creature token. This ability triggers only once each turn."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hologram Stalker");
    let hirogen = reg.interner_mut().intern("Hirogen");
    let warrior = reg.interner_mut().intern("Warrior");
    let _illusion = reg.interner_mut().intern("Illusion");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(hirogen);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    let permanent_card_types = TypeLine(
        TypeLine::ARTIFACT
            | TypeLine::BATTLE
            | TypeLine::CREATURE
            | TypeLine::ENCHANTMENT
            | TypeLine::LAND
            | TypeLine::PLANESWALKER,
    );

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_regrow_permanent,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::new()
                            .with_types_any(permanent_card_types)
                            .controlled_by(ControllerConstraint::You),
                    },
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(card_leaves_your_graveyard),
                intervening_if: None,
                effect: create_illusion_token,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::OncePerTurn,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_regrow_permanent(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ReturnFromGraveyardToHand { target: *id }]
}

fn card_leaves_your_graveyard(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::ZoneChange {
        object_id,
        from: Zone::Graveyard(gy_owner),
        to,
        ..
    } = event
    else {
        return false;
    };
    if matches!(to, Zone::Graveyard(dest_owner) if dest_owner == gy_owner) {
        return false;
    }
    let Some(src_ctrl) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    if *gy_owner != src_ctrl {
        return false;
    }
    state.object_or_lki(*object_id).is_none_or(|o| !o.is_token)
}

fn create_illusion_token(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let illusion = reg.interner().lookup("Illusion").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(illusion);
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: illusion,
            colors: ColorSet::colorless(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}
