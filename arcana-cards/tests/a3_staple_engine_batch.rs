// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end behavioral and CR-edge-case tests for the A3 high-leverage
//! staple engine batch:
//! - Collected Company (`Effect::DigTopNTo`, `DigDest::Battlefield`, multi-pick view)
//! - Etched Champion (`SourceCondition::ControllerControlsAtLeast`,
//!   `SelfModification::GrantKeyword`, protection SBA detachment)
//! - Remand (`Effect::CounterTo`, `CounterDestination::*`, CR 701.5f / 702.34a)
//! - Emrakul, the Aeons Torn (`ProtectionQuality::ColoredSpells` across all four
//!   DEBT axes, `KeywordAbility::Annihilator`, cast extra-turn trigger,
//!   graveyard-from-anywhere owner shuffle)

use arcana_core::actions::{Action, CastModifier, ChoiceKind, ChoiceResponse};
use arcana_core::combat::DefendingEntity;
use arcana_core::effects::{
    CounterDestination, Effect, KeywordAbility, ProtectionQuality,
};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry, SpellAbilityDef,
};
use arcana_core::sba::apply_state_based_actions;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, Color, ColorSet, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::view::view_state;
use arcana_core::zones::Zone;

fn setup_main_phase(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn add_mana(s: &mut GameState, player: PlayerId, color: ManaColor, count: usize) {
    for _ in 0..count {
        s.player_mut(player)
            .mana_pool
            .add(ManaUnit::plain(color, NULL_OBJECT_ID));
    }
}

fn put_card(
    s: &mut GameState,
    reg: &CardRegistry,
    owner: PlayerId,
    zone: Zone,
    card_id: CardId,
) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(card_id).expect("registered card");
    let obj = GameObject::new(id, owner, zone, card_id, def.initial_characteristics().clone());
    s.objects.insert(obj);
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
    } else if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn register_vanilla_creature(
    reg: &mut CardRegistry,
    name: &str,
    cost: &str,
    colors: ColorSet,
    p: i32,
    t: i32,
    keywords: Vec<KeywordAbility>,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors,
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        keywords,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_plain_artifact(reg: &mut CardRegistry, name: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        colors: ColorSet::colorless(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_plain_land(reg: &mut CardRegistry, name: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        colors: ColorSet::colorless(),
        types: TypeLine::LAND.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_red_bolt(reg: &mut CardRegistry) -> CardId {
    fn resolve(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::DealDamage {
            target: DamageTarget::Object(*id),
            amount: 3,
            source: entry.id,
        }]
    }
    let nm = reg.interner_mut().intern("Test Bolt");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{R}").unwrap()),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
            text: "Deal 3 damage to target creature.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn register_red_aura(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Test Red Aura");
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{R}").unwrap()),
        colors: ColorSet::red(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        is_aura: true,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
            text: "Enchant creature.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: |_, _, _| Vec::new(),
        }),
    )
}

fn pass_both(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..2 {
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
        if s.pending_choice.is_some() {
            break;
        }
    }
    s
}

#[test]
fn collected_company_puts_up_to_two_cmc3_creatures_onto_battlefield_simultaneously() {
    let mut reg = CardRegistry::new();
    let coco = arcana_cards::dtk::collected_company::register(&mut reg);
    let bears = register_vanilla_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), 2, 2, vec![]);
    let elf3 = register_vanilla_creature(&mut reg, "ThreeDrop", "{2}{G}", ColorSet::green(), 3, 3, vec![]);
    let big4 = register_vanilla_creature(&mut reg, "FourDrop", "{3}{G}", ColorSet::green(), 4, 4, vec![]);
    let bolt = register_red_bolt(&mut reg);
    let forest = register_plain_land(&mut reg, "Forest");

    let mut s = setup_main_phase(0);
    let coco_id = put_card(&mut s, &reg, 0, Zone::Hand(0), coco);
    // Top 6 cards of P0's library: Bear (MV 2), FourDrop (MV 4 - excluded),
    // Bolt (noncreature - excluded), ThreeDrop (MV 3), Forest, Forest;
    // 7th card (index 6) = Forest sentinel that must stay on top.
    let c_bear = put_card(&mut s, &reg, 0, Zone::Library(0), bears);
    let c_big4 = put_card(&mut s, &reg, 0, Zone::Library(0), big4);
    let c_bolt = put_card(&mut s, &reg, 0, Zone::Library(0), bolt);
    let c_elf3 = put_card(&mut s, &reg, 0, Zone::Library(0), elf3);
    let c_land1 = put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    let c_land2 = put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    let c_seventh = put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    add_mana(&mut s, 0, ManaColor::Green, 4);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == coco_id))
        .expect("Collected Company castable");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);

    // Must pause on PickCards { min: 0, max: 2 } with ONLY Bear and ThreeDrop.
    let pc = s.pending_choice.as_ref().expect("CoCo PickCards choice");
    match &pc.kind {
        ChoiceKind::PickCards { candidates, min, max } => {
            assert_eq!((*min, *max), (0, 2));
            assert_eq!(candidates.len(), 2);
            assert!(candidates.contains(&c_bear) && candidates.contains(&c_elf3));
            assert!(!candidates.contains(&c_big4));
            assert!(!candidates.contains(&c_bolt));
        }
        other => panic!("expected PickCards, got {other:?}"),
    }

    let legal = legal_actions(&s, &reg);
    // Multi-pick choice must NOT open the single-card search modal.
    assert!(
        view_state(&s, &reg, 0, &legal).choice.is_none(),
        "multi-pick CoCo must fall back to subset action list"
    );
    // All 4 subsets ([], [bear], [elf3], [bear, elf3]) must be offered.
    let pick_actions: Vec<_> = legal
        .iter()
        .filter(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PickCards { .. }, ..
        }))
        .collect();
    assert_eq!(pick_actions.len(), 4, "expected 4 subsets for 2 hits");

    let pick_both = legal
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PickCards { picked }, ..
        } if picked.len() == 2))
        .expect("2-card pick action");
    let (s, _) = engine::step(s, pick_both, &reg);
    assert!(s.pending_choice.is_none());

    // Both chosen creatures are now on the battlefield under P0.
    let bf_creatures: Vec<_> = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == 0 && o.is_creature())
        .collect();
    assert_eq!(bf_creatures.len(), 2, "both MV<=3 creatures entered battlefield");

    // Library has 5 cards left: untouched 7th card on top, other 4 on bottom.
    let lib = &s.player(0).library_top_to_bottom;
    assert_eq!(lib.len(), 5);
    assert_eq!(lib[0], c_seventh, "untouched 7th card stays on top");
    let bottom: std::collections::HashSet<ObjectId> = lib[1..].iter().copied().collect();
    assert_eq!(
        bottom,
        [c_big4, c_bolt, c_land1, c_land2].into_iter().collect()
    );

    // 0-hit CoCo sweeps all 6 looked-at cards to bottom with no choice prompt.
    let mut s2 = setup_main_phase(0);
    let coco2 = put_card(&mut s2, &reg, 0, Zone::Hand(0), coco);
    for _ in 0..6 {
        put_card(&mut s2, &reg, 0, Zone::Library(0), forest);
    }
    let sentinel = put_card(&mut s2, &reg, 0, Zone::Library(0), big4);
    add_mana(&mut s2, 0, ManaColor::Green, 4);
    let cast2 = legal_actions(&s2, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == coco2))
        .unwrap();
    let (s2, _) = engine::step(s2, cast2, &reg);
    let s2 = pass_both(s2, &reg);
    assert!(s2.pending_choice.is_none(), "0 hits should not prompt");
    assert_eq!(s2.player(0).library_top_to_bottom[0], sentinel);
}

