// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What `check_action` refuses, and what it allows that the list lacks
//! (A8.1). An action that is not legal is refused whole, before anything
//! changes: `try_step` says why and `step` panics with the same words.
//!
//! That every action on the list passes is asked by `legal_actions` itself
//! in a build with debug assertions, and by `arcana-ai/tests/listed_is_legal.rs`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;

use arcana_core::actions::{
    Action, AdditionalCostPayment as Paid, CardDestination, CastFace, CastModifier, ChoiceAction, ChoiceContext,
    ChoiceKind, ChoiceResponse, ConvokeAssignment, ConvokePayment, CostReductions, DeclineConsequence,
    ManaAssignment, ManaPaymentPlan, OptionalPaymentKind, WaitingTrigger,
};
use arcana_core::combat::{
    AttackerDeclaration, BlockerDeclaration, DamageAssignment, DefendingEntity, PendingDamagePass,
};
use arcana_core::engine::{instantiate_card_object, new_game, step, try_step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::{check_action, legal_actions};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::priority::SpecialAction;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::ModeChoice;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetCount, TargetRequirement, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static R: OnceLock<CardRegistry> = OnceLock::new();
    R.get_or_init(arcana_cards::build_catalog)
}

/// Player `active`'s main phase; player 0 has priority.
fn table(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        s.player_mut(p).land_plays_remaining = 1;
        for _ in 0..5 {
            let id = put(&mut s, p, Zone::Library(p), "Forest");
            s.put_on_top_of_library(id, p);
        }
    }
    s
}

fn put(s: &mut GameState, p: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(catalog(), id, p, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn mana(s: &mut GameState, color: ManaColor, n: u32) { s.player_mut(0).mana_pool.add_mana(color, n, 0); }

/// The units of the pool at these places, all put down to a symbol that
/// isn't there: the symbols are not looked at.
fn units(at: &[usize]) -> ManaPaymentPlan {
    ManaPaymentPlan {
        assignments: at.iter().map(|&pool_index| ManaAssignment { pool_index, cost_index: 77 }).collect(),
        ..ManaPaymentPlan::empty()
    }
}

fn at_player(p: PlayerId) -> TargetChoice { TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) }
fn at_object(id: ObjectId) -> TargetChoice { TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) }

fn cast(object_id: ObjectId, targets: Vec<TargetChoice>, mana_payment: ManaPaymentPlan) -> Action {
    let clause_lengths = if targets.is_empty() { Vec::new() } else { vec![targets.len() as u32] };
    Action::CastSpell {
        object_id, mana_payment,
        targets: TargetSelection { targets, clause_lengths },
        modes: Vec::new(), additional_costs: Vec::new(), x_value: None,
        cast_modifier: CastModifier::None, cost_reductions: CostReductions::default(),
    }
}

fn activate(source: ObjectId, ability_index: usize, additional_costs: Vec<Paid>) -> Action {
    Action::ActivateAbility {
        source, ability_index, additional_costs,
        targets: TargetSelection::new(), mana_payment: ManaPaymentPlan::empty(),
    }
}

/// `action` is refused for `why`, by `try_step` and by `step`.
#[track_caller]
fn refused(s: &GameState, action: Action, why: &str) {
    let r = catalog();
    match try_step(s, action.clone(), r) {
        Ok(_) => panic!("it was carried out, not refused because {why}: {action:?}"),
        Err(said) => assert_eq!(said.to_string(), why, "{action:?}"),
    }
    let own = s.clone();
    let words = catch_unwind(AssertUnwindSafe(|| step(own, action, r))).err().expect("step panics");
    let words = words.downcast_ref::<String>().expect("with a message");
    assert!(words.starts_with(&format!("illegal action: {why}: ")), "{words}");
}

/// `action` is legal; `listed` says if the list holds it. Returns the game
/// after it.
#[track_caller]
fn legal(s: &GameState, action: Action, listed: bool) -> GameState {
    assert_eq!(legal_actions(s, catalog()).contains(&action), listed, "on the list: {action:?}");
    match try_step(s, action.clone(), catalog()) {
        Ok((after, _)) => after,
        Err(why) => panic!("refused, {why}: {action:?}"),
    }
}

// ----- A window of priority --------------------------------------------------

