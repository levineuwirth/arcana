// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end behavioral tests for the trickier Wave 3 staples:
//! - Mystic Sanctuary (3+ other Islands, Changeling non-match, untapped ETB top-of-library)
//! - The Great Henge (greatest-power cost reduction, mana+life ability, nontoken ETB trigger)
//! - Noxious Revival (Phyrexian {G/P} 2-life payment + opponent graveyard top-of-library)
//! - Trail of Crumbs (ETB Food + sacrifice-Food optional {1} dig for permanent)
//! - Desert lands (Changeling excluded from "Sacrifice a Desert") + Favored Hoplite Heroic prevention
//! - Elvish Champion (other-Elf lord + Forestwalk) + Past in Flames (Flashback grant)
//! - Past in Flames on modal spells (every flashback cast names its modes and targets)

use arcana_core::actions::{Action, CastModifier, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

fn setup_main_phase(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 77);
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

fn register_basic_land(reg: &mut CardRegistry, name: &str, subtype: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let sub = reg.interner_mut().intern(subtype);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(sub);
    let chars = Characteristics {
        name: nm,
        colors: ColorSet::colorless(),
        types: TypeLine::LAND.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_changeling(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Test Changeling");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{1}{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Changeling],
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_creature(reg: &mut CardRegistry, name: &str, cost: &str, p: i32, t: i32, sub: Option<&str>) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let mut subtypes = SubtypeSet::default();
    if let Some(s) = sub {
        subtypes.0.insert(reg.interner_mut().intern(s));
    }
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_cantrip(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Test Cantrip");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{R}").unwrap()),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
            text: "Gain 1 life.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 1 }],
        }),
    )
}

#[test]
fn mystic_sanctuary_ignores_changelings_and_returns_instant_when_untapped() {
    let mut reg = CardRegistry::new();
    let sanctuary = arcana_cards::soc::mystic_sanctuary::register(&mut reg);
    let island = register_basic_land(&mut reg, "Island", "Island");
    let changeling = register_changeling(&mut reg);
    let cantrip = register_cantrip(&mut reg);

    // Case 1: 2 Islands + 1 Changeling -> must enter TAPPED (Changeling is not an Island land).
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, island);
    put_card(&mut s, &reg, 0, Zone::Battlefield, island);
    put_card(&mut s, &reg, 0, Zone::Battlefield, changeling);
    put_card(&mut s, &reg, 0, Zone::Graveyard(0), cantrip);
    let ms_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), sanctuary);

    let play = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == ms_hand))
        .unwrap();
    let (s, _) = engine::step(s, play, &reg);
    let ms_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == sanctuary)
        .expect("Mystic Sanctuary on battlefield");
    assert!(ms_bf.is_tapped(), "2 Islands + Changeling must enter tapped");
    assert!(s.stack_is_empty(), "tapped entry must not trigger ETB");

    // Case 2: 3 Islands -> enters UNTAPPED and puts graveyard instant on top of library.
    let mut s = setup_main_phase(0);
    for _ in 0..3 {
        put_card(&mut s, &reg, 0, Zone::Battlefield, island);
    }
    let gy_spell = put_card(&mut s, &reg, 0, Zone::Graveyard(0), cantrip);
    let existing_top = put_card(&mut s, &reg, 0, Zone::Library(0), island);
    let ms_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), sanctuary);

    let play = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == ms_hand))
        .unwrap();
    let (mut s, _) = engine::step(s, play, &reg);
    let ms_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == sanctuary)
        .unwrap();
    assert!(!ms_bf.is_tapped(), "3 other Islands -> enters untapped");
    // Choose the graveyard instant as target for the ETB trigger.
    let pc = s.pending_choice.as_ref().expect("ETB target choice").clone();
    let mut sel = TargetSelection::new();
    sel.targets.push(TargetChoice::Object(gy_spell));
    let (ns, _) = engine::step(
        s,
        Action::SubmitResolutionChoice {
            id: pc.id,
            response: ChoiceResponse::ChooseTargets { selection: sel },
        },
        &reg,
    );
    s = pass_both(ns, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0, "instant left graveyard");
    assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
    assert_ne!(s.player(0).library_top_to_bottom[0], existing_top, "instant placed on top");
}

