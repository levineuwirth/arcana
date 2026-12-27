// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 6 (PR #56 cast-history wave),
//! proving post-resolution `turn_casts` persistence across empty stacks:
//! - Radagast of Rhosgobel (discounts + flashes ONLY the 1st creature spell even after stack empties)
//! - High Noon, Deafening Silence, Ethersworn Canonist (cast limits hold after spell #1 resolves;
//!   creature/artifact carve-outs remain castable)
//! - Aligned Heart + Monk of the Open Hand (Flurry triggers on 2nd spell only; Monk token carries
//!   native `KeywordAbility::Prowess`, pinning the Wave 6 audit fix)
//! - Thunder Salvo + Dualcaster Mage (original deals 2 + prior spells; copy counts original as other)
//! - Uthros Psionicist (discounts ONLY the 2nd spell) & Traxos, Academy Guardian (noncreature discount)
//! - Reverberating Summons (2+ spells -> 3/3 Monk creature with Haste in combat) & Doctor Strange
//!   (`activation_condition` gates `{T}: Draw` until after a noncreature spell resolves)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, TypeLine,
};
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

fn register_creature(
    reg: &mut CardRegistry,
    name: &str,
    cost: &str,
    colors: ColorSet,
    types: TypeLine,
    p: i32,
    t: i32,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors,
        types,
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_ping_instant(reg: &mut CardRegistry, name: &str, cost: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
            text: "You gain 1 life.".into(),
            target_requirements: vec![],
            modal: None,
            effect: |_, e, _| {
                vec![Effect::GainLife {
                    player: e.controller,
                    amount: 1,
                }]
            },
        }),
    )
}

#[test]
fn radagast_discounts_and_flashes_only_first_creature_after_stack_empties() {
    let mut reg = CardRegistry::new();
    let rad_cid = arcana_cards::hob::radagast_of_rhosgobel::register(&mut reg);
    let elk_cid = register_creature(
        &mut reg,
        "Test Elk",
        "{2}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        3,
        3,
    );

    // On opponent's turn (P1 active, P0 has priority in Main): P0 can cast 1st creature
    // with flash AND {2} discount (for just {G}), it resolves & stack empties, and P0
    // CANNOT cast a 2nd creature with flash or discount on the same turn.
    let mut s = setup_main_phase(1);
    put_card(&mut s, &reg, 0, Zone::Battlefield, rad_cid);
    let elk1 = put_card(&mut s, &reg, 0, Zone::Hand(0), elk_cid);
    let elk2 = put_card(&mut s, &reg, 0, Zone::Hand(0), elk_cid);
    let (mut s, _) = engine::step(s, Action::PassPriority, &reg); // P1 passes to P0
    add_mana(&mut s, 0, ManaColor::Green, 4);

    let cast1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elk1))
        .expect("1st creature spell must get flash + {2} discount");
    let (s, _) = engine::step(s, cast1, &reg);
    let s = pass_both(s, &reg); // resolves elk1, stack empties, LKI released
    assert!(s.stack_is_empty());
    assert_eq!(s.player(0).mana_pool.total(), 3, "elk1 must cost only {{G}}");

    let (s, _) = engine::step(s, Action::PassPriority, &reg); // P1 passes to P0 again
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elk2)),
        "2nd creature spell must NOT have flash on opponent's turn after 1st resolved"
    );

    // Same check on P0's own main phase for the {2} discount alone: with only {G},
    // elk1 casts for {G} and resolves, then with {G} remaining elk2 cannot be cast.
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, rad_cid);
    let elk1 = put_card(&mut s, &reg, 0, Zone::Hand(0), elk_cid);
    let elk2 = put_card(&mut s, &reg, 0, Zone::Hand(0), elk_cid);
    add_mana(&mut s, 0, ManaColor::Green, 2);

    let cast1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elk1))
        .expect("1st creature spell casts for {G}");
    let (s, _) = engine::step(s, cast1, &reg);
    let s = pass_both(s, &reg);
    assert!(s.stack_is_empty());
    assert_eq!(s.player(0).mana_pool.total(), 1);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elk2)),
        "2nd creature spell must NOT get {{2}} discount after 1st resolved"
    );
}

