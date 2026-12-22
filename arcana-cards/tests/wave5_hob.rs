// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for The Hobbit (`hob`) Wave 5 cards,
//! pinning the 4 audit fixes, the single `behavioral_allowlist` FP, and the
//! trickiest set mechanics:
//! - Little Bear (untaps tapped non-Bear without counter; untaps tapped Bear + adds +1/+1 counter — confirms allowlist FP)
//! - Stone by Sunlight (Mode 0 uses layer-aware `computed_power >= 4`, seeing anthem/pump buffs)
//! - Nasty Little Rabbit (Ferocious intervening-if re-checked on resolution per CR 603.4 / A1.5ea guard)
//! - The Lord of the Eagles (spell cost reduction sums layer-aware power of flying creatures you control)
//! - Along the Crooked Way (ETB raise dead -> leave-graveyard Amass Goblins 1; CR 603.10a LKI look-back on simultaneous sweep)
//! - Bard the Bowman (exact 2nd-draw trigger fires once during a multi-card draw batch)
//! - Moment of Glory, Plunder the Trollshaws, Tidings of War (a copy of a flashbacked spell was not cast, CR 707.10)
//! - Beorn's Hospitality (the granted power and toughness apply in layer 7b, not 7a, CR 604.3a)
//! - Hobbit Hole (Halflingcycling from hand) & Tidings of War (hand Amass 1 vs Flashback graveyard Amass 3)

use arcana_core::actions::{Action, CastModifier, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine,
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
    subtypes_names: &[&str],
    p: i32,
    t: i32,
    keywords: Vec<KeywordAbility>,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let mut subtypes = SubtypeSet::default();
    for st in subtypes_names {
        let sym = reg.interner_mut().intern(st);
        subtypes.0.insert(sym);
    }
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors,
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        keywords,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

#[test]
fn little_bear_untaps_non_bear_and_pumps_bear() {
    let mut reg = CardRegistry::new();
    let little_bear_cid = arcana_cards::hob::little_bear::register(&mut reg);
    let bear_cid = arcana_cards::hob::ordinary_bear::register(&mut reg);
    let elf_cid = register_creature(
        &mut reg,
        "Test Elf",
        "{G}",
        ColorSet::green(),
        &["Elf"],
        2,
        2,
        vec![],
    );

    // Case 1: Tapped non-Bear — untaps, NO +1/+1 counter.
    let mut s = setup_main_phase(0);
    let elf = put_card(&mut s, &reg, 0, Zone::Battlefield, elf_cid);
    s.objects.get_mut(elf).unwrap().status.tapped = true;
    let lb = put_card(&mut s, &reg, 0, Zone::Hand(0), little_bear_cid);
    add_mana(&mut s, 0, ManaColor::Green, 3);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lb))
        .expect("cast Little Bear");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // resolves Little Bear -> ETB trigger chooses target
    let choose = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(elf)]
            )
        })
        .expect("choose Test Elf for Little Bear ETB");
    let (s, _) = engine::step(s, choose, &reg);
    let s = pass_both(s, &reg); // resolve ETB trigger
    assert!(!s.objects.get(elf).unwrap().is_tapped(), "Elf must untap");
    assert_eq!(
        s.objects
            .get(elf)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        0,
        "non-Bear must not receive a +1/+1 counter"
    );

    // Case 2: Tapped Bear — untaps AND receives a +1/+1 counter.
    let mut s = setup_main_phase(0);
    let bear = put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    s.objects.get_mut(bear).unwrap().status.tapped = true;
    let lb = put_card(&mut s, &reg, 0, Zone::Hand(0), little_bear_cid);
    add_mana(&mut s, 0, ManaColor::Green, 3);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lb))
        .expect("cast Little Bear");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);
    let choose = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(bear)]
            )
        })
        .expect("choose Ordinary Bear for Little Bear ETB");
    let (s, _) = engine::step(s, choose, &reg);
    let s = pass_both(s, &reg);
    assert!(!s.objects.get(bear).unwrap().is_tapped(), "Bear must untap");
    assert_eq!(
        s.objects
            .get(bear)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        1,
        "Bear must receive a +1/+1 counter"
    );
}