#[test]
fn a_land_is_played_by_the_active_player_from_hand() {
    let mut s = table(0);
    let land = put(&mut s, 0, Zone::Hand(0), "Forest");
    let bolt = put(&mut s, 0, Zone::Hand(0), "Lightning Bolt");
    let theirs = put(&mut s, 1, Zone::Hand(1), "Forest");
    let buried = put(&mut s, 0, Zone::Graveyard(0), "Forest");
    let play = |object_id| Action::PlayLand { object_id, mdfc_back: false };
    for id in [theirs, buried] { refused(&s, play(id), "it can't be played from there"); }
    refused(&s, play(bolt), "it has no such face as a land");
    refused(&s, Action::PlayLand { object_id: land, mdfc_back: true }, "it has no such face as a land");
    refused(&s, play(999_999), "there is no such card");
    let after = legal(&s, play(land), true);
    let second = put(&mut s, 0, Zone::Hand(0), "Forest");
    s.player_mut(0).land_plays_remaining = 0;
    refused(&s, play(second), "the player can't play a land now");
    assert_eq!(after.player(0).land_plays_remaining, 0);
}

#[test]
fn a_spell_is_cast_from_the_right_place_at_the_right_time_at_legal_targets() {
    let mut s = table(1);
    mana(&mut s, ManaColor::Red, 1);
    let bolt = put(&mut s, 0, Zone::Hand(0), "Lightning Bolt");
    let theirs = put(&mut s, 1, Zone::Hand(1), "Lightning Bolt");
    let elves = put(&mut s, 0, Zone::Hand(0), "Llanowar Elves");
    let land = put(&mut s, 1, Zone::Battlefield, "Forest");
    let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let paid = || units(&[0]);
    refused(&s, cast(theirs, vec![at_player(1)], paid()), "it can't be cast from there this way");
    refused(&s, cast(elves, vec![], paid()), "it can't be cast at this time");
    refused(&s, cast(bolt, vec![], paid()), "it takes another number of targets");
    refused(&s, cast(bolt, vec![at_player(0), at_player(1)], paid()), "it takes another number of targets");
    refused(&s, cast(bolt, vec![at_object(land)], paid()), "a target isn't legal");
    let Action::CastSpell { object_id, targets, mana_payment, .. } = cast(bolt, vec![at_player(1)], paid())
        else { unreachable!() };
    let with = |additional_costs: Vec<Paid>, x_value| Action::CastSpell {
        object_id, targets: targets.clone(), mana_payment: mana_payment.clone(), additional_costs, x_value,
        modes: Vec::new(), cast_modifier: CastModifier::None, cost_reductions: CostReductions::default(),
    };
    refused(&s, with(vec![Paid::Kicker], None), "it has no kicker");
    refused(&s, with(vec![Paid::Sacrifice(giant)], None), "its additional costs aren't what it asks for");
    refused(&s, with(vec![], Some(3)), "it has no such X");
    // The target is legal however the number of its symbol reads.
    let after = legal(&s, cast(bolt, vec![at_object(giant)], paid()), false);
    assert_eq!((after.stack.len(), after.player(0).mana_pool.total()), (1, 0));
}

/// The payment is the total cost, from units of the pool that may be spent
/// on it. Any unit equal to a listed one will do, though the list names only
/// the first (A1.5lu).
#[test]
fn a_payment_is_the_whole_cost_in_mana_that_is_there() {
    let mut s = table(0);
    mana(&mut s, ManaColor::Green, 3);
    mana(&mut s, ManaColor::Red, 1);
    let elves = put(&mut s, 0, Zone::Hand(0), "Llanowar Elves");
    let paying = |at: &[usize]| cast(elves, vec![], units(at));
    refused(&s, paying(&[]), "the payment isn't the total cost");
    refused(&s, paying(&[3]), "the payment isn't the total cost");
    refused(&s, paying(&[0, 1]), "the payment isn't the total cost");
    refused(&s, paying(&[0, 0]), "it spends the same mana twice");
    refused(&s, paying(&[4]), "it spends mana that isn't in the pool");
    for unit in 0..3 {
        let after = legal(&s, paying(&[unit]), false);
        assert_eq!(after.player(0).mana_pool.total(), 3, "unit {unit}");
    }
    assert_eq!(legal_actions(&s, catalog()).iter().filter(|a| matches!(a, Action::CastSpell { .. })).count(), 1);
}