#[test]
fn the_great_henge_reduces_cost_adds_mana_and_life_and_triggers_only_on_nontoken() {
    let mut reg = CardRegistry::new();
    let henge = arcana_cards::cmm::the_great_henge::register(&mut reg);
    let garden = arcana_cards::c18::khalni_garden::register(&mut reg);
    let beast = register_creature(&mut reg, "Big Beast", "{4}{G}", 5, 5, None);
    let bear = register_creature(&mut reg, "Small Bear", "{1}{G}", 2, 2, None);
    let island = register_basic_land(&mut reg, "Island", "Island");

    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, beast);
    let henge_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), henge);
    let bear_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    put_card(&mut s, &reg, 0, Zone::Library(0), island);
    put_card(&mut s, &reg, 0, Zone::Library(0), island);
    // 5 power reduces {7}{G}{G} -> {2}{G}{G} (4 green mana suffices!).
    add_mana(&mut s, 0, ManaColor::Green, 4);

    let cast_henge = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == henge_hand))
        .expect("Great Henge castable for {2}{G}{G} with 5-power creature");
    let (s, _) = engine::step(s, cast_henge, &reg);
    let s = pass_both(s, &reg);
    let henge_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == henge)
        .unwrap()
        .id;

    // Tap Great Henge: mana ability adds {G}{G} and gains 2 life immediately.
    let tap_henge = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == henge_bf))
        .expect("Great Henge mana ability activatable");
    let (s, _) = engine::step(s, tap_henge, &reg);
    assert_eq!(s.player(0).life, 22, "Great Henge mana ability gained 2 life");
    assert_eq!(s.player(0).mana_pool.total(), 2, "Great Henge added {{G}}{{G}}");

    // Cast nontoken bear with that {G}{G} -> triggers +1/+1 counter and draw 1!
    let cast_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bear_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast_bear, &reg);
    let s = pass_both(s, &reg); // bear resolves -> triggers Great Henge
    assert_eq!(s.stack_size(), 1, "nontoken creature ETB triggered Great Henge");
    let s = pass_both(s, &reg); // trigger resolves
    let bear_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == bear)
        .unwrap();
    assert_eq!(bear_bf.count_counters(CounterKind::PlusOnePlusOne), 1);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "drew 1 card");

    // A creature token enters (Khalni Garden's Plant): no trigger.
    let mut s = s;
    let garden_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), garden);
    let play = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == garden_hand))
        .unwrap();
    let (s, _) = engine::step(s, play, &reg);
    let s = pass_both(s, &reg); // Khalni Garden's trigger resolves
    let plant = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token)
        .expect("Plant token entered");
    assert!(s.stack_is_empty(), "a token entering must not trigger The Great Henge");
    assert_eq!(plant.count_counters(CounterKind::PlusOnePlusOne), 0);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "no extra card drawn");
}

#[test]
fn noxious_revival_pays_two_life_and_tops_opponent_graveyard_card() {
    let mut reg = CardRegistry::new();
    let revival = arcana_cards::nph::noxious_revival::register(&mut reg);
    let island = register_basic_land(&mut reg, "Island", "Island");

    let mut s = setup_main_phase(0);
    let nr_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), revival);
    let opp_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), island);
    let opp_top = put_card(&mut s, &reg, 1, Zone::Library(1), island);
    // Zero mana floating — must be castable via Phyrexian 2-life payment!
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == nr_hand && targets.targets == vec![TargetChoice::Object(opp_gy)]))
        .expect("Noxious Revival castable for 2 life with 0 mana");
    let (s, _) = engine::step(s, cast, &reg);
    assert_eq!(s.player(0).life, 18, "Phyrexian {{G/P}} paid 2 life");
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Graveyard(1)), 0);
    assert_eq!(s.player(1).library_top_to_bottom.len(), 2);
    assert_ne!(s.player(1).library_top_to_bottom[0], opp_top);
}

#[test]
fn desert_sacrifice_excludes_changelings_and_hoplite_heroic_prevents_damage() {
    let mut reg = CardRegistry::new();
    let dunes = arcana_cards::otc::shefet_dunes::register(&mut reg);
    let hoplite = arcana_cards::j25::favored_hoplite::register(&mut reg);
    let defiant = arcana_cards::j25::defiant_strike::register(&mut reg);
    let changeling = register_changeling(&mut reg);
    let island = register_basic_land(&mut reg, "Island", "Island");

    let mut s = setup_main_phase(0);
    let dunes_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, dunes);
    let ch_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling);
    add_mana(&mut s, 0, ManaColor::White, 4);
    // Changeling must NOT be offered as a sacrifice_other Desert payment on Shefet Dunes.
    let acts = legal_actions(&s, &reg);
    let sac_changeling = acts.iter().any(|a| match a {
        Action::ActivateAbility { source, additional_costs, .. } if *source == dunes_bf => {
            additional_costs.iter().any(|c| matches!(
                c,
                arcana_core::actions::AdditionalCostPayment::Sacrifice(id)
                    if *id == ch_bf
            ))
        }
        _ => false,
    });
    assert!(!sac_changeling, "Changeling creature must not satisfy Sacrifice a Desert");

    // Favored Hoplite + Defiant Strike: Heroic adds +1/+1 counter and prevents all damage this turn.
    let mut s = setup_main_phase(0);
    let hop_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, hoplite);
    let ds_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), defiant);
    put_card(&mut s, &reg, 0, Zone::Library(0), island);
    add_mana(&mut s, 0, ManaColor::White, 1);

    let cast_ds = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == ds_hand && targets.targets == vec![TargetChoice::Object(hop_bf)]))
        .expect("Defiant Strike targets Favored Hoplite");
    let (s, _) = engine::step(s, cast_ds, &reg);
    assert_eq!(s.stack_size(), 2, "Defiant Strike + Heroic trigger on stack");
    let s = pass_both(s, &reg); // Heroic resolves
    let mut s = pass_both(s, &reg); // Defiant Strike resolves
    assert_eq!(s.objects.get(hop_bf).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
    assert_eq!(s.computed_power(hop_bf), Some(3), "1 base + 1 counter + 1 Defiant Strike = 3");
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1, "Defiant Strike drew 1");
    // Damage to Favored Hoplite is prevented this turn.
    s.deal_damage(NULL_OBJECT_ID, DamageTarget::Object(hop_bf), 5, false);
    assert_eq!(s.objects.get(hop_bf).unwrap().damage_marked, 0, "Heroic prevented all damage this turn");
}