#[test]
fn stone_by_sunlight_layer_aware_power_four_filter() {
    let mut reg = CardRegistry::new();
    let sbs_cid = arcana_cards::hob::stone_by_sunlight::register(&mut reg);
    let small_cid = register_creature(
        &mut reg,
        "Small 2/2",
        "{1}{W}",
        ColorSet::white(),
        &["Soldier"],
        2,
        2,
        vec![],
    );
    // +2/+2 static anthem for player 1 so opponent's 2/2 becomes 4/4 in Layer 7c.
    let anthem_nm = reg.interner_mut().intern("Big Anthem");
    let anthem_cid = reg.register(
        CardDefinition::new(
            anthem_nm,
            Characteristics {
                name: anthem_nm,
                mana_cost: Some(ManaCost::parse("{2}{W}").unwrap()),
                colors: ColorSet::white(),
                types: TypeLine::ENCHANTMENT.into(),
                ..Default::default()
            },
        )
        .with_static(vec![ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            2,
            2,
            Duration::WhileSourceOnBattlefield,
        )]),
    );

    let mut s = setup_main_phase(0);
    let own_small = put_card(&mut s, &reg, 0, Zone::Battlefield, small_cid);
    let opp_pumped = put_card(&mut s, &reg, 1, Zone::Battlefield, small_cid);
    let _opp_anthem = put_card(&mut s, &reg, 1, Zone::Battlefield, anthem_cid);
    assert_eq!(s.computed_power(own_small), Some(2));
    assert_eq!(s.computed_power(opp_pumped), Some(4));

    let sbs = put_card(&mut s, &reg, 0, Zone::Hand(0), sbs_cid);
    add_mana(&mut s, 0, ManaColor::White, 2);

    let actions = legal_actions(&s, &reg);
    let mode0_on_pumped = actions.iter().find(|a| {
        matches!(
            a,
            Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == sbs
                    && modes.first().is_some_and(|m| m.mode_indices == vec![0])
                    && targets.targets == vec![TargetChoice::Object(opp_pumped)]
        )
    });
    let mode0_on_small = actions.iter().find(|a| {
        matches!(
            a,
            Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == sbs
                    && modes.first().is_some_and(|m| m.mode_indices == vec![0])
                    && targets.targets == vec![TargetChoice::Object(own_small)]
        )
    });
    assert!(
        mode0_on_pumped.is_some(),
        "Mode 0 must legally target a 2/2 pumped to 4/4 via Layer 7c"
    );
    assert!(
        mode0_on_small.is_none(),
        "Mode 0 must NOT legally target an unpumped 2/2"
    );

    let (s, _) = engine::step(s, mode0_on_pumped.unwrap().clone(), &reg);
    let s = pass_both(s, &reg);
    assert!(
        s.objects.get(opp_pumped).is_none(),
        "pumped 4/4 creature must be destroyed"
    );
}