#[test]
fn etched_champion_metalcraft_toggles_protection_and_drops_colored_auras() {
    let mut reg = CardRegistry::new();
    let champ = arcana_cards::mm2::etched_champion::register(&mut reg);
    let bauble = register_plain_artifact(&mut reg, "Bauble");
    let bolt = register_red_bolt(&mut reg);
    let red_aura = register_red_aura(&mut reg);
    let red_blocker = register_vanilla_creature(&mut reg, "RedGuy", "{R}", ColorSet::red(), 2, 2, vec![]);
    let colorless_blocker = register_vanilla_creature(&mut reg, "Construct", "{2}", ColorSet::colorless(), 2, 2, vec![]);

    let mut s = setup_main_phase(1);
    let ec = put_card(&mut s, &reg, 0, Zone::Battlefield, champ);
    let art1 = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
    let opp_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble);
    let _ = opp_art; // Opponent's artifact must NOT count for P0's Metalcraft!
    let bolt_id = put_card(&mut s, &reg, 1, Zone::Hand(1), bolt);
    let rb = put_card(&mut s, &reg, 1, Zone::Battlefield, red_blocker);
    let cb = put_card(&mut s, &reg, 1, Zone::Battlefield, colorless_blocker);
    let aura_id = put_card(&mut s, &reg, 1, Zone::Battlefield, red_aura);
    // Attach the red Aura while Metalcraft is OFF (only 2 artifacts controlled by P0).
    s.objects.get_mut(aura_id).unwrap().attached_to = Some(ec);
    s.objects.get_mut(ec).unwrap().attachments.push(aura_id);
    add_mana(&mut s, 1, ManaColor::Red, 1);

    assert!(!s.has_keyword(ec, &KeywordAbility::Protection(ProtectionQuality::AnyColor)));
    apply_state_based_actions(&mut s);
    assert_eq!(s.objects.get(aura_id).unwrap().zone, Zone::Battlefield, "aura stays while metalcraft off");
    assert!(
        legal_actions(&s, &reg).iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == bolt_id && targets.targets == vec![TargetChoice::Object(ec)])),
        "red bolt can target Etched Champion without Metalcraft"
    );
    assert!(s.blocker_eligible(rb, ec), "red creature can block without Metalcraft");

    // 3rd artifact enters under P0 -> Metalcraft turns ON!
    let art2 = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
    assert!(
        s.has_keyword(ec, &KeywordAbility::Protection(ProtectionQuality::AnyColor)),
        "Metalcraft grants Protection(AnyColor) at 3 artifacts"
    );
    // Colored Aura detaches/dies on SBA (CR 702.16c).
    apply_state_based_actions(&mut s);
    assert!(
        s.objects.get(aura_id).is_none()
            || !s.objects.get(aura_id).unwrap().zone.is_battlefield(),
        "colored Aura falls off on SBA once Metalcraft turns on"
    );
    // Colored spell targeting blocked, colored blocking blocked, colored damage prevented.
    assert!(
        !legal_actions(&s, &reg).iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == bolt_id && targets.targets == vec![TargetChoice::Object(ec)])),
        "red bolt cannot target Etched Champion with Metalcraft"
    );
    assert!(!s.blocker_eligible(rb, ec), "red creature cannot block with Metalcraft");
    assert!(s.blocker_eligible(cb, ec), "colorless creature CAN block with Metalcraft");
    s.deal_damage(rb, DamageTarget::Object(ec), 2, false);
    assert_eq!(s.objects.get(ec).unwrap().damage_marked, 0, "red damage prevented");
    s.deal_damage(cb, DamageTarget::Object(ec), 1, false);
    assert_eq!(s.objects.get(ec).unwrap().damage_marked, 1, "colorless damage not prevented");

    // Remove 1 artifact -> Metalcraft turns OFF again.
    let _ = art1;
    s.move_object_to_zone(art2, Zone::Graveyard(0), MoveCause::SpellResolution);
    assert!(!s.has_keyword(ec, &KeywordAbility::Protection(ProtectionQuality::AnyColor)));
    assert!(s.blocker_eligible(rb, ec), "red creature can block again once Metalcraft drops");

    // Colored Equipment detaches (stays on battlefield) while colorless Equipment stays attached!
    let red_equip = {
        let nm = reg.interner_mut().intern("Red Sword");
        reg.register(CardDefinition::new(
            nm,
            Characteristics {
                name: nm,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::ARTIFACT.into(),
                ..Default::default()
            },
        ))
    };
    let colorless_equip = register_plain_artifact(&mut reg, "Colorless Sword");
    let red_eq_id = put_card(&mut s, &reg, 1, Zone::Battlefield, red_equip);
    let cl_eq_id = put_card(&mut s, &reg, 0, Zone::Battlefield, colorless_equip);
    // Re-enable Metalcraft (art2 back on battlefield; note cl_eq_id is P0's 3rd artifact!).
    s.objects.get_mut(red_eq_id).unwrap().attached_to = Some(ec);
    s.objects.get_mut(ec).unwrap().attachments.push(red_eq_id);
    s.objects.get_mut(cl_eq_id).unwrap().attached_to = Some(ec);
    s.objects.get_mut(ec).unwrap().attachments.push(cl_eq_id);
    assert!(s.has_keyword(ec, &KeywordAbility::Protection(ProtectionQuality::AnyColor)));
    apply_state_based_actions(&mut s);
    assert_eq!(s.objects.get(red_eq_id).unwrap().attached_to, None, "colored Equipment detached on SBA");
    assert_eq!(s.objects.get(red_eq_id).unwrap().zone, Zone::Battlefield, "detached Equipment stays on battlefield");
    assert_eq!(s.objects.get(cl_eq_id).unwrap().attached_to, Some(ec), "colorless Equipment stays attached");

    // Recursion guard: Layer-6 ControllerControlsAtLeast checking a keyword filter
    // must never overflow the stack.
    s.add_continuous_effect(ContinuousEffect::conditional_self(
        ec,
        SourceCondition::ControllerControlsAtLeast {
            filter: ObjectFilter::creature().with_keyword(KeywordAbility::Flying),
            min: 1,
        },
        SelfModification::GrantKeyword(KeywordAbility::Flying),
        Duration::WhileSourceOnBattlefield,
    ));
    assert!(!s.has_keyword(ec, &KeywordAbility::Flying));
}