/// CR 702.51: creatures alike for paying and different on the board are both
/// there to be tapped, listed or not.
#[test]
fn any_creature_convokes_whichever_the_list_names() {
    let mut s = table(0);
    mana(&mut s, ManaColor::Red, 3);
    let flames = put(&mut s, 0, Zone::Hand(0), "Stoke the Flames");
    let [plain, big] = [0, 1].map(|_| put(&mut s, 0, Zone::Battlefield, "Hill Giant"));
    s.objects.get_mut(big).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
    let theirs = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let elves = put(&mut s, 0, Zone::Battlefield, "Llanowar Elves");
    let with = |taps: &[(ObjectId, ConvokePayment)], at: &[usize]| {
        let mut a = cast(flames, vec![at_player(1)], units(at));
        let Action::CastSpell { cost_reductions, .. } = &mut a else { unreachable!() };
        cost_reductions.convoke_taps = Some(taps.iter()
            .map(|&(creature, payment)| ConvokeAssignment { creature, payment }).collect());
        a
    };
    use ConvokePayment::{Color, Generic};
    for creature in [plain, big] {
        for payment in [Generic, Color(ManaColor::Red)] {
            let after = legal(&s, with(&[(creature, payment)], &[0, 1, 2]), false);
            let tapped = [plain, big, elves].map(|id| after.objects.get(id).unwrap().is_tapped());
            assert_eq!(tapped, [creature == plain, creature == big, false]);
        }
    }
    let cannot = "a creature can't be tapped for convoke this way";
    refused(&s, with(&[(theirs, Generic)], &[0, 1, 2]), cannot);
    refused(&s, with(&[(elves, Color(ManaColor::Red))], &[0, 1, 2]), cannot);
    refused(&s, with(&[(plain, Generic), (plain, Generic)], &[0, 1]), "a permanent is tapped twice to pay");
    refused(&s, with(&[(plain, Generic)], &[0, 1]), "the payment isn't the total cost");
    let angler = put(&mut s, 0, Zone::Hand(0), "Gurmag Angler");
    let mut a = with(&[(plain, Generic)], &[0, 1, 2]);
    if let Action::CastSpell { object_id, targets, .. } = &mut a { (*object_id, *targets) = (angler, TargetSelection::new()); }
    refused(&s, a, "it is paid for with a keyword it hasn't");
}

#[test]
fn an_ability_is_activated_by_its_player_and_paid_for() {
    let mut s = table(0);
    let mine = put(&mut s, 0, Zone::Battlefield, "Llanowar Elves");
    let theirs = put(&mut s, 1, Zone::Battlefield, "Llanowar Elves");
    refused(&s, activate(theirs, 0, vec![]), "the ability isn't that player's to activate");
    refused(&s, activate(mine, 5, vec![]), "it has no such ability");
    refused(&s, activate(mine, 0, vec![Paid::PayLife(1)]), "it is paid for with something it doesn't ask for");
    legal(&s, activate(mine, 0, vec![]), true);
    s.objects.get_mut(mine).unwrap().status.tapped = true;
    refused(&s, activate(mine, 0, vec![]), "the ability can't be activated now");
    // Walking Ballista's counter is a cost that is named.
    let ballista = put(&mut s, 0, Zone::Battlefield, "Walking Ballista");
    s.objects.get_mut(ballista).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    let ping = legal_actions(&s, catalog()).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ballista)).expect("the ping");
    let mut unpaid = ping.clone();
    if let Action::ActivateAbility { additional_costs, .. } = &mut unpaid { additional_costs.clear(); }
    refused(&s, unpaid, "one of its costs isn't paid");
    legal(&s, ping, true);
}

/// CR 702.122a: any creatures with enough power crew; the list names some.
#[test]
fn any_crew_with_the_power_crews() {
    let mut s = table(0);
    let copter = put(&mut s, 0, Zone::Battlefield, "Smuggler's Copter");
    let [a, b] = [0, 1].map(|_| put(&mut s, 0, Zone::Battlefield, "Hill Giant"));
    let theirs = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let crew = |ids: &[ObjectId]| activate(copter, 0, vec![Paid::TapCreatures(ids.to_vec())]);
    let after = legal(&s, crew(&[a, b]), false);
    assert!([a, b].iter().all(|&id| after.objects.get(id).unwrap().is_tapped()));
    let mut one_alone = 0;
    for id in [a, b] {
        let on_the_list = legal_actions(&s, catalog()).contains(&crew(&[id]));
        legal(&s, crew(&[id]), on_the_list);
        one_alone += usize::from(on_the_list);
    }
    assert!(one_alone >= 1, "the list names a crew of one");
    for bad in [&[][..], &[theirs], &[a, a], &[copter]] { refused(&s, crew(bad), "the creatures tapped can't crew it"); }
}