#[test]
fn nasty_little_rabbit_rechecks_ferocious_on_resolution() {
    let mut reg = CardRegistry::new();
    let rabbit_cid = arcana_cards::hob::nasty_little_rabbit::register(&mut reg);
    let big_cid = register_creature(
        &mut reg,
        "Big 4/4",
        "{3}{G}",
        ColorSet::green(),
        &["Beast"],
        4,
        4,
        vec![],
    );
    let kill_nm = reg.interner_mut().intern("Instant Kill");
    let kill_cid = reg.register(
        CardDefinition::new(
            kill_nm,
            Characteristics {
                name: kill_nm,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_spell_ability(SpellAbilityDef {
            text: "Destroy target creature.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: |_, e, _| {
                if let Some(TargetChoice::Object(id)) = e.targets.targets.first() {
                    vec![Effect::DestroyPermanent { target: *id }]
                } else {
                    Vec::new()
                }
            },
        }),
    );

    // Case A: 4/4 stays on battlefield -> Rabbit gets +1/+1 counter.
    let mut s = setup_main_phase(0);
    let rabbit = put_card(&mut s, &reg, 0, Zone::Battlefield, rabbit_cid);
    let _big = put_card(&mut s, &reg, 0, Zone::Battlefield, big_cid);
    let s = pass_both(s, &reg); // PreCombatMain -> BeginCombat, trigger pushed
    assert_eq!(s.turn.step, Step::BeginCombat);
    assert_eq!(s.stack_size(), 1, "Ferocious trigger must be on stack");
    let s = pass_both(s, &reg); // resolve trigger
    assert_eq!(
        s.objects
            .get(rabbit)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        1
    );

    // Case B: Opponent kills the 4/4 in response -> trigger resolves with no counter (CR 603.4).
    let mut s = setup_main_phase(0);
    let rabbit = put_card(&mut s, &reg, 0, Zone::Battlefield, rabbit_cid);
    let big = put_card(&mut s, &reg, 0, Zone::Battlefield, big_cid);
    let kill = put_card(&mut s, &reg, 1, Zone::Hand(1), kill_cid);

    let s = pass_both(s, &reg); // PreCombatMain -> BeginCombat, Rabbit trigger on stack
    assert_eq!(s.stack_size(), 1);
    let (mut s, _) = engine::step(s, Action::PassPriority, &reg); // P0 passes to P1
    add_mana(&mut s, 1, ManaColor::Black, 1);
    let cast_kill = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == kill && targets.targets == vec![TargetChoice::Object(big)]
            )
        })
        .expect("P1 casts Instant Kill on Big 4/4");
    let (s, _) = engine::step(s, cast_kill, &reg);
    let s = pass_both(s, &reg); // Instant Kill resolves, destroying Big 4/4
    assert!(s.objects.get(big).is_none());
    let s = pass_both(s, &reg); // Rabbit trigger resolves -> Ferocious now false!
    assert_eq!(
        s.objects
            .get(rabbit)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        0,
        "Nasty Little Rabbit must NOT get a counter when Ferocious becomes false before resolution"
    );
}

#[test]
fn the_lord_of_the_eagles_cost_reduction_from_flying_power() {
    let mut reg = CardRegistry::new();
    let lord_cid = arcana_cards::hob::the_lord_of_the_eagles::register(&mut reg);
    let flyer_cid = register_creature(
        &mut reg,
        "Sky Bird",
        "{2}{U}",
        ColorSet::blue(),
        &["Bird"],
        4,
        4,
        vec![KeywordAbility::Flying],
    );
    let ground_cid = register_creature(
        &mut reg,
        "Ground Beast",
        "{5}{G}",
        ColorSet::green(),
        &["Beast"],
        7,
        7,
        vec![],
    );

    // With only a ground 7/7 and {U}{U} in pool, cannot cast {7}{U}{U}.
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, ground_cid);
    let lord = put_card(&mut s, &reg, 0, Zone::Hand(0), lord_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 2);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lord)),
        "non-flying power must not reduce The Lord of the Eagles"
    );

    // With two 4/4 flyers (total flying power = 8 >= 7) and {U}{U} in pool, cast is legal!
    put_card(&mut s, &reg, 0, Zone::Battlefield, flyer_cid);
    put_card(&mut s, &reg, 0, Zone::Battlefield, flyer_cid);
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lord))
        .expect("two 4/4 flyers must reduce {7}{U}{U} to {U}{U}");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);
    assert!(
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .any(|o| o.card_id == lord_cid),
        "The Lord of the Eagles must resolve onto the battlefield"
    );
}

