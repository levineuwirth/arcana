// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ignis Scientia — `{1}{G}{U}` 2/2 Legendary Creature — Human Advisor.
//! "When Ignis Scientia enters, look at the top six cards of your library. You
//! may put a land card from among them onto the battlefield tapped. Put the
//! rest on the bottom of your library in a random order.
//! I've Come Up with a New Recipe! — {1}{G}{U}, {T}: Exile target card from a
//! graveyard. If a creature card was exiled this way, create a Food token."

use arcana_core::effects::{CommodityToken, DigDest, DigRest, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ignis Scientia");
    let human = reg.interner_mut().intern("Human");
    let advisor = reg.interner_mut().intern("Advisor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(advisor);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_dig_land,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{1}{G}{U}, {T}: Exile target card from a graveyard. If a creature card \
                       was exiled this way, create a Food token."
                    .into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{1}{G}{U}").expect("valid cost"),
                    tap: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::default(),
                    },
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::Any),
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: new_recipe,
            }),
    )
}

fn etb_dig_land(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DigTopNTo {
        player: trig.controller,
        count: 6,
        filter: Some(ObjectFilter::new().with_types(TypeLine::LAND.into())),
        min: 0,
        max: 1,
        dest: DigDest::BattlefieldTapped,
        rest: DigRest::BottomRandom,
    }]
}

fn new_recipe(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let is_creature = state
        .objects
        .get(*id)
        .is_some_and(|o| matches!(o.zone, Zone::Graveyard(_)) && o.characteristics.types.is_creature());
    let mut effects = vec![Effect::ExileFromGraveyard { target: *id }];
    if is_creature {
        effects.push(Effect::CreateCommodityToken {
            controller: ctx.controller,
            kind: CommodityToken::Food,
            count: 1,
        });
    }
    effects
}