/// What a cost asks the player to choose is chosen: that many, from there,
/// each once.
#[test]
fn an_ability_is_paid_for_with_what_it_asks_for() {
    let mut s = table(0);
    let [grinder, angel, hazoret, oak, lancer, chandra] =
        ["Organ Grinder", "Fallen Angel", "Hazoret the Fervent", "Black Oak of Odunos", "Pardic Lancer", "Chandra, Flamecaller"]
            .map(|name| put(&mut s, 0, Zone::Battlefield, name));
    s.objects.get_mut(chandra).unwrap().add_counters(CounterKind::Loyalty, 4);
    let theirs = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let [x, y, _] = [0, 1, 2].map(|_| put(&mut s, 0, Zone::Graveyard(0), "Forest"));
    let their_card = put(&mut s, 1, Zone::Graveyard(1), "Forest");

    // The mana is looked at after the rest of the cost, and is missing here.
    let short = "the payment isn't the total cost";
    for ids in [vec![x, y], vec![x, y, y], vec![x, y, their_card]] {
        refused(&s, activate(grinder, 0, vec![Paid::ExileFromGraveyard(ids)]), "the cards exiled don't pay its cost");
    }
    for given in [vec![], vec![Paid::Sacrifice(theirs)], vec![Paid::Sacrifice(oak), Paid::Sacrifice(lancer)]] {
        refused(&s, activate(angel, 0, given), "the sacrifices don't pay its cost");
    }
    legal(&s, activate(angel, 0, vec![Paid::Sacrifice(oak)]), true);
    refused(&s, activate(hazoret, 0, vec![]), "the discards don't pay its cost");
    refused(&s, activate(oak, 0, vec![Paid::TapCreatures(vec![oak])]), "the permanents tapped don't pay its cost");
    refused(&s, activate(oak, 0, vec![Paid::TapCreatures(vec![angel])]), short);
    refused(&s, activate(lancer, 0, vec![]), "the player hasn't the cards to discard");
    let remove = |count| Paid::RemoveCounters { source: chandra, kind: CounterKind::Loyalty, count };
    for given in [vec![], vec![remove(0)], vec![remove(5)], vec![remove(1), remove(1)]] {
        refused(&s, activate(chandra, 2, given), "it can't remove that many loyalty counters");
    }
    legal(&s, activate(chandra, 2, vec![remove(4)]), true);
    refused(&s, activate(angel, 0, vec![Paid::Sacrifice(oak), Paid::ActivationX(1), Paid::ActivationX(2)]), "its X is chosen twice");

    let card = put(&mut s, 0, Zone::Hand(0), "Forest");
    refused(&s, activate(hazoret, 0, vec![Paid::Discard(card)]), short);
    legal(&s, activate(lancer, 0, vec![]), true);
}

/// Modes, targets, kicker and additional costs of a spell.
#[test]
fn a_spell_has_the_modes_and_targets_it_asks_for() {
    let mut s = table(0);
    for color in [ManaColor::Red, ManaColor::White] { mana(&mut s, color, 1); }
    let [bolt, forked, burst, charm, card] = ["Lightning Bolt", "Forked Bolt", "Burst Lightning", "Boros Charm", "Forest"]
        .map(|name| put(&mut s, 0, Zone::Hand(0), name));
    let bear = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    // `cast` with other modes, clause lengths and additional costs.
    let with = |id, targets, pay: &[usize], modes: Vec<Vec<usize>>, lengths: Option<Vec<u32>>, paid: Vec<Paid>| {
        let mut c = cast(id, targets, units(pay));
        let Action::CastSpell { modes: m, targets: t, additional_costs, .. } = &mut c else { unreachable!() };
        *m = modes.into_iter().map(|mode_indices| ModeChoice { mode_indices }).collect();
        if let Some(lengths) = lengths { t.clause_lengths = lengths; }
        *additional_costs = paid;
        c
    };
    let me = || vec![at_player(1)];
    refused(&s, with(bolt, me(), &[0], vec![vec![0]], None, vec![]), "it has no modes to choose");
    refused(&s, with(bolt, me(), &[0], vec![], Some(vec![2]), vec![]), "the targets don't match what it targets");
    refused(&s, with(bolt, me(), &[0], vec![], Some(vec![1, 0]), vec![]), "the targets don't match what it targets");
    refused(&s, with(bolt, me(), &[0], vec![], None, vec![Paid::Discard(card), Paid::Discard(card)]), "a card is given up twice");
    refused(&s, with(burst, me(), &[0], vec![], None, vec![Paid::Kicker, Paid::Kicker]), "it is kicked more than once");
    refused(&s, with(forked, vec![at_object(bear), at_object(bear)], &[0], vec![], None, vec![]), "a target is chosen twice");
    legal(&s, with(forked, vec![at_object(bear), at_player(1)], &[0], vec![], None, vec![]), false);
    for (modes, why) in [
        (vec![], "it takes another number of modes"),
        (vec![0, 1], "it takes another number of modes"),
        (vec![3], "its modes are chosen in order, each once"),
    ] { refused(&s, with(charm, me(), &[0, 1], vec![modes], None, vec![]), why); }
    refused(&s, with(charm, me(), &[0, 1], vec![], None, vec![]), "it needs one choice of modes");
    legal(&s, with(charm, vec![TargetChoice::Player(1)], &[0, 1], vec![vec![0]], None, vec![]), false);
}