#[test]
fn along_the_crooked_way_lki_leave_graveyard_and_amass() {
    let mut reg = CardRegistry::new();
    let way_cid = arcana_cards::hob::along_the_crooked_way::register(&mut reg);
    let bear_cid = arcana_cards::hob::ordinary_bear::register(&mut reg);
    let sweep_nm = reg.interner_mut().intern("Dual Exile");
    let sweep_cid = reg.register(
        CardDefinition::new(
            sweep_nm,
            Characteristics {
                name: sweep_nm,
                mana_cost: Some(ManaCost::parse("{W}").unwrap()),
                colors: ColorSet::white(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_spell_ability(SpellAbilityDef {
            text: "Exile target enchantment and target creature card from a graveyard.".into(),
            target_requirements: vec![
                TargetRequirement {
                    filter: TargetFilter::Permanent(
                        ObjectFilter::permanent().with_types(TypeLine::ENCHANTMENT.into()),
                    ),
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
                TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::creature(),
                    },
                    count: TargetCount::Exactly(1),
                    controller: None,
                },
            ],
            modal: None,
            effect: |_, e, _| {
                let mut out = Vec::new();
                for t in &e.targets.targets {
                    if let TargetChoice::Object(id) = t {
                        out.push(Effect::ExilePermanent { target: *id });
                    }
                }
                out
            },
        }),
    );

    // Part 1: Cast Along the Crooked Way -> ETB returns creature from GY -> leave-GY trigger Amasses Goblins 1.
    let mut s = setup_main_phase(0);
    let gy_bear = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
    let way = put_card(&mut s, &reg, 0, Zone::Hand(0), way_cid);
    add_mana(&mut s, 0, ManaColor::Black, 3);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == way))
        .expect("cast Along the Crooked Way");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // resolves enchantment -> ETB target choice
    let pick = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(gy_bear)]
            )
        })
        .expect("target graveyard Bear");
    let (s, _) = engine::step(s, pick, &reg);
    let s = pass_both(s, &reg); // ETB resolves -> Bear returns to hand -> Amass trigger pushed
    assert_eq!(s.stack_size(), 1, "leave-GY Amass trigger must fire");
    let s = pass_both(s, &reg); // Amass resolves -> 1/1 Goblin Army token created
    let army_sym = reg.interner().lookup("Army").unwrap();
    let armies: Vec<_> = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.characteristics.subtypes.contains(army_sym))
        .collect();
    assert_eq!(armies.len(), 1);
    assert_eq!(
        armies[0].count_counters(CounterKind::PlusOnePlusOne),
        1,
        "Amass Goblins 1 must create a 1/1 Army"
    );

    // Part 2: Simultaneous sweep exiles Along the Crooked Way AND another GY creature -> CR 603.10a LKI trigger STILL fires!
    let mut s = s;
    let way_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == way_cid)
        .unwrap()
        .id;
    let gy_bear2 = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear_cid);
    let sweep = put_card(&mut s, &reg, 0, Zone::Hand(0), sweep_cid);
    add_mana(&mut s, 0, ManaColor::White, 1);

    let cast_sweep = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == sweep
                        && targets.targets
                            == vec![TargetChoice::Object(way_bf), TargetChoice::Object(gy_bear2)]
            )
        })
        .expect("cast Dual Exile on Way and GY Bear");
    let (s, _) = engine::step(s, cast_sweep, &reg);
    let s = pass_both(s, &reg); // Dual Exile resolves: both Way and GY bear leave simultaneously
    assert!(s.objects.get(way_bf).is_none());
    assert_eq!(
        s.stack_size(),
        1,
        "CR 603.10a look-back must still fire leave-GY trigger when Along the Crooked Way leaves simultaneously"
    );
    let s = pass_both(s, &reg); // Amass Goblins 1 grows Army to 2/2
    let army = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.characteristics.subtypes.contains(army_sym))
        .expect("Army still on battlefield");
    assert_eq!(army.count_counters(CounterKind::PlusOnePlusOne), 2);
}