#[test]
fn elvish_champion_forestwalk_and_past_in_flames_flashback() {
    let mut reg = CardRegistry::new();
    let champ = arcana_cards::s10e::elvish_champion::register(&mut reg);
    let elf = register_creature(&mut reg, "Test Elf", "{G}", 1, 1, Some("Elf"));
    let blocker = register_creature(&mut reg, "Blocker", "{1}{G}", 3, 3, None);
    let forest = register_basic_land(&mut reg, "Forest", "Forest");
    let pif = arcana_cards::mm3::past_in_flames::register(&mut reg);
    let defiant = arcana_cards::j25::defiant_strike::register(&mut reg);

    // Elvish Champion pumps other Elves (+1/+1) and grants Forestwalk (enforced in combat).
    for has_forest in [false, true] {
        let mut s = setup_main_phase(0);
        s.turn.phase = Phase::Combat;
        s.turn.step = Step::BeginCombat;
        let ec = put_card(&mut s, &reg, 0, Zone::Battlefield, champ);
        let other_elf = put_card(&mut s, &reg, 0, Zone::Battlefield, elf);
        s.objects.get_mut(other_elf).unwrap().status.summoning_sick = false;
        let blk = put_card(&mut s, &reg, 1, Zone::Battlefield, blocker);
        if has_forest {
            put_card(&mut s, &reg, 1, Zone::Battlefield, forest);
        }
        assert_eq!(s.computed_power(ec), Some(2), "Elvish Champion does not buff itself");
        assert_eq!(s.computed_power(other_elf), Some(2), "other Elf gets +1/+1");
        let s = pass_both(s, &reg); // into DeclareAttackers
        let atk = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::DeclareAttackers { attackers }
                if attackers.len() == 1 && attackers[0].attacker == other_elf))
            .expect("other Elf can attack");
        let (s, _) = engine::step(s, atk, &reg);
        let mut s = pass_both(s, &reg); // into DeclareBlockers
        if s.priority_player() == 0 {
            let (ns, _) = engine::step(s, Action::PassPriority, &reg);
            s = ns;
        }
        assert_eq!(s.turn.step, Step::DeclareBlockers);
        let acts = legal_actions(&s, &reg);
        let can_block = acts.iter().any(|a| matches!(
            a,
            Action::DeclareBlockers { blockers } if blockers.iter().any(|b| b.blocker == blk)
        ));
        assert_eq!(
            can_block,
            !has_forest,
            "has_forest={has_forest}: Forestwalk must forbid blocking iff defender controls a Forest; acts={acts:?}"
        );
    }

    // Past in Flames grants Flashback to instant in graveyard until end of turn.
    let mut s = setup_main_phase(0);
    let pif_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), pif);
    let gy_ds = put_card(&mut s, &reg, 0, Zone::Graveyard(0), defiant);
    let elf_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, elf);
    put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    add_mana(&mut s, 0, ManaColor::Red, 4);
    add_mana(&mut s, 0, ManaColor::White, 1);
    let cast_pif = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == pif_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast_pif, &reg);
    let s = pass_both(s, &reg);
    let fb_cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, cast_modifier: CastModifier::Flashback, targets, .. }
            if *object_id == gy_ds && targets.targets == vec![TargetChoice::Object(elf_bf)]))
        .expect("Defiant Strike in graveyard gained Flashback from Past in Flames");
    let (s, _) = engine::step(s, fb_cast, &reg);
    let s = pass_both(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Exile), 1, "flashed-back Defiant Strike exiled on resolution");
}