#[test]
fn high_noon_deafening_silence_and_ethersworn_canonist_enforce_limits_after_stack_empties() {
    let mut reg = CardRegistry::new();
    let hn_cid = arcana_cards::otj::high_noon::register(&mut reg);
    let ds_cid = arcana_cards::eld::deafening_silence::register(&mut reg);
    let ec_cid = arcana_cards::s2xm::ethersworn_canonist::register(&mut reg);
    let balm_cid = register_ping_instant(&mut reg, "Balm", "{W}");
    let bear_cid = register_creature(
        &mut reg,
        "Plain Bear",
        "{1}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        2,
        2,
    );
    let myr_cid = register_creature(
        &mut reg,
        "Test Myr",
        "{1}",
        ColorSet::colorless(),
        TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        1,
        1,
    );

    // 1. High Noon: after 1 spell resolves, 2nd spell blocked; sacrificing deals 5 to P1.
    let mut s = setup_main_phase(0);
    let hn = put_card(&mut s, &reg, 0, Zone::Battlefield, hn_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    let cast1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1))
        .unwrap();
    let (s, _) = engine::step(s, cast1, &reg);
    let mut s = pass_both(s, &reg);
    assert!(s.stack_is_empty());
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b2)),
        "High Noon must block 2nd spell after 1st resolved"
    );
    add_mana(&mut s, 0, ManaColor::Red, 5);
    let act = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::ActivateAbility { source, targets, .. }
                    if *source == hn
                        && matches!(
                            targets.targets.first(),
                            Some(
                                TargetChoice::Player(1)
                                    | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))
                            )
                        )
            )
        })
        .expect("activate High Noon targeting P1");
    let (s, _) = engine::step(s, act, &reg);
    let s = pass_both(s, &reg);
    assert_eq!(s.player(1).life, 15);

    // 2. Deafening Silence: blocks 2nd noncreature, allows creature!
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, ds_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let bear = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);
    add_mana(&mut s, 0, ManaColor::Green, 2);
    let cast1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1))
        .unwrap();
    let (s, _) = engine::step(s, cast1, &reg);
    let s = pass_both(s, &reg);
    let acts = legal_actions(&s, &reg);
    assert!(
        !acts
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b2)),
        "Deafening Silence must block 2nd noncreature spell"
    );
    assert!(
        acts.iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bear)),
        "Deafening Silence must still allow creature spells"
    );

    // 3. Ethersworn Canonist: blocks 2nd nonartifact, allows artifact creature!
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, ec_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let myr = put_card(&mut s, &reg, 0, Zone::Hand(0), myr_cid);
    add_mana(&mut s, 0, ManaColor::White, 3);
    let cast1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1))
        .unwrap();
    let (s, _) = engine::step(s, cast1, &reg);
    let s = pass_both(s, &reg);
    let acts = legal_actions(&s, &reg);
    assert!(
        !acts
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b2)),
        "Ethersworn Canonist must block 2nd nonartifact spell"
    );
    assert!(
        acts.iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == myr)),
        "Ethersworn Canonist must still allow artifact spells"
    );
}

#[test]
fn flurry_triggers_on_second_spell_only_and_aligned_heart_mints_native_prowess_monk() {
    let mut reg = CardRegistry::new();
    let ah_cid = arcana_cards::tdc::aligned_heart::register(&mut reg);
    let monk_cid = arcana_cards::afr::monk_of_the_open_hand::register(&mut reg);
    let balm_cid = register_ping_instant(&mut reg, "Balm", "{W}");

    let mut s = setup_main_phase(0);
    let ah = put_card(&mut s, &reg, 0, Zone::Battlefield, ah_cid);
    let monk = put_card(&mut s, &reg, 0, Zone::Battlefield, monk_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b3 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    add_mana(&mut s, 0, ManaColor::White, 3);

    // Spell 1: neither Flurry triggers.
    let c1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1))
        .unwrap();
    let (s, _) = engine::step(s, c1, &reg);
    assert_eq!(s.stack_size(), 1, "spell 1 must not trigger Flurry");
    let s = pass_both(s, &reg);
    assert!(s.stack_is_empty());

    // Spell 2: both Aligned Heart and Monk of the Open Hand trigger!
    let c2 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b2))
        .unwrap();
    let (s, _) = engine::step(s, c2, &reg);
    let first = Catchup::new(false).missing(&s).expect("asked for the order of the two");
    let (s, _) = engine::step(s, first, &reg);
    assert_eq!(s.stack_size(), 3, "spell 2 must push both Flurry triggers");
    let s = pass_both(s, &reg);
    let s = pass_both(s, &reg);
    let s = pass_both(s, &reg);
    assert!(s.stack_is_empty());

    let rally = CounterKind::Named(reg.interner().lookup("rally").unwrap());
    assert_eq!(s.objects.get(ah).unwrap().count_counters(rally), 1);
    assert_eq!(
        s.objects
            .get(monk)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        1
    );
    let token = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token && o.controller == 0)
        .expect("Aligned Heart must create a 1/1 Monk token");
    assert!(
        s.has_keyword(token.id, &KeywordAbility::Prowess),
        "Monk token must carry native KeywordAbility::Prowess"
    );

    // Spell 3: neither Flurry triggers again, and Monk token gets +1/+1 from Prowess!
    let tok_id = token.id;
    let c3 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b3))
        .unwrap();
    let (s, _) = engine::step(s, c3, &reg);
    // The spell and the token's prowess trigger, which uses the stack (A1.5dv).
    assert_eq!(s.stack_size(), 2, "spell 3 must NOT trigger Flurry again");
    assert_eq!(s.computed_power(tok_id), Some(1), "not pumped while the trigger waits");
    let s = pass_both(s, &reg);
    assert_eq!(s.stack_size(), 1, "the prowess trigger resolved above the spell");
    assert_eq!(s.computed_power(tok_id), Some(2), "Monk token prowess pumped on noncreature cast");
}