#[test]
fn bard_the_bowman_second_draw_in_multi_card_batch() {
    let mut reg = CardRegistry::new();
    let bard_cid = arcana_cards::hob::bard_the_bowman::register(&mut reg);
    let filler_cid = arcana_cards::hob::ordinary_bear::register(&mut reg);
    let draw3_nm = reg.interner_mut().intern("Draw Three");
    let draw3_cid = reg.register(
        CardDefinition::new(
            draw3_nm,
            Characteristics {
                name: draw3_nm,
                mana_cost: Some(ManaCost::parse("{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_spell_ability(SpellAbilityDef {
            text: "Draw three cards.".into(),
            target_requirements: vec![],
            modal: None,
            effect: |_, e, _| {
                vec![Effect::DrawCards {
                    player: e.controller,
                    count: 3,
                }]
            },
        }),
    );

    let mut s = setup_main_phase(0);
    let bard = put_card(&mut s, &reg, 0, Zone::Battlefield, bard_cid);
    for _ in 0..5 {
        put_card(&mut s, &reg, 0, Zone::Library(0), filler_cid);
    }
    let draw3 = put_card(&mut s, &reg, 0, Zone::Hand(0), draw3_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 1);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == draw3))
        .expect("cast Draw Three");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // resolves Draw Three -> Bard triggers ONCE on 2nd draw -> target choice
    let pick = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(bard)]
            )
        })
        .expect("Bard 2nd-draw trigger must fire and prompt for target");
    let (s, _) = engine::step(s, pick, &reg);
    assert_eq!(
        s.stack_size(),
        1,
        "Bard must trigger exactly ONCE during a 3-card draw batch"
    );
    let s = pass_both(s, &reg);
    assert_eq!(
        s.objects
            .get(bard)
            .unwrap()
            .count_counters(CounterKind::PlusOnePlusOne),
        1
    );
}

#[test]
fn hobbit_hole_halflingcycling_and_tidings_of_war_flashback() {
    let mut reg = CardRegistry::new();
    let hole_cid = arcana_cards::hob::hobbit_hole::register(&mut reg);
    let tidings_cid = arcana_cards::hob::tidings_of_war::register(&mut reg);
    let halfling_cid = register_creature(
        &mut reg,
        "Test Halfling",
        "{1}{G}",
        ColorSet::green(),
        &["Halfling", "Citizen"],
        2,
        2,
        vec![],
    );
    let filler_cid = arcana_cards::hob::ordinary_bear::register(&mut reg);

    // Part 1: Hobbit Hole Halflingcycling {4} from hand fetches Test Halfling.
    let mut s = setup_main_phase(0);
    let hole = put_card(&mut s, &reg, 0, Zone::Hand(0), hole_cid);
    let hl_lib = put_card(&mut s, &reg, 0, Zone::Library(0), halfling_cid);
    put_card(&mut s, &reg, 0, Zone::Library(0), filler_cid);
    add_mana(&mut s, 0, ManaColor::Colorless, 4);

    let cycle = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == hole))
        .expect("Halflingcycling {4} must be legal from hand");
    let (s, _) = engine::step(s, cycle, &reg);
    let s = pass_both(s, &reg); // resolves TutorToHand -> PickCards choice
    let pick_hl = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if *picked == vec![hl_lib]
            )
        })
        .expect("must offer Test Halfling from library");
    let (s, _) = engine::step(s, pick_hl, &reg);
    assert!(
        s.objects
            .objects_in_zone(Zone::Hand(0))
            .any(|o| o.card_id == halfling_cid),
        "Test Halfling must be in hand after Halflingcycling"
    );

    // Part 2: Tidings of War from hand Amasses 1; from graveyard via Flashback Amasses 3.
    let mut s = setup_main_phase(0);
    let tidings = put_card(&mut s, &reg, 0, Zone::Hand(0), tidings_cid);
    add_mana(&mut s, 0, ManaColor::Red, 1);

    let cast_hand = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == tidings))
        .expect("cast Tidings of War from hand");
    let (s, _) = engine::step(s, cast_hand, &reg);
    let mut s = pass_both(s, &reg); // resolves hand cast -> Amass 1 + put in graveyard
    let army_sym = reg.interner().lookup("Army").unwrap();
    let army = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.characteristics.subtypes.contains(army_sym))
        .expect("Goblin Army created from hand cast");
    assert_eq!(army.count_counters(CounterKind::PlusOnePlusOne), 1);

    // Now Flashback Tidings of War from graveyard for {3}{R} -> Amass 3 -> Army has 4 counters!
    let tidings_gy = s
        .objects
        .objects_in_zone(Zone::Graveyard(0))
        .find(|o| o.card_id == tidings_cid)
        .expect("Tidings of War in graveyard")
        .id;
    add_mana(&mut s, 0, ManaColor::Red, 4);
    let cast_fb = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell {
                    object_id,
                    cast_modifier: CastModifier::Flashback,
                    ..
                } if *object_id == tidings_gy
            )
        })
        .expect("cast Tidings of War via Flashback");
    let (s, _) = engine::step(s, cast_fb, &reg);
    let s = pass_both(s, &reg);
    let army = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.characteristics.subtypes.contains(army_sym))
        .expect("Goblin Army still on battlefield");
    assert_eq!(
        army.count_counters(CounterKind::PlusOnePlusOne),
        4,
        "Flashback Tidings of War must Amass Goblins 3 (1 + 3 = 4 counters)"
    );
}