#[test]
fn remand_counters_to_hand_draws_and_respects_uncounterable_and_flashback() {
    let mut reg = CardRegistry::new();
    let remand = arcana_cards::j25::remand::register(&mut reg);
    let emrakul = arcana_cards::s2x2::emrakul_the_aeons_torn::register(&mut reg);
    let bear = register_vanilla_creature(&mut reg, "Grizzly", "{1}{G}", ColorSet::green(), 2, 2, vec![]);
    let forest = register_plain_land(&mut reg, "Forest");

    // Flashback sorcery for CR 702.34a test.
    let fb_nm = reg.interner_mut().intern("Test Flashback");
    let fb_card = reg.register(
        CardDefinition::new(
            fb_nm,
            Characteristics {
                name: fb_nm,
                mana_cost: Some(ManaCost::parse("{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::SORCERY.into(),
                keywords: vec![KeywordAbility::Flashback(ManaCost::parse("{U}").unwrap())],
                ..Default::default()
            },
        )
        .with_spell_ability(SpellAbilityDef {
            text: "Gain 1 life.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 1 }],
        }),
    );

    // Case A: normal spell countered by Remand -> owner's hand + caster draws 1.
    let mut s = setup_main_phase(0);
    let bear_id = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let remand_id = put_card(&mut s, &reg, 1, Zone::Hand(1), remand);
    let draw_card = put_card(&mut s, &reg, 1, Zone::Library(1), forest);
    add_mana(&mut s, 0, ManaColor::Green, 2);
    add_mana(&mut s, 1, ManaColor::Blue, 2);

    let cast_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bear_id))
        .unwrap();
    let (s, _) = engine::step(s, cast_bear, &reg);
    let (s, _) = engine::step(s, Action::PassPriority, &reg); // P0 passes to P1
    let bear_stack = s.top_of_stack().unwrap().id;
    let cast_remand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == remand_id && targets.targets == vec![TargetChoice::Object(bear_stack)]))
        .expect("P1 can Remand P0's spell");
    let (s, _) = engine::step(s, cast_remand, &reg);
    let s = pass_both(s, &reg);

    assert!(s.stack_is_empty(), "countered bear removed from stack");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "countered spell returned to P0's hand");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0, "countered spell did NOT go to graveyard");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "P1 drew a card");
    assert!(s.player(1).library_top_to_bottom.is_empty(), "P1's library emptied by draw");
    let _ = draw_card;

    // Case B: uncounterable spell (Emrakul) -> stays on stack, P1 STILL draws 1 (CR 701.5f).
    let mut s = setup_main_phase(0);
    let em_id = put_card(&mut s, &reg, 0, Zone::Hand(0), emrakul);
    let remand_id = put_card(&mut s, &reg, 1, Zone::Hand(1), remand);
    let draw_card = put_card(&mut s, &reg, 1, Zone::Library(1), forest);
    add_mana(&mut s, 0, ManaColor::Colorless, 15);
    add_mana(&mut s, 1, ManaColor::Blue, 2);

    let cast_em = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == em_id))
        .unwrap();
    let (s, _) = engine::step(s, cast_em, &reg);
    // Emrakul is on stack below its cast trigger; resolve cast trigger first or target Emrakul directly.
    let em_stack = s
        .stack_entries()
        .iter()
        .find(|e| e.is_spell())
        .unwrap()
        .id;
    let (s, _) = engine::step(s, Action::PassPriority, &reg); // P0 passes to P1
    let cast_remand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == remand_id && targets.targets == vec![TargetChoice::Object(em_stack)]))
        .expect("Remand can still target uncounterable spell");
    let (s, _) = engine::step(s, cast_remand, &reg);
    let s = pass_both(s, &reg);

    assert!(s.find_stack_entry(em_stack).is_some(), "uncounterable Emrakul stays on stack");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "uncounterable spell not returned to hand");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "Remand still draws a card");
    assert!(s.player(1).library_top_to_bottom.is_empty());
    let _ = draw_card;

    // Case C: Flashback spell countered by Remand -> exiled (CR 702.34a), NOT hand!
    let mut s = setup_main_phase(0);
    let fb_id = put_card(&mut s, &reg, 0, Zone::Graveyard(0), fb_card);
    let remand_id = put_card(&mut s, &reg, 1, Zone::Hand(1), remand);
    put_card(&mut s, &reg, 1, Zone::Library(1), forest);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    add_mana(&mut s, 1, ManaColor::Blue, 2);

    let cast_fb = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, cast_modifier: CastModifier::Flashback, .. }
            if *object_id == fb_id))
        .expect("Flashback castable");
    let (s, _) = engine::step(s, cast_fb, &reg);
    let fb_stack = s.top_of_stack().unwrap().id;
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    let cast_remand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == remand_id && targets.targets == vec![TargetChoice::Object(fb_stack)]))
        .unwrap();
    let (s, _) = engine::step(s, cast_remand, &reg);
    let s = pass_both(s, &reg);

    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "flashback spell does not return to hand");
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 1, "flashback replacement exiles countered spell");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "P1 still drew a card");

    // Case D: CounterDestination::TopOfLibrary / BottomOfLibrary / Exile direct check.
    let mut s = setup_main_phase(0);
    let existing_top = put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    let spell1 = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let entry1 = s.announce_spell_on_stack(spell1, 0, Default::default(), vec![], None, vec![]);
    Effect::CounterTo { target: entry1, destination: CounterDestination::TopOfLibrary }.execute(&mut s);
    assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
    assert_ne!(s.player(0).library_top_to_bottom[0], existing_top, "countered spell placed on TOP");
    assert_eq!(s.player(0).library_top_to_bottom[1], existing_top);

    let spell2 = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let entry2 = s.announce_spell_on_stack(spell2, 0, Default::default(), vec![], None, vec![]);
    Effect::CounterTo { target: entry2, destination: CounterDestination::BottomOfLibrary }.execute(&mut s);
    assert_eq!(s.player(0).library_top_to_bottom.len(), 3);
    assert_eq!(s.player(0).library_top_to_bottom[1], existing_top, "countered spell placed on BOTTOM");

    let spell3 = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let entry3 = s.announce_spell_on_stack(spell3, 0, Default::default(), vec![], None, vec![]);
    Effect::CounterTo { target: entry3, destination: CounterDestination::Exile }.execute(&mut s);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 1);
}