#[test]
fn thunder_salvo_and_copy_count_other_spells_after_stack_empties() {
    let mut reg = CardRegistry::new();
    let salvo_cid = arcana_cards::otj::thunder_salvo::register(&mut reg);
    let dcm_cid = arcana_cards::c21::dualcaster_mage::register(&mut reg);
    let balm_cid = register_ping_instant(&mut reg, "Balm", "{W}");
    let wall_cid = register_creature(
        &mut reg,
        "Big Wall",
        "{3}{W}",
        ColorSet::white(),
        TypeLine::CREATURE.into(),
        0,
        10,
    );

    let mut s = setup_main_phase(0);
    let wall = put_card(&mut s, &reg, 1, Zone::Battlefield, wall_cid);
    let balm = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let salvo = put_card(&mut s, &reg, 0, Zone::Hand(0), salvo_cid);
    let dcm = put_card(&mut s, &reg, 0, Zone::Hand(0), dcm_cid);
    add_mana(&mut s, 0, ManaColor::White, 1);
    add_mana(&mut s, 0, ManaColor::Red, 5);

    // Cast Balm and let it resolve (stack empties; P0 cast 1 spell).
    let cast_balm = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == balm))
        .unwrap();
    let (s, _) = engine::step(s, cast_balm, &reg);
    let s = pass_both(s, &reg);
    assert!(s.stack_is_empty());

    // Cast Thunder Salvo targeting Big Wall, then flash in Dualcaster Mage to copy it!
    // Total spells cast by P0 at resolution: Balm + Thunder Salvo + Dualcaster Mage = 3.
    // Copy (is_spell_copy=true) deals 2 + 3 = 5; original (subtracting self) deals 2 + 2 = 4 -> total 9!
    let cast_salvo = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == salvo && targets.targets == vec![TargetChoice::Object(wall)]
            )
        })
        .expect("cast Thunder Salvo");
    let (s, _) = engine::step(s, cast_salvo, &reg);
    let cast_dcm = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == dcm))
        .expect("cast Dualcaster Mage");
    let (s, _) = engine::step(s, cast_dcm, &reg);
    let s = pass_both(s, &reg); // Dualcaster Mage resolves -> ETB chooses target (Thunder Salvo)
    let pick_salvo = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice { .. }))
        .expect("target Thunder Salvo with Dualcaster Mage ETB");
    let (s, _) = engine::step(s, pick_salvo, &reg);
    let s = pass_both(s, &reg); // ETB resolves -> creates copy -> prompts new targets for copy
    let retarget_copy = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(wall)]
            )
        })
        .expect("choose Big Wall for Thunder Salvo copy");
    let (s, _) = engine::step(s, retarget_copy, &reg);
    let s = pass_both(s, &reg); // copy resolves (2 + 3 = 5 damage)
    assert_eq!(s.objects.get(wall).unwrap().damage_marked, 5);
    let s = pass_both(s, &reg); // original resolves (2 + 2 = 4 damage -> total 9)
    assert_eq!(s.objects.get(wall).unwrap().damage_marked, 9);
}