#[test]
fn the_lord_of_the_eagles_counts_computed_power() {
    let mut reg = CardRegistry::new();
    let lord_cid = arcana_cards::hob::the_lord_of_the_eagles::register(&mut reg);
    let flyer_cid = register_creature(
        &mut reg,
        "Sky Bird",
        "{2}{U}",
        ColorSet::blue(),
        &["Bird"],
        4,
        4,
        vec![KeywordAbility::Flying],
    );

    let mut s = setup_main_phase(0);
    let flyer = put_card(&mut s, &reg, 0, Zone::Battlefield, flyer_cid);
    let lord = put_card(&mut s, &reg, 0, Zone::Hand(0), lord_cid);
    add_mana(&mut s, 0, ManaColor::Blue, 2);
    let castable = |s: &GameState| {
        legal_actions(s, &reg)
            .iter()
            .any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == lord))
    };
    assert!(!castable(&s), "4 flying power must leave {{3}}{{U}}{{U}}");

    // Three +1/+1 counters make the printed 4/4 a 7/7: the reduction is {7}.
    Effect::AddCounters {
        target: flyer,
        kind: CounterKind::PlusOnePlusOne,
        count: 3,
    }
    .execute(&mut s);
    assert_eq!(s.computed_power(flyer), Some(7));
    assert!(castable(&s), "the reduction must read computed, not printed, power");
}

/// Cast `name` with flashback, copy it with Dualcaster Mage, and resolve the
/// copy, leaving the original on the stack.
fn resolve_copy_of_flashbacked(
    s: GameState,
    reg: &CardRegistry,
    spell: ObjectId,
    mage: ObjectId,
) -> GameState {
    let cast = legal_actions(&s, reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, cast_modifier: CastModifier::Flashback, .. }
                    if *object_id == spell
            )
        })
        .expect("cast with flashback");
    let (s, _) = engine::step(s, cast, reg);
    let original = s.stack.last().unwrap().id;
    let cast_mage = legal_actions(&s, reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mage))
        .expect("cast Dualcaster Mage in response");
    let (s, _) = engine::step(s, cast_mage, reg);
    let s = pass_both(s, reg); // Mage resolves -> ETB trigger chooses the spell
    let pick = legal_actions(&s, reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(original)]
            )
        })
        .expect("target the flashbacked spell");
    let (s, _) = engine::step(s, pick, reg);
    let mut s = pass_both(s, reg); // trigger resolves -> copy above the original
    if s.pending_choice.is_some() {
        // The copy has a target: take the first offer.
        let retarget = legal_actions(&s, reg)
            .into_iter()
            .find(|a| matches!(a, Action::SubmitResolutionChoice { .. }))
            .expect("choose targets for the copy");
        s = engine::step(s, retarget, reg).0;
    }
    assert_eq!(s.stack_size(), 2, "the copy and the original");
    let s = pass_both(s, reg); // the copy resolves
    assert_eq!(s.stack_size(), 1, "the original waits");
    s
}