#[test]
fn emrakul_cast_extra_turn_colored_spells_protection_annihilator_and_gy_shuffle() {
    let mut reg = CardRegistry::new();
    let emrakul = arcana_cards::s2x2::emrakul_the_aeons_torn::register(&mut reg);
    let bolt = register_red_bolt(&mut reg);
    let red_aura = register_red_aura(&mut reg);
    let white_flyer = register_vanilla_creature(
        &mut reg, "Spirit", "{W}", ColorSet::white(), 1, 1, vec![KeywordAbility::Flying],
    );
    let land = register_plain_land(&mut reg, "Plains");

    // Red permanent with an activated ping ability (ability != spell -> CAN target & damage Emrakul).
    let pinger_nm = reg.interner_mut().intern("Red Pinger");
    let pinger = reg.register(
        CardDefinition::new(
            pinger_nm,
            Characteristics {
                name: pinger_nm,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                ..Default::default()
            },
        )
        .with_activated_ability(ActivatedAbilityDef {
            text: "{T}: Deal 1 damage to target creature.".into(),
            cost: ActivationCost { tap: true, ..ActivationCost::default() },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: |_, ctx, _| {
                let Some(TargetChoice::Object(t)) = ctx.targets.targets.first() else { return vec![]; };
                vec![Effect::DealDamage { target: DamageTarget::Object(*t), amount: 1, source: ctx.source }]
            },
        }),
    );

    // Red card with a hand-activated (Channel-style) ability -> ability != spell!
    let chan_nm = reg.interner_mut().intern("Red Channel");
    let channel_card = reg.register(
        CardDefinition::new(
            chan_nm,
            Characteristics {
                name: chan_nm,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(1)),
                toughness: Some(PtValue::Fixed(1)),
                ..Default::default()
            },
        )
        .with_activated_ability(ActivatedAbilityDef {
            text: "{R}, Discard this card: Deal 2 damage to target creature.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{R}").unwrap(),
                discard_self: true,
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Hand,
            is_instant_speed: true,
            face_gate: None,
            effect: |_, ctx, _| {
                let Some(TargetChoice::Object(t)) = ctx.targets.targets.first() else { return vec![]; };
                vec![Effect::DealDamage { target: DamageTarget::Object(*t), amount: 2, source: ctx.source }]
            },
        }),
    );

    // 1. Cast Emrakul -> extra turn trigger fires and resolves; Emrakul enters battlefield.
    let mut s = setup_main_phase(0);
    let em_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), emrakul);
    add_mana(&mut s, 0, ManaColor::Colorless, 15);
    let cast_em = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == em_hand))
        .expect("Emrakul castable");
    let (s, _) = engine::step(s, cast_em, &reg);
    // Stack has Emrakul (spell) + cast trigger (top). Resolve both.
    assert_eq!(s.stack_size(), 2, "Emrakul spell + cast extra-turn trigger on stack");
    let s = pass_both(s, &reg); // resolves cast trigger
    assert_eq!(s.turn.extra_turns, vec![0], "cast trigger queued an extra turn for P0");
    let mut s = pass_both(s, &reg); // resolves Emrakul onto battlefield

    let em_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.controller == 0 && o.is_creature())
        .expect("Emrakul on battlefield")
        .id;

    // 2. Protection from colored spells (CR 702.16b) across all 4 DEBT axes.
    s.priority.give_to(1);
    let bolt_id = put_card(&mut s, &reg, 1, Zone::Hand(1), bolt);
    let aura_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), red_aura);
    let pinger_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, pinger);
    s.objects.get_mut(pinger_bf).unwrap().status.summoning_sick = false;
    let chan_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), channel_card);
    let flyer_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, white_flyer);
    add_mana(&mut s, 1, ManaColor::Red, 3);

    let p1_legal = legal_actions(&s, &reg);
    // Colored instant spell CANNOT target Emrakul.
    assert!(
        !p1_legal.iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == bolt_id && targets.targets == vec![TargetChoice::Object(em_bf)])),
        "colored instant spell must not target Emrakul"
    );
    // Colored Aura spell CANNOT target Emrakul while being cast.
    assert!(
        !p1_legal.iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == aura_hand && targets.targets == vec![TargetChoice::Object(em_bf)])),
        "colored Aura spell must not target Emrakul"
    );
    // Battlefield colored permanent's activated ability CAN target Emrakul!
    assert!(
        p1_legal.iter().any(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
            if *source == pinger_bf && targets.targets == vec![TargetChoice::Object(em_bf)])),
        "colored permanent's activated ability CAN target Emrakul"
    );
    // Hand-activated (Channel) ability of a colored card CAN target Emrakul!
    assert!(
        p1_legal.iter().any(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
            if *source == chan_hand && targets.targets == vec![TargetChoice::Object(em_bf)])),
        "colored card's hand-activated ability CAN target Emrakul"
    );
    // Colored Flyer CAN block Emrakul!
    assert!(s.blocker_eligible(flyer_bf, em_bf), "colored creature CAN block Emrakul");
    // Colored Aura put onto battlefield without being cast STAYS attached!
    let aura_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, red_aura);
    s.objects.get_mut(aura_bf).unwrap().attached_to = Some(em_bf);
    s.objects.get_mut(em_bf).unwrap().attachments.push(aura_bf);
    apply_state_based_actions(&mut s);
    assert_eq!(
        s.objects.get(aura_bf).unwrap().zone,
        Zone::Battlefield,
        "non-cast colored Aura stays attached to Emrakul"
    );
    // Damage from a colored SPELL on the stack is prevented; damage from a colored
    // PERMANENT on the battlefield is NOT prevented.
    let stack_bolt = s.announce_spell_on_stack(bolt_id, 1, Default::default(), vec![], None, vec![]);
    s.deal_damage(stack_bolt, DamageTarget::Object(em_bf), 3, false);
    assert_eq!(s.objects.get(em_bf).unwrap().damage_marked, 0, "colored spell damage prevented");
    s.deal_damage(pinger_bf, DamageTarget::Object(em_bf), 1, false);
    assert_eq!(s.objects.get(em_bf).unwrap().damage_marked, 1, "colored permanent damage NOT prevented");
    let _ = s.remove_stack_entry_by_id(stack_bolt);

    // 3. Annihilator 6: Emrakul attacks P1 (who has 8 permanents) -> P1 sacrifices 6.
    let mut s = setup_main_phase(0);
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::BeginCombat;
    let em_atk = put_card(&mut s, &reg, 0, Zone::Battlefield, emrakul);
    s.objects.get_mut(em_atk).unwrap().status.summoning_sick = false;
    let mut p1_perms = Vec::new();
    for _ in 0..8 {
        p1_perms.push(put_card(&mut s, &reg, 1, Zone::Battlefield, land));
    }
    let s = pass_both(s, &reg); // advances cleanly into DeclareAttackers special action
    let atk_action = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == em_atk
                && attackers[0].defending == DefendingEntity::Player(1)))
        .expect("Emrakul can declare attack");
    let (s, _) = engine::step(s, atk_action, &reg);
    assert_eq!(s.stack_size(), 1, "Annihilator 6 trigger on stack");
    let s = pass_both(s, &reg);

    let pc = s.pending_choice.as_ref().expect("Annihilator sacrifice choice");
    assert_eq!(pc.choosing_player, 1);
    match &pc.kind {
        ChoiceKind::PickCards { candidates, min, max } => {
            assert_eq!(candidates.len(), 8);
            assert_eq!((*min, *max), (6, 6));
        }
        other => panic!("expected PickCards(6,6), got {other:?}"),
    }
    let sac_action = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PickCards { picked }, ..
        } if picked.len() == 6))
        .expect("sacrifice-6 choice");
    let (s, _) = engine::step(s, sac_action, &reg);
    assert_eq!(
        s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 1).count(),
        2,
        "defending player sacrificed 6 of 8 permanents"
    );

    // 4. Graveyard-from-anywhere trigger: discard from hand AND dies while
    //    opponent-controlled both shuffle OWNER's graveyard into OWNER's library.
    let mut s = setup_main_phase(0);
    let em_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), emrakul);
    let _other_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), land);
    let _lib_card = put_card(&mut s, &reg, 0, Zone::Library(0), land);
    // Discard Emrakul from hand -> enters P0's graveyard -> trigger fires.
    let _ = s.discard_object(0, em_hand, MoveCause::SpellResolution);
    // Advance via PassPriority so engine collects and puts trigger on stack.
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    assert_eq!(s.stack_size(), 1, "Emrakul graveyard trigger queued on stack");
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0, "owner graveyard shuffled into library");
    assert_eq!(s.player(0).library_top_to_bottom.len(), 3, "library holds original + other_gy + Emrakul");

    // Also verify from library (mill) -> graveyard trigger fires and shuffles!
    let mut s = setup_main_phase(0);
    let _em_lib = put_card(&mut s, &reg, 0, Zone::Library(0), emrakul);
    let _other_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), land);
    Effect::Mill { player: 0, count: 1 }.execute(&mut s);
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    assert_eq!(s.stack_size(), 1, "milled Emrakul triggers graveyard shuffle");
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0);
    assert_eq!(s.player(0).library_top_to_bottom.len(), 2);

    // Also verify dies while controlled by OPPONENT shuffles OWNER's (P0's) graveyard, not P1's!
    let mut s = setup_main_phase(0);
    let em_stolen = put_card(&mut s, &reg, 0, Zone::Battlefield, emrakul);
    s.objects.get_mut(em_stolen).unwrap().controller = 1;
    let _p0_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), land);
    let _p1_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), land);
    s.move_object_to_zone(em_stolen, Zone::Graveyard(0), MoveCause::SpellResolution);
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    assert_eq!(s.stack_size(), 1, "stolen Emrakul dying still triggers owner shuffle");
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0, "owner P0 graveyard shuffled");
    assert_eq!(s.player(0).library_top_to_bottom.len(), 2, "owner P0 library received both cards");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 1, "opponent P1 graveyard untouched");

    // Multiple Annihilator instances trigger separately (CR 702.86b) and attacking a
    // planeswalker forces that planeswalker's controller to sacrifice.
    let double_ann = register_vanilla_creature(
        &mut reg,
        "Double Eldrazi",
        "{8}",
        ColorSet::colorless(),
        8,
        8,
        vec![KeywordAbility::Annihilator(1), KeywordAbility::Annihilator(2)],
    );
    let pw_nm = reg.interner_mut().intern("Test Walker");
    let pw_card = reg.register(CardDefinition::new(
        pw_nm,
        Characteristics {
            name: pw_nm,
            mana_cost: Some(ManaCost::parse("{3}").unwrap()),
            colors: ColorSet::colorless(),
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(4),
            ..Default::default()
        },
    ));
    let mut s = setup_main_phase(0);
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::BeginCombat;
    let da = put_card(&mut s, &reg, 0, Zone::Battlefield, double_ann);
    s.objects.get_mut(da).unwrap().status.summoning_sick = false;
    let pw = put_card(&mut s, &reg, 1, Zone::Battlefield, pw_card);
    for _ in 0..4 {
        put_card(&mut s, &reg, 1, Zone::Battlefield, land);
    }
    let s = pass_both(s, &reg);
    let atk_pw = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == da
                && attackers[0].defending == DefendingEntity::Planeswalker(pw)))
        .expect("can attack planeswalker");
    let (s, _) = engine::step(s, atk_pw, &reg);
    // Annihilator 1 goes on the stack first.
    let first = Catchup::new(false).missing(&s).expect("two different abilities");
    let (s, _) = engine::step(s, first, &reg);
    assert_eq!(s.stack_size(), 2, "two separate Annihilator triggers stacked (CR 702.86b)");
    // Resolve first trigger (Annihilator 2 is on top of stack).
    let s = pass_both(s, &reg);
    let pick2 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PickCards { picked }, ..
        } if picked.len() == 2))
        .expect("Annihilator 2 sacrifice choice");
    let (s, _) = engine::step(s, pick2, &reg);
    // Resolve second trigger (Annihilator 1).
    let s = pass_both(s, &reg);
    let pick1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PickCards { picked }, ..
        } if picked.len() == 1))
        .expect("Annihilator 1 sacrifice choice");
    let (s, _) = engine::step(s, pick1, &reg);
    // Started with 5 permanents (pw + 4 lands), sacrificed 2 + 1 = 3 -> 2 remain.
    assert_eq!(
        s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 1).count(),
        2
    );
}

