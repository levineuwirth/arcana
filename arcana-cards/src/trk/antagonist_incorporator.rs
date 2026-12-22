// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Antagonist Incorporator — `{1}{W}` 2/3 white Artifact Creature — Borg.
//! "Artifact creatures you control have \"Whenever this creature deals combat
//! damage to a player, you may pay {1}. If you do, create a 1/1 colorless Borg
//! artifact creature token.\""

use arcana_core::actions::OptionalPaymentKind;
use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
    GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Antagonist Incorporator");
    let borg = reg.interner_mut().intern("Borg");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(borg);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let granted = TriggeredAbilityDef {
        id: GRANTED_TRIGGER_ID_BASE + 1,
        trigger_condition: TriggerCondition::Custom(self_deals_combat_damage_to_player),
        intervening_if: None,
        effect: may_pay_one_create_borg,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::filtered_grant_triggered(
            NULL_OBJECT_ID,
            ObjectFilter::new()
                .with_types(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE))
                .controlled_by(ControllerConstraint::You),
            granted,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn self_deals_combat_damage_to_player(
    event: &GameEvent,
    _state: &GameState,
    source: ObjectId,
) -> bool {
    matches!(
        event,
        GameEvent::DamageDealt {
            source: dmg_src,
            target: DamageTarget::Player(_),
            amount,
            is_combat: true,
        } if *dmg_src == source && *amount > 0
    )
}

fn may_pay_one_create_borg(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let borg = reg
        .interner()
        .lookup("Borg")
        .expect("Borg interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(borg);
    let token = TokenDefinition {
        name: borg,
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![Effect::OptionalPayment {
        chooser: trig.controller,
        cost: OptionalPaymentKind::Mana(ManaCost::parse("{1}").expect("valid cost")),
        then: Box::new(Effect::CreateToken {
            controller: trig.controller,
            token,
        }),
        else_effect: None,
    }]
}