#[test]
fn a_copy_of_a_flashbacked_spell_was_not_cast_from_a_graveyard() {
    let mut reg = CardRegistry::new();
    let mage_cid = arcana_cards::c21::dualcaster_mage::register(&mut reg);
    let moment_cid = arcana_cards::hob::moment_of_glory::register(&mut reg);
    let plunder_cid = arcana_cards::hob::plunder_the_trollshaws::register(&mut reg);
    let tidings_cid = arcana_cards::hob::tidings_of_war::register(&mut reg);
    let bear_cid = arcana_cards::hob::ordinary_bear::register(&mut reg);
    let setup = |spell_cid: CardId, color: ManaColor, mana: usize| {
        let mut s = setup_main_phase(0);
        let spell = put_card(&mut s, &reg, 0, Zone::Graveyard(0), spell_cid);
        let mage = put_card(&mut s, &reg, 0, Zone::Hand(0), mage_cid);
        add_mana(&mut s, 0, color, mana);
        add_mana(&mut s, 0, ManaColor::Red, 3);
        (s, spell, mage)
    };
    let counters = |s: &GameState| -> u32 {
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .map(|o| o.count_counters(CounterKind::PlusOnePlusOne))
            .sum()
    };

    // Plunder the Trollshaws: the copy draws one, the original two.
    let (mut s, spell, mage) = setup(plunder_cid, ManaColor::Blue, 4);
    for _ in 0..5 {
        put_card(&mut s, &reg, 0, Zone::Library(0), bear_cid);
    }
    let s = resolve_copy_of_flashbacked(s, &reg, spell, mage);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "the copy draws one");
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 3, "the original draws two");

    // Tidings of War: the copy amasses 1, the original 3.
    let (s, spell, mage) = setup(tidings_cid, ManaColor::Red, 4);
    let s = resolve_copy_of_flashbacked(s, &reg, spell, mage);
    assert_eq!(counters(&s), 1, "the copy amasses 1");
    let s = pass_both(s, &reg);
    assert_eq!(counters(&s), 4, "the original amasses 3");

    // Moment of Glory: the copy puts one counter, the original one on each of
    // three creatures (two Bears and Dualcaster Mage).
    let (mut s, spell, mage) = setup(moment_cid, ManaColor::White, 5);
    for _ in 0..2 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, bear_cid);
    }
    let s = resolve_copy_of_flashbacked(s, &reg, spell, mage);
    assert_eq!(counters(&s), 1, "the copy puts one counter on its target only");
    let s = pass_both(s, &reg);
    assert_eq!(counters(&s), 4, "the original reaches every creature");
}

#[test]
fn beorns_hospitality_sets_power_and_toughness_by_timestamp() {
    let mut reg = CardRegistry::new();
    let hosp_cid = arcana_cards::hob::beorn_s_hospitality::register(&mut reg);
    let land_cid = arcana_cards::hob::hobbit_hole::register(&mut reg);
    let mut s = setup_main_phase(0);
    let hosp = put_card(&mut s, &reg, 0, Zone::Battlefield, hosp_cid);
    for _ in 0..7 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, land_cid);
    }
    let animate = |mut s: GameState| {
        add_mana(&mut s, 0, ManaColor::Green, 7);
        let act = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == hosp))
            .expect("{5}{G}{G} ability");
        pass_both(engine::step(s, act, &reg).0, &reg)
    };
    let pt = |s: &GameState| (s.computed_power(hosp), s.computed_toughness(hosp));

    let mut s = animate(s);
    assert!(s.is_creature_now(hosp));
    assert_eq!(pt(&s), (Some(7), Some(7)));

    // A later effect sets it to 4/4; activating again is later still.
    Effect::SetBasePT {
        target: hosp,
        power: 4,
        toughness: 4,
        duration: Duration::EndOfTurn,
    }
    .execute(&mut s);
    assert_eq!(pt(&s), (Some(4), Some(4)));
    let s = animate(s);
    assert_eq!(pt(&s), (Some(7), Some(7)), "the later 7b effect must win");
}