#[test]
fn uthros_psionicist_and_traxos_academy_guardian_cost_reductions() {
    let mut reg = CardRegistry::new();
    let uthros_cid = arcana_cards::eoe::uthros_psionicist::register(&mut reg);
    let traxos_cid = arcana_cards::fra::traxos_academy_guardian::register(&mut reg);
    let balm_cid = register_ping_instant(&mut reg, "Balm", "{W}");
    let bear_cid = register_creature(
        &mut reg,
        "Three-Drop",
        "{2}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        3,
        3,
    );

    // Uthros Psionicist: 1st spell costs full, 2nd spell gets -{2}, 3rd spell costs full.
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, uthros_cid);
    let balm = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), bear_cid);
    add_mana(&mut s, 0, ManaColor::White, 1);
    add_mana(&mut s, 0, ManaColor::Green, 1);

    // 1st spell: only {W}{G} in pool, so {2}{G} Three-Drop must NOT be castable.
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1)),
        "1st spell must NOT be discounted by Uthros Psionicist"
    );

    let c_balm = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == balm))
        .unwrap();
    let (s, _) = engine::step(s, c_balm, &reg);
    let s = pass_both(s, &reg); // 1 spell cast, {G} left
    assert_eq!(s.player(0).mana_pool.total(), 1);

    // 2nd spell: {2}{G} discounted to {G}, castable with the single {G} left.
    let c_b1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b1))
        .expect("2nd spell must cost only {G} under Uthros Psionicist");
    let (s, _) = engine::step(s, c_b1, &reg);
    let mut s = pass_both(s, &reg); // 2 spells cast, 0 mana left
    assert_eq!(s.player(0).mana_pool.total(), 0);

    // 3rd spell: even with {G}{G} in pool, {2}{G} must NOT be discounted.
    add_mana(&mut s, 0, ManaColor::Green, 2);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b2)),
        "3rd spell must NOT be discounted by Uthros Psionicist"
    );

    // Traxos, Academy Guardian ({3}{U}): uncastable with {1}{U} before noncreature, castable after!
    let mut s = setup_main_phase(0);
    let balm = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let traxos = put_card(&mut s, &reg, 0, Zone::Hand(0), traxos_cid);
    add_mana(&mut s, 0, ManaColor::White, 1);
    add_mana(&mut s, 0, ManaColor::Blue, 2);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == traxos)),
        "Traxos must cost {{3}}{{U}} before a noncreature spell is cast"
    );
    let c_balm = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == balm))
        .unwrap();
    let (s, _) = engine::step(s, c_balm, &reg);
    let s = pass_both(s, &reg); // stack empties; {U}{U} remains
    assert!(
        legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == traxos)),
        "Traxos must cost {{1}}{{U}} after a noncreature spell resolved this turn"
    );
}

#[test]
fn reverberating_summons_animates_and_doctor_strange_requires_noncreature_cast() {
    let mut reg = CardRegistry::new();
    let rs_cid = arcana_cards::tdm::reverberating_summons::register(&mut reg);
    let ds_cid = arcana_cards::slc::doctor_strange_master_of_magic::register(&mut reg);
    let balm_cid = register_ping_instant(&mut reg, "Balm", "{W}");
    let filler_cid = register_creature(
        &mut reg,
        "Filler",
        "{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        1,
        1,
    );

    let mut s = setup_main_phase(0);
    let rs = put_card(&mut s, &reg, 0, Zone::Battlefield, rs_cid);
    let ds = put_card(&mut s, &reg, 0, Zone::Battlefield, ds_cid);
    s.objects.get_mut(ds).unwrap().status.summoning_sick = false;
    put_card(&mut s, &reg, 0, Zone::Library(0), filler_cid);
    let b1 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    let b2 = put_card(&mut s, &reg, 0, Zone::Hand(0), balm_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);

    // Before casting any noncreature spell, Doctor Strange cannot activate {T}: Draw.
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ds)),
        "Doctor Strange must not activate before a noncreature spell is cast"
    );

    // Cast two Balms (both resolve, stack empties).
    for b in [b1, b2] {
        let c = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == b))
            .unwrap();
        let (ns, _) = engine::step(s, c, &reg);
        // Doctor Strange's prowess trigger resolves first, then the Balm.
        s = pass_both(pass_both(ns, &reg), &reg);
    }
    assert!(s.stack_is_empty());

    // Now Doctor Strange CAN activate {T}: Draw a card!
    let act_ds = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ds))
        .expect("Doctor Strange must be activatable after noncreature spell resolved");
    let (s, _) = engine::step(s, act_ds, &reg);
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), 1);

    // Advance to BeginCombat -> Reverberating Summons triggers and animates to a 3/3 Monk with Haste!
    let s = pass_both(s, &reg);
    assert_eq!(s.turn.step, Step::BeginCombat);
    assert_eq!(s.stack_size(), 1, "Reverberating Summons trigger must fire");
    let s = pass_both(s, &reg);
    let view = s.characteristics_view(rs).expect("animated Reverberating Summons");
    assert!(view.types.is_creature());
    assert!(view.types.is_enchantment());
    assert_eq!(view.power, Some(PtValue::Fixed(3)));
    assert_eq!(view.toughness, Some(PtValue::Fixed(3)));
    assert!(s.has_keyword(rs, &KeywordAbility::Haste));
}
