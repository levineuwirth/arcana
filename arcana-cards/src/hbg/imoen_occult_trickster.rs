// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Imoen, Occult Trickster — `{1}{U}{B}` 3/2 Legendary Human Rogue Wizard.
//! Imoen, Occult Trickster can't be blocked.
//! Whenever Imoen deals combat damage to a player, you may exile an
//! instant or sorcery card from your graveyard. If you do, create a 2/2
//! black Zombie creature token.
//!
//! "Imoen can't be blocked" is a printed static.

use arcana_core::effects::{Effect, PickAction, TokenDefinition};
use arcana_core::layers::{Duration, ContinuousEffect, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Imoen, Occult Trickster");
    let human = reg.interner_mut().intern("Human");
    let rogue = reg.interner_mut().intern("Rogue");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(rogue);
    subtypes.0.insert(wizard);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![],
        ..Default::default()
    };

    // "Imoen can't be blocked."
    let unblockable = vec![ContinuousEffect::conditional_self(
        NULL_OBJECT_ID,
        SourceCondition::Always,
        SelfModification::CantBeBlocked,
        Duration::WhileSourceOnBattlefield,
    )];
    let _zombie = reg.interner_mut().intern("Zombie");
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(unblockable)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::DamageDealt {
                    source_filter: arcana_core::targets::ObjectFilter::this_object(),
                    target_filter: TargetFilter::Player,
                    combat_only: true,
                },
                intervening_if: None,
                effect: may_exile_for_a_zombie,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn may_exile_for_a_zombie(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let instant_or_sorcery =
        ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY));
    if script::graveyard_matching(state, &instant_or_sorcery, trig.controller, trig.controller) == 0 {
        return Vec::new();
    }
    let zombie = reg.interner().lookup("Zombie").expect("Zombie interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(zombie);
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::ChooseNFromZone {
                chooser: trig.controller,
                zone: Zone::Graveyard(trig.controller),
                filter: instant_or_sorcery,
                min: 1,
                max: 1,
                action: PickAction::Exile,
            },
            Effect::CreateToken {
                controller: trig.controller,
                token: TokenDefinition {
                    name: zombie,
                    colors: ColorSet::black(),
                    types: TypeLine::CREATURE.into(),
                    subtypes,
                    power: Some(PtValue::Fixed(2)),
                    toughness: Some(PtValue::Fixed(2)),
                    keywords: vec![],
                    abilities: vec![],
                },
            },
        ])),
        otherwise: None,
    }]
}