#[test]
fn trail_of_crumbs_makes_food_and_digs_when_food_is_sacrificed() {
    let mut reg = CardRegistry::new();
    let trail = arcana_cards::j25::trail_of_crumbs::register(&mut reg);
    let bear = register_creature(&mut reg, "Small Bear", "{1}{G}", 2, 2, None);
    let cantrip = register_cantrip(&mut reg);

    let mut s = setup_main_phase(0);
    let trail_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), trail);
    let top = put_card(&mut s, &reg, 0, Zone::Library(0), cantrip);
    let second = put_card(&mut s, &reg, 0, Zone::Library(0), bear);
    add_mana(&mut s, 0, ManaColor::Green, 2);
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == trail_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // Trail resolves
    let mut s = pass_both(s, &reg); // enters trigger makes the Food
    let food = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.is_token)
        .expect("Food token")
        .id;

    // {2} for the Food, {1} for the Trail.
    add_mana(&mut s, 0, ManaColor::Green, 3);
    let eat = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == food))
        .expect("Food activatable");
    let (s, _) = engine::step(s, eat, &reg);
    assert_eq!(s.stack_size(), 2, "sacrificing the Food triggered Trail of Crumbs");
    let s = pass_both(s, &reg);
    let pay = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::OptionalCost { pay: true }, .. }))
        .expect("may pay {1}");
    let (s, _) = engine::step(s, pay, &reg);
    let picks: Vec<_> = legal_actions(&s, &reg)
        .into_iter()
        .filter_map(|a| match a {
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::PickCards { ref picked }, ..
            } if !picked.is_empty() => Some((picked.clone(), a)),
            _ => None,
        })
        .collect();
    assert_eq!(picks.len(), 1, "only the permanent card may be taken");
    assert_eq!(picks[0].0, vec![second]);
    let (s, _) = engine::step(s, picks[0].1.clone(), &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
    assert_eq!(s.player(0).library_top_to_bottom.len(), 1, "the instant stays in the library");
    assert!(s.objects.get(top).is_some());
    let s = pass_both(s, &reg);
    assert_eq!(s.player(0).life, 23, "the Food's own ability still resolves");
}

#[test]
fn past_in_flames_flashback_chooses_modes_and_targets() {
    let mut reg = CardRegistry::new();
    let pif = arcana_cards::mm3::past_in_flames::register(&mut reg);
    let clarion = arcana_cards::grn::deafening_clarion::register(&mut reg);
    let charm = arcana_cards::tsr::piracy_charm::register(&mut reg);
    let beast = register_creature(&mut reg, "Big Beast", "{4}{G}", 5, 5, None);

    let mut s = setup_main_phase(0);
    let pif_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), pif);
    let clarion_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), clarion);
    let charm_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), charm);
    let target = put_card(&mut s, &reg, 1, Zone::Battlefield, beast);
    add_mana(&mut s, 0, ManaColor::Red, 4);
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == pif_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let mut s = pass_both(s, &reg);
    add_mana(&mut s, 0, ManaColor::Red, 2);
    add_mana(&mut s, 0, ManaColor::White, 1);
    add_mana(&mut s, 0, ManaColor::Blue, 1);

    let casts_of = |id: ObjectId| -> Vec<(Vec<usize>, TargetSelection, Action)> {
        legal_actions(&s, &reg)
            .into_iter()
            .filter_map(|a| match a {
                Action::CastSpell { object_id, ref modes, ref targets, .. } if object_id == id => {
                    assert_eq!(modes.len(), 1, "a modal cast names its modes");
                    Some((modes[0].mode_indices.clone(), targets.clone(), a))
                }
                _ => None,
            })
            .collect()
    };

    // Choose one or both, no targets.
    let clarion_casts = casts_of(clarion_gy);
    for want in [vec![0], vec![1], vec![0, 1]] {
        assert!(clarion_casts.iter().any(|(m, ..)| *m == want), "Clarion modes {want:?}");
    }
    // Choose one; each mode brings its own target, and every offer is accepted.
    let charm_casts = casts_of(charm_gy);
    for mode in 0..3 {
        assert!(charm_casts.iter().any(|(m, ..)| *m == vec![mode]), "Charm mode {mode}");
    }
    for (modes, targets, act) in clarion_casts.iter().chain(&charm_casts) {
        let (after, _) = engine::step(s.clone(), act.clone(), &reg);
        assert_eq!(after.stack_size(), 1, "offered cast {modes:?} {targets:?} was rejected");
    }

    let pump = charm_casts
        .iter()
        .find(|(m, t, _)| *m == vec![1] && t.targets == vec![TargetChoice::Object(target)])
        .expect("+2/-1 on the opposing creature");
    let (after, _) = engine::step(s.clone(), pump.2.clone(), &reg);
    let after = pass_both(after, &reg);
    assert_eq!(after.computed_power(target), Some(7));
    assert_eq!(after.objects.count_in_zone(Zone::Exile), 1, "flashed-back Charm is exiled");
}