fn resolve_stack_choosing_color(
    mut s: GameState,
    reg: &CardRegistry,
    chosen: Color,
) -> GameState {
    for _ in 0..40 {
        if let Some(pc) = s.pending_choice.as_ref() {
            if matches!(pc.kind, ChoiceKind::ChooseColor) {
                let id = pc.id;
                let (ns, _) = engine::step(
                    s,
                    Action::SubmitResolutionChoice {
                        id,
                        response: ChoiceResponse::ChooseColor { color: chosen },
                    },
                    reg,
                );
                s = ns;
                continue;
            }
            break;
        }
        if s.stack_is_empty() {
            break;
        }
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
    }
    s
}

fn cast_aura_onto(
    mut s: GameState,
    reg: &CardRegistry,
    caster: PlayerId,
    aura_card: CardId,
    target: ObjectId,
    chosen_color: Option<Color>,
) -> (GameState, ObjectId) {
    let hand_id = put_card(&mut s, reg, caster, Zone::Hand(caster), aura_card);
    add_mana(&mut s, caster, ManaColor::White, 5);
    add_mana(&mut s, caster, ManaColor::Colorless, 5);
    s.priority.give_to(caster);
    let cast = legal_actions(&s, reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == hand_id && targets.targets == vec![TargetChoice::Object(target)]))
        .expect("Aura castable onto target");
    let (s, _) = engine::step(s, cast, reg);
    let s = resolve_stack_choosing_color(s, reg, chosen_color.unwrap_or(Color::White));
    let bf_id = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == aura_card && o.controller == caster && o.attached_to == Some(target))
        .map(|o| o.id)
        .unwrap_or(0);
    (s, bf_id)
}