/// A spell of X targets has none until X is chosen, and X of them after. No
/// card in the catalog is one yet, so this is a card of its own.
#[test]
fn x_targets_wait_for_x() {
    let mut r = CardRegistry::new();
    let name = r.interner_mut().intern("X Targets");
    let chars = Characteristics {
        name, mana_cost: Some(ManaCost::parse("{X}").unwrap()), types: TypeLine::INSTANT.into(), ..Default::default()
    };
    let card = r.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "X target players.".into(), modal: None, effect: |_, _, _| Vec::new(),
        target_requirements: vec![TargetRequirement { count: TargetCount::X, ..TargetRequirement::target_player() }],
    }));
    let mut s = table(0);
    mana(&mut s, ManaColor::Red, 1);
    let id = s.allocate_object_id();
    s.objects.insert(instantiate_card_object(&r, id, 0, Zone::Hand(0), card));
    let try_x = |targets, x| {
        let mut c = cast(id, targets, units(&[0]));
        let Action::CastSpell { x_value, .. } = &mut c else { unreachable!() };
        *x_value = x;
        check_action(&s, &c, &r).map_err(|why| why.to_string())
    };
    assert_eq!(try_x(vec![TargetChoice::Player(1)], None), Err("X is unknown, so there are no X targets".into()));
    assert_eq!(try_x(vec![], None), Err("its X isn't chosen".into()));
    assert_eq!(try_x(vec![TargetChoice::Player(0), TargetChoice::Player(1)], Some(1)), Err("it takes another number of targets".into()));
    assert_eq!(try_x(vec![TargetChoice::Player(1)], Some(1)), Ok(()));
}

// ----- What has to be answered first -----------------------------------------

#[test]
fn nothing_else_is_legal_while_a_choice_waits() {
    let mut s = table(0);
    let [a, b, c] = [0, 1, 2].map(|_| put(&mut s, 0, Zone::Hand(0), "Forest"));
    let answer = |id, response| Action::SubmitResolutionChoice { id, response };
    refused(&s, answer(0, ChoiceResponse::YesNo { answer: true }), "nothing asks for this now");
    s.push_pending_choice(0, ChoiceContext::Sba, ChoiceKind::PickCards { candidates: vec![a, b], min: 1, max: 1 });
    let id = s.pending_choice.as_ref().unwrap().id;
    let pick = |picked: Vec<ObjectId>| ChoiceResponse::PickCards { picked };
    refused(&s, Action::PassPriority, "a choice is waiting for its answer");
    refused(&s, Action::PlayLand { object_id: c, mdfc_back: false }, "a choice is waiting for its answer");
    refused(&s, answer(id + 1, pick(vec![a])), "it answers another choice than the one asked");
    refused(&s, answer(id, ChoiceResponse::YesNo { answer: true }), "it answers another kind of choice");
    refused(&s, answer(id, pick(vec![])), "another number of cards is picked");
    refused(&s, answer(id, pick(vec![c])), "a card that can't be picked");
    assert_eq!(check_action(&s, &answer(id, pick(vec![b])), catalog()), Ok(()));
    s.pending_choice.as_mut().unwrap().kind = ChoiceKind::PickCards { candidates: vec![a, b], min: 1, max: 2 };
    refused(&s, answer(id, pick(vec![a, a])), "a card is picked twice");
    // The order they are named in is the player's.
    assert_eq!(check_action(&s, &answer(id, pick(vec![b, a])), catalog()), Ok(()));
    // Conceding is always open (CR 104.3a), until the game is over.
    let mut over = legal(&s, Action::Concede, true);
    assert!(over.is_game_over());
    over.pending_choice = None;
    assert_eq!(try_step(&over, Action::PassPriority, catalog()).err().unwrap().to_string(), "the game is over");
    assert!(step(over, Action::PassPriority, catalog()).1.is_game_over(), "a finished game stays as it is");
}