#[test]
fn protection_aura_exemptions_preserve_wards_blessings_and_detach_non_exempt() {
    let mut reg = CardRegistry::new();
    let bear_card = register_vanilla_creature(
        &mut reg, "Grizzly Bears", "{1}{G}", ColorSet::green(), 2, 2, vec![],
    );
    let white_ward = arcana_cards::s4ed::white_ward::register(&mut reg);
    let blue_ward = arcana_cards::s4ed::blue_ward::register(&mut reg);
    let black_ward = arcana_cards::s4ed::black_ward::register(&mut reg);
    let red_ward = arcana_cards::s4ed::red_ward::register(&mut reg);
    let green_ward = arcana_cards::s4ed::green_ward::register(&mut reg);
    let spectra_ward = arcana_cards::m15::spectra_ward::register(&mut reg);
    let cho_manno = arcana_cards::mmq::cho_manno_s_blessing::register(&mut reg);
    let benevolent = arcana_cards::cmr::benevolent_blessing::register(&mut reg);
    let ward_of_lights = arcana_cards::mir::ward_of_lights::register(&mut reg);
    let floating_shield = arcana_cards::tor::floating_shield::register(&mut reg);
    let pacifism = arcana_cards::mir::pacifism::register(&mut reg);
    let etched_champ = arcana_cards::mm2::etched_champion::register(&mut reg);
    let bauble = register_plain_artifact(&mut reg, "Bauble");
    let white_equip = {
        let nm = reg.interner_mut().intern("White Blade");
        reg.register(CardDefinition::new(
            nm,
            Characteristics {
                name: nm,
                mana_cost: Some(ManaCost::parse("{W}").unwrap()),
                colors: ColorSet::white(),
                types: TypeLine::ARTIFACT.into(),
                ..Default::default()
            },
        ))
    };

    // 1. All 5 4ED Wards stay attached to enchanted creature and grant their color protection.
    for (ward_card, expected_color) in [
        (white_ward, Color::White),
        (blue_ward, Color::Blue),
        (black_ward, Color::Black),
        (red_ward, Color::Red),
        (green_ward, Color::Green),
    ] {
        let mut s = setup_main_phase(0);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_card);
        let (s, ward_id) = cast_aura_onto(s, &reg, 0, ward_card, bear, None);
        assert_ne!(ward_id, 0, "Ward ({expected_color:?}) must stay attached on SBA");
        assert!(
            s.has_keyword(bear, &KeywordAbility::Protection(ProtectionQuality::Color(expected_color))),
            "Ward must grant protection from {expected_color:?}"
        );
    }

    // 2. White Ward keeps ITSELF attached while shedding ANOTHER white Aura (Pacifism).
    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_card);
    let pac_id = put_card(&mut s, &reg, 1, Zone::Battlefield, pacifism);
    s.objects.get_mut(pac_id).unwrap().attached_to = Some(bear);
    s.objects.get_mut(bear).unwrap().attachments.push(pac_id);
    let (s, ww_id) = cast_aura_onto(s, &reg, 0, white_ward, bear, None);
    assert_ne!(ww_id, 0, "White Ward stays attached");
    assert!(
        s.objects.get(pac_id).is_none_or(|o| !o.zone.is_battlefield()),
        "Pacifism falls off when White Ward grants protection from white"
    );

    // 3. Independent unexempted protection (Etched Champion's Metalcraft) still detaches White Ward.
    let mut s = setup_main_phase(0);
    let ec = put_card(&mut s, &reg, 0, Zone::Battlefield, etched_champ);
    let _a1 = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
    let (mut s, ww_id) = cast_aura_onto(s, &reg, 0, white_ward, ec, None);
    assert_ne!(ww_id, 0, "White Ward stays attached while Metalcraft is off");
    let _a2 = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
    assert!(s.has_keyword(ec, &KeywordAbility::Protection(ProtectionQuality::AnyColor)));
    apply_state_based_actions(&mut s);
    assert!(
        s.objects.get(ww_id).is_none_or(|o| !o.zone.is_battlefield()),
        "White Ward falls off when Etched Champion's own Metalcraft protection turns on"
    );

    // 4. Spectra Ward ("doesn't remove Auras"): keeps Spectra Ward AND Pacifism, detaches colored Equipment.
    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_card);
    let pac_id = put_card(&mut s, &reg, 1, Zone::Battlefield, pacifism);
    s.objects.get_mut(pac_id).unwrap().attached_to = Some(bear);
    s.objects.get_mut(bear).unwrap().attachments.push(pac_id);
    let eq_id = put_card(&mut s, &reg, 0, Zone::Battlefield, white_equip);
    s.objects.get_mut(eq_id).unwrap().attached_to = Some(bear);
    s.objects.get_mut(bear).unwrap().attachments.push(eq_id);
    let (s, sw_id) = cast_aura_onto(s, &reg, 0, spectra_ward, bear, None);
    assert_ne!(sw_id, 0, "Spectra Ward stays attached");
    assert_eq!(s.objects.get(pac_id).unwrap().attached_to, Some(bear), "Spectra Ward does not remove Auras");
    assert_eq!(s.objects.get(eq_id).unwrap().attached_to, None, "Spectra Ward detaches colored Equipment");

    // 5. Cho-Manno's Blessing, Ward of Lights, Floating Shield (choose White): self stays, other white Aura sheds.
    for aura_card in [cho_manno, ward_of_lights, floating_shield] {
        let mut s = setup_main_phase(0);
        let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_card);
        let pac_id = put_card(&mut s, &reg, 1, Zone::Battlefield, pacifism);
        s.objects.get_mut(pac_id).unwrap().attached_to = Some(bear);
        s.objects.get_mut(bear).unwrap().attachments.push(pac_id);
        let (s, aura_id) = cast_aura_onto(s, &reg, 0, aura_card, bear, Some(Color::White));
        assert_ne!(aura_id, 0, "choose-color self-exempt Aura stays attached when choosing White");
        assert!(
            s.objects.get(pac_id).is_none_or(|o| !o.zone.is_battlefield()),
            "other white Aura falls off under SourceAura exemption"
        );
    }

    // 6. Benevolent Blessing (choose White): keeps self + pre-attached owned Aura/Equipment,
    //    sheds opponent's pre-attached Aura, and sheds newly-attached or stolen owned Equipment.
    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_card);
    let own_pac = put_card(&mut s, &reg, 0, Zone::Battlefield, pacifism);
    let opp_pac = put_card(&mut s, &reg, 1, Zone::Battlefield, pacifism);
    let own_eq = put_card(&mut s, &reg, 0, Zone::Battlefield, white_equip);
    for id in [own_pac, opp_pac, own_eq] {
        s.objects.get_mut(id).unwrap().attached_to = Some(bear);
        s.objects.get_mut(bear).unwrap().attachments.push(id);
    }
    let (mut s, bb_id) = cast_aura_onto(s, &reg, 0, benevolent, bear, Some(Color::White));
    assert_ne!(bb_id, 0, "Benevolent Blessing stays attached");
    assert_eq!(s.objects.get(own_pac).unwrap().attached_to, Some(bear), "pre-attached owned Aura stays");
    assert_eq!(s.objects.get(own_eq).unwrap().attached_to, Some(bear), "pre-attached owned Equipment stays");
    assert!(
        s.objects.get(opp_pac).is_none_or(|o| !o.zone.is_battlefield()),
        "opponent's pre-attached white Aura falls off"
    );
    // Newly attached Equipment after Benevolent Blessing resolved is NOT exempt.
    let late_eq = put_card(&mut s, &reg, 0, Zone::Battlefield, white_equip);
    s.objects.get_mut(late_eq).unwrap().attached_to = Some(bear);
    s.objects.get_mut(bear).unwrap().attachments.push(late_eq);
    apply_state_based_actions(&mut s);
    assert_eq!(s.objects.get(late_eq).unwrap().attached_to, None, "newly attached white Equipment detaches");
    // If opponent gains control of the pre-attached Equipment, it loses exemption and detaches.
    s.objects.get_mut(own_eq).unwrap().controller = 1;
    apply_state_based_actions(&mut s);
    assert_eq!(s.objects.get(own_eq).unwrap().attached_to, None, "stolen pre-attached Equipment detaches");
}

#[test]
fn remand_on_copied_spell_ceases_to_exist_and_adventure_returns_whole_card() {
    let mut reg = CardRegistry::new();
    let remand = arcana_cards::j25::remand::register(&mut reg);
    let giant = arcana_cards::eld::bonecrusher_giant::register(&mut reg);
    let forest = register_plain_land(&mut reg, "Forest");

    let instant_nm = reg.interner_mut().intern("Test Gain");
    let gain_instant = reg.register(
        CardDefinition::new(
            instant_nm,
            Characteristics {
                name: instant_nm,
                mana_cost: Some(ManaCost::parse("{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_spell_ability(SpellAbilityDef {
            text: "Gain 1 life.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 1 }],
        }),
    );

    // 1. Remand targeting a COPIED spell: copy ceases to exist (zero cards returned to hand/GY),
    //    P1 still draws 1, and the original spell stays on stack and resolves normally.
    let mut s = setup_main_phase(0);
    let orig_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), gain_instant);
    let remand_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), remand);
    put_card(&mut s, &reg, 1, Zone::Library(1), forest);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    add_mana(&mut s, 1, ManaColor::Blue, 2);

    let cast_orig = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == orig_hand))
        .unwrap();
    let (mut s, _) = engine::step(s, cast_orig, &reg);
    let orig_stack = s.top_of_stack().unwrap().id;
    Effect::CopySpell { target: orig_stack }.execute(&mut s);
    let copy_stack = s.top_of_stack().unwrap().id;
    assert_ne!(copy_stack, orig_stack);

    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    let cast_remand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == remand_hand && targets.targets == vec![TargetChoice::Object(copy_stack)]))
        .expect("P1 can Remand the spell copy");
    let (s, _) = engine::step(s, cast_remand, &reg);
    let s = pass_both(s, &reg);

    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "Remanded spell copy must cease to exist, not enter hand");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0, "Remanded spell copy must not enter graveyard");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "Remand caster still draws a card");
    assert!(s.find_stack_entry(orig_stack).is_some(), "original spell stays on stack");
    let s = pass_both(s, &reg);
    assert_eq!(s.player(0).life, 21, "original spell resolved normally");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 1, "only original card entered graveyard");

    // 2. Resolving a non-permanent spell copy ceases to exist (never pollutes graveyard).
    let mut s = setup_main_phase(0);
    let orig_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), gain_instant);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let cast_orig = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == orig_hand))
        .unwrap();
    let (mut s, _) = engine::step(s, cast_orig, &reg);
    let orig_stack = s.top_of_stack().unwrap().id;
    Effect::CopySpell { target: orig_stack }.execute(&mut s);
    let s = pass_both(s, &reg); // copy resolves
    let s = pass_both(s, &reg); // original resolves
    assert_eq!(s.player(0).life, 22, "both copy and original resolved");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 1, "resolved copy ceased to exist");

    // 3. Bouncing (move_object_to_zone) or exiling (ExileSpell) a copy leaves zero cards behind.
    let mut s = setup_main_phase(0);
    let orig_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), gain_instant);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let cast_orig = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == orig_hand))
        .unwrap();
    let (mut s, _) = engine::step(s, cast_orig, &reg);
    let orig_stack = s.top_of_stack().unwrap().id;
    Effect::CopySpell { target: orig_stack }.execute(&mut s);
    let copy1 = s.top_of_stack().unwrap().id;
    assert_eq!(s.move_object_to_zone(copy1, Zone::Hand(0), MoveCause::SpellResolution), None);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "bounced copy ceased to exist");
    Effect::CopySpell { target: orig_stack }.execute(&mut s);
    let copy2 = s.top_of_stack().unwrap().id;
    Effect::ExileSpell { target: copy2, link_to: None }.execute(&mut s);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 0, "exiled copy ceased to exist");

    // 4. Remand on an Adventure spell (Stomp): returns to hand as the whole creature card.
    let mut s = setup_main_phase(0);
    let giant_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), giant);
    let remand_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), remand);
    put_card(&mut s, &reg, 1, Zone::Library(1), forest);
    add_mana(&mut s, 0, ManaColor::Red, 2);
    add_mana(&mut s, 1, ManaColor::Blue, 2);
    let cast_stomp = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, cast_modifier: CastModifier::Adventure, .. }
            if *object_id == giant_hand))
        .expect("Stomp castable as Adventure");
    let (s, _) = engine::step(s, cast_stomp, &reg);
    let stomp_stack = s.top_of_stack().unwrap().id;
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    let cast_remand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == remand_hand && targets.targets == vec![TargetChoice::Object(stomp_stack)]))
        .unwrap();
    let (s, _) = engine::step(s, cast_remand, &reg);
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 0, "Remanded Adventure does not go to exile");
    let returned = s.objects.objects_in_zone(Zone::Hand(0)).next().expect("Giant returned to hand");
    assert!(returned.characteristics.types.is_creature(), "restored to creature characteristics");
    assert!(!returned.adventure_exile_pending, "no adventure_exile_pending flag in hand");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 1, "P1 drew a card");
}