#[test]
fn a_mulligan_is_answered_first() {
    let r = catalog();
    let deck = vec![r.card_id_by_name("Forest").unwrap(); 40];
    let (s, _) = new_game(vec![deck.clone(), deck], r, 3);
    refused(&s, Action::PassPriority, "the player keeps or takes a mulligan first");
    refused(&s, Action::MakeChoice(ChoiceAction::ChoosePlayer(0)), "the player keeps or takes a mulligan first");
    let s = legal(&s, Action::MulliganAgain, true);
    let s = legal(&s, Action::MulliganKeep, true);
    let p = s.priority_player();
    let hand = s.objects.ids_in_zone_sorted(Zone::Hand(p));
    let library = s.player(p).library_top_to_bottom[0];
    refused(&s, Action::PassPriority, "cards are still owed to the bottom");
    refused(&s, Action::BottomCards(vec![]), "another number of cards is owed to the bottom");
    refused(&s, Action::BottomCards(hand[..2].to_vec()), "another number of cards is owed to the bottom");
    refused(&s, Action::BottomCards(vec![library]), "a card for the bottom isn't in the player's hand");
    // The list names one card; each of the seven may go.
    let listed: Vec<bool> = hand.iter().map(|&id| {
        let a = Action::BottomCards(vec![id]);
        let listed = legal_actions(&s, r).contains(&a);
        legal(&s, a, listed);
        listed
    }).collect();
    assert_eq!((listed.len(), listed.iter().filter(|l| **l).count()), (7, 1));
}

/// Each kind of choice takes the answers its rules allow, and no other.
#[test]
fn an_answer_is_one_that_can_be_chosen() {
    use CardDestination::{BottomOfLibrary as Bottom, TopOfLibrary as Top};
    let mut s = table(0);
    let [a, b, c] = [0, 1, 2].map(|_| put(&mut s, 0, Zone::Battlefield, "Grizzly Bears"));
    let bolt = put(&mut s, 0, Zone::Exile, "Lightning Bolt");
    let theirs = put(&mut s, 0, Zone::Hand(0), "Lightning Bolt");
    let skip = DeclineConsequence::SkipEffect;
    let cost = ManaCost::parse("{2}").unwrap();
    let free = |id| {
        let mut c = cast(id, vec![at_player(1)], ManaPaymentPlan::empty());
        let Action::CastSpell { cast_modifier, .. } = &mut c else { unreachable!() };
        *cast_modifier = CastModifier::WithoutPayingManaCost { face: CastFace::Main };
        ChoiceResponse::CastWithoutPaying { cast: Some(Box::new(c)) }
    };
    let order = |placements| ChoiceResponse::OrderCards { placements };
    let counters = |distribution| ChoiceResponse::DistributeCounters { distribution };
    let two_cards = ChoiceKind::OrderCards { cards: vec![a, b], allowed: vec![Top] };
    let three_counters = ChoiceKind::DistributeCounters { among: vec![a, b], total: 3, kind: CounterKind::PlusOnePlusOne };
    let two_waiting = ChoiceKind::NextTrigger {
        options: [a, b].iter().enumerate().map(|(at, &source)| WaitingTrigger { source, trigger_id: 1, at: vec![at] }).collect(),
    };
    for (kind, response, why) in [
        (ChoiceKind::PickPlayer { candidates: vec![1] }, ChoiceResponse::PickPlayer { picked: 0 }, "a player who can't be picked"),
        (ChoiceKind::PickPlayer { candidates: vec![1] }, ChoiceResponse::PickPlayer { picked: 1 }, ""),
        (ChoiceKind::ChooseTriggerMode { source: a, modes: vec![(1, "one".into())] },
            ChoiceResponse::ChooseTriggerMode { mode: 0 }, "a mode that can't be chosen"),
        (two_waiting.clone(), ChoiceResponse::NextTrigger { pick: 2 }, "no such ability is waiting"),
        (two_waiting.clone(), ChoiceResponse::NextTrigger { pick: usize::MAX }, "no such ability is waiting"),
        (two_waiting.clone(), ChoiceResponse::ChooseTriggerMode { mode: 1 }, "it answers another kind of choice"),
        (two_waiting, ChoiceResponse::NextTrigger { pick: 1 }, ""),
        (ChoiceKind::PayOrDecline { cost: cost.clone(), on_decline: skip.clone() },
            ChoiceResponse::PayOrDecline { pay: true }, "the player can't pay"),
        (ChoiceKind::PayOrDecline { cost, on_decline: skip }, ChoiceResponse::PayOrDecline { pay: false }, ""),
        (ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Life(21) },
            ChoiceResponse::OptionalCost { pay: true }, "the player can't pay"),
        (ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Life(20) }, ChoiceResponse::OptionalCost { pay: true }, ""),
        (two_cards.clone(), order(vec![(a, Top)]), "each card is placed once, and no other"),
        (two_cards.clone(), order(vec![(a, Top), (a, Top)]), "each card is placed once, and no other"),
        (two_cards.clone(), order(vec![(a, Top), (c, Top)]), "each card is placed once, and no other"),
        (two_cards.clone(), order(vec![(a, Top), (b, Bottom)]), "a card can't be put there"),
        (two_cards, order(vec![(b, Top), (a, Top)]), ""),
        (three_counters.clone(), counters(vec![(a, 2)]), "another number is divided"),
        (three_counters.clone(), counters(vec![(a, u32::MAX), (b, 4)]), "another number is divided"),
        (three_counters.clone(), counters(vec![(a, 2), (a, 1)]), "each is named once, and no other"),
        (three_counters.clone(), counters(vec![(a, 2), (c, 1)]), "each is named once, and no other"),
        (three_counters, counters(vec![(b, 1), (a, 2)]), ""),
        (ChoiceKind::CastWithoutPaying { object: bolt }, free(theirs), "another card than the one offered is cast"),
        (ChoiceKind::CastWithoutPaying { object: bolt }, free(bolt), ""),
        (ChoiceKind::CastWithoutPaying { object: bolt }, ChoiceResponse::CastWithoutPaying { cast: None }, ""),
    ] {
        s.pending_choice = None;
        s.push_pending_choice(0, ChoiceContext::Other, kind);
        let id = s.pending_choice.as_ref().unwrap().id;
        let answer = Action::SubmitResolutionChoice { id, response };
        if why.is_empty() { assert_eq!(check_action(&s, &answer, catalog()), Ok(()), "{answer:?}") } else { refused(&s, answer, why) }
    }
}