#[test]
fn annihilator_six_allows_full_choice_at_nine_and_twelve_permanents_and_seat1_gy_trigger() {
    let mut reg = CardRegistry::new();
    let emrakul = arcana_cards::s2x2::emrakul_the_aeons_torn::register(&mut reg);
    let land = register_plain_land(&mut reg, "Plains");

    // 1. Annihilator 6 with 9 and 12 permanents: defender gets sequential 1-at-a-time choices,
    //    can sacrifice the 6 NEWEST permanents (highest ids), and all 6 leave simultaneously
    //    on the final pick.
    for total_perms in [9usize, 12usize] {
        let mut s = setup_main_phase(0);
        s.turn.phase = Phase::Combat;
        s.turn.step = Step::BeginCombat;
        let em_atk = put_card(&mut s, &reg, 0, Zone::Battlefield, emrakul);
        s.objects.get_mut(em_atk).unwrap().status.summoning_sick = false;
        let mut p1_perms = Vec::new();
        for _ in 0..total_perms {
            p1_perms.push(put_card(&mut s, &reg, 1, Zone::Battlefield, land));
        }
        let s = pass_both(s, &reg);
        let atk = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::DeclareAttackers { attackers }
                if attackers.len() == 1 && attackers[0].attacker == em_atk))
            .unwrap();
        let (s, _) = engine::step(s, atk, &reg);
        let mut s = pass_both(s, &reg);

        // Choose the 6 NEWEST permanents one at a time.
        let to_sac: Vec<ObjectId> = p1_perms[total_perms - 6..].to_vec();
        let expected_kept: Vec<ObjectId> = p1_perms[..total_perms - 6].to_vec();
        for (step_idx, &pick_id) in to_sac.iter().enumerate() {
            let expected_options = total_perms - step_idx;
            let legal = legal_actions(&s, &reg);
            let pick_options: Vec<_> = legal
                .iter()
                .filter(|a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked }, ..
                } if picked.len() == 1))
                .collect();
            assert_eq!(
                pick_options.len(),
                expected_options,
                "total={total_perms} step={step_idx}: every remaining permanent must be selectable"
            );
            let prompt = view_state(&s, &reg, 1, &legal).prompt;
            assert_eq!(
                prompt.as_deref(),
                Some(format!("Choose a permanent to sacrifice ({} remaining)", 6 - step_idx).as_str()),
                "decision prompt should report remaining count"
            );
            // Before the final pick, all permanents are still on the battlefield (simultaneous sac).
            assert_eq!(
                s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 1).count(),
                total_perms,
                "permanents must not leave until all 6 are chosen"
            );
            let act = legal
                .into_iter()
                .find(|a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked }, ..
                } if picked == &vec![pick_id]))
                .expect("defender can choose newest permanent");
            let (ns, _) = engine::step(s, act, &reg);
            s = ns;
        }
        assert!(s.pending_choice.is_none(), "choice sequence complete after 6 picks");
        let remaining: Vec<ObjectId> = s
            .objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.controller == 1)
            .map(|o| o.id)
            .collect();
        assert_eq!(remaining.len(), total_perms - 6);
        for kept in expected_kept {
            assert!(remaining.contains(&kept), "oldest permanent {kept} must remain on battlefield");
        }
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 6);
    }

    // 2. Emrakul graveyard trigger for seat 1 (player 1) shuffles P1's GY into P1's library
    //    without touching P0 or re-triggering.
    let mut s = setup_main_phase(1);
    let em_p1 = put_card(&mut s, &reg, 1, Zone::Hand(1), emrakul);
    let _p1_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), land);
    let _p0_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), land);
    let _ = s.discard_object(1, em_p1, MoveCause::SpellResolution);
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    assert_eq!(s.stack_size(), 1, "seat 1 Emrakul graveyard trigger queued");
    let s = pass_both(s, &reg);
    assert!(s.stack_is_empty(), "shuffle does not re-trigger Emrakul");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 0, "P1 graveyard shuffled into library");
    assert_eq!(s.player(1).library_top_to_bottom.len(), 2, "P1 library holds both cards");
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 1, "P0 graveyard untouched");
}