#[test]
fn a_special_action_is_answered_first() {
    let mut s = table(0);
    let hand = put(&mut s, 0, Zone::Hand(0), "Forest");
    let theirs = put(&mut s, 1, Zone::Hand(1), "Forest");
    let discard = |id| Action::MakeChoice(ChoiceAction::ChooseObject(id));
    let first = |p| Action::MakeChoice(ChoiceAction::ChoosePlayer(p));
    let ask = |s: &GameState, special| { let mut s = s.clone(); s.priority.begin_special_action(special, 0); s };

    let to_size = ask(&s, SpecialAction::DiscardToHandSize);
    refused(&to_size, Action::PassPriority, "the player discards to hand size first");
    refused(&to_size, discard(theirs), "the card to discard isn't in the player's hand");
    assert_eq!(check_action(&to_size, &discard(hand), catalog()), Ok(()));

    let who = ask(&s, SpecialAction::ChooseFirstPlayer);
    refused(&who, discard(hand), "who goes first is still to be chosen");
    refused(&who, first(2), "there is no such player");
    assert_eq!(check_action(&who, &first(1), catalog()), Ok(()));

    refused(&ask(&s, SpecialAction::Sideboarding), Action::PassPriority, "sideboarding takes no action");

    s.objects.remove(hand);
    refused(&ask(&s, SpecialAction::MulliganDecision), Action::MulliganAgain, "a hand of no cards is kept");
}

// ----- Combat ----------------------------------------------------------------

/// Player 0's declaration of attackers, or player 1's of blockers against
/// `attacking`.
fn combat(s: &mut GameState, attacking: Option<ObjectId>) {
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.begin_combat();
    s.combat.as_mut().unwrap().phase = arcana_core::combat::CombatPhase::DeclareAttackers;
    if let Some(attacker) = attacking {
        s.apply_declared_attackers(vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }]);
        s.turn.step = Step::DeclareBlockers;
        s.enter_declare_blockers();
        s.priority.give_to(1);
    }
}

fn attack(ids: &[ObjectId]) -> Action {
    let defending = DefendingEntity::Player(1);
    Action::DeclareAttackers { attackers: ids.iter().map(|&attacker| AttackerDeclaration { attacker, defending }).collect() }
}

#[test]
fn an_attack_is_by_creatures_of_the_active_player_that_can() {
    let mut s = table(0);
    let [a, b] = [0, 1].map(|_| put(&mut s, 0, Zone::Battlefield, "Hill Giant"));
    let tired = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    s.objects.get_mut(tired).unwrap().status.tapped = true;
    let theirs = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let land = put(&mut s, 0, Zone::Battlefield, "Forest");
    refused(&s, attack(&[]), "nothing asks for this now");
    combat(&mut s, None);
    refused(&s, Action::PassPriority, "the attack is still to be declared");
    refused(&s, attack(&[theirs]), "an attacker isn't controlled by the active player");
    // One that can't refuses the whole attack; the others don't go without it.
    for bad in [tired, land] { refused(&s, attack(&[a, bad]), "an attacker can't attack"); }
    refused(&s, attack(&[a, a]), "an attacker is named twice");
    let own = Action::DeclareAttackers {
        attackers: vec![AttackerDeclaration { attacker: a, defending: DefendingEntity::Player(0) }] };
    refused(&s, own, "an attacker can't attack that");
    for (ids, listed) in [(&[][..], true), (&[a, b], true), (&[b, a], false)] {
        let after = legal(&s, attack(ids), listed);
        assert_eq!(after.combat.as_ref().map_or(0, |c| c.attackers.len()), ids.len());
    }
    // A creature that must attack, and a tax that can't be paid.
    let mut held = s.clone();
    held.add_continuous_effect(ContinuousEffect::must_attack(b, b, Duration::WhileSourceOnBattlefield));
    refused(&held, attack(&[a]), "a creature that must attack is left out");
    legal(&held, attack(&[b]), true);
    let mut taxed = s.clone();
    let prison = put(&mut taxed, 1, Zone::Battlefield, "Ghostly Prison");
    taxed.add_continuous_effect(ContinuousEffect::attack_tax(prison, 2, Duration::WhileSourceOnBattlefield));
    refused(&taxed, attack(&[a]), "the cost to attack can't be paid");
    taxed.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
    refused(&taxed, attack(&[a, b]), "the cost to attack can't be paid");
    let after = legal(&taxed, attack(&[a]), true);
    assert_eq!(after.player(0).mana_pool.total(), 1, "the tax of 2 is paid from the 3");
}

#[test]
fn a_block_is_by_creatures_of_the_defending_player_that_can() {
    let mut s = table(0);
    let brute = put(&mut s, 0, Zone::Battlefield, "Boggart Brute"); // menace
    let home = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let [a, b] = [0, 1].map(|_| put(&mut s, 1, Zone::Battlefield, "Hill Giant"));
    let tired = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    s.objects.get_mut(tired).unwrap().status.tapped = true;
    combat(&mut s, Some(brute));
    let block = |pairs: &[(ObjectId, ObjectId)]| Action::DeclareBlockers {
        blockers: pairs.iter().map(|&(blocker, blocking)| BlockerDeclaration { blocker, blocking }).collect() };
    refused(&s, Action::PassPriority, "the blocks are still to be declared");
    refused(&s, block(&[(home, brute)]), "a blocker isn't controlled by the defending player");
    refused(&s, block(&[(tired, brute), (a, brute)]), "a blocker can't block");
    refused(&s, block(&[(a, home)]), "a blocker is put to a creature that isn't attacking");
    refused(&s, block(&[(a, brute)]), "an attacker can't be blocked by that many creatures");
    refused(&s, block(&[(a, brute), (a, brute)]), "a blocker is named twice");
    let after = legal(&s, block(&[(a, brute), (b, brute)]), true);
    assert_eq!(after.combat.as_ref().unwrap().blockers.len(), 2);
}

/// Damage that is to be divided is, by each attacker that divides it.
#[test]
fn damage_is_divided_before_anything_else() {
    let mut s = table(0);
    let bear = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let [a, b] = [0, 1].map(|_| put(&mut s, 1, Zone::Battlefield, "Grizzly Bears"));
    combat(&mut s, Some(bear));
    s.apply_declared_blockers([a, b].map(|blocker| BlockerDeclaration { blocker, blocking: bear }).to_vec());
    s.combat.as_mut().unwrap().pending_damage_assignment = Some(PendingDamagePass::Regular);
    s.priority.give_to(0);
    let divide = |all: &[(ObjectId, Vec<(ObjectId, u32)>)]| Action::AssignCombatDamage {
        distributions: all.iter().map(|(attacker, d)| DamageAssignment { attacker: *attacker, distribution: d.clone() }).collect(),
    };
    refused(&s, Action::PassPriority, "the attackers' damage is still to be divided");
    let each = "each attacker that divides its damage is named once, and no other";
    let all = vec![(a, 2)];
    refused(&s, divide(&[]), each);
    refused(&s, divide(&[(bear, all.clone()), (bear, all.clone())]), each);
    refused(&s, divide(&[(a, all.clone())]), each);
    refused(&s, divide(&[(bear, vec![(a, 1)])]), "an attacker can't divide its damage this way");
    assert_eq!(check_action(&s, &divide(&[(bear, vec![(b, 1), (a, 1)])]), catalog()), Ok(()));
}
