// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Cards whose condition is about what happened earlier: this turn, last turn,
//! or in this combat. Each is put where its ability works, something happens,
//! and the ability triggers or not (CR 603.4).

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use std::collections::BTreeSet;

/// A 2/2 with no abilities, and a land.
const BEAR: &str = "Grizzly Bears";
const FOREST: &str = "Forest";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::afr::minion_of_the_mighty::register,
        arcana_cards::all::fyndhorn_druid::register,
        arcana_cards::blc::rapid_augmenter::register,
        arcana_cards::clb::guildsworn_prowler::register,
        arcana_cards::cmm::shirei_shizo_s_caretaker::register,
        arcana_cards::cmr::first_response::register,
        arcana_cards::dmc::o_kagachi_vengeful_kami::register,
        arcana_cards::dsk::enduring_innocence::register,
        arcana_cards::ecc::blowfly_infestation::register,
        arcana_cards::eoe::kavaron_skywarden::register,
        arcana_cards::exo::zealots_en_dal::register,
        arcana_cards::fic::gau_feral_youth::register,
        arcana_cards::jmp::lightning_phoenix::register,
        arcana_cards::lci::preacher_of_the_schism::register,
        arcana_cards::lea::forest::register,
        arcana_cards::lea::grizzly_bears::register,
        arcana_cards::lea::llanowar_elves::register,
        arcana_cards::m14::guardian_of_the_ages::register,
        arcana_cards::m15::feast_on_the_fallen::register,
        arcana_cards::mat::samut_vizier_of_naktamun::register,
        arcana_cards::me3::rasputin_dreamweaver::register,
        arcana_cards::mom::botanical_brawler::register,
        arcana_cards::mom::fairgrounds_trumpeter::register,
        arcana_cards::rix::paladin_of_atonement::register,
        arcana_cards::soc::relic_retriever::register,
        arcana_cards::som::tunnel_ignus::register,
        arcana_cards::tdc::scourge_of_the_throne::register,
        arcana_cards::tdm::host_of_the_hereafter::register,
        arcana_cards::vow::skulking_killer::register,
        arcana_cards::who::thijarian_witness::register,
    ] {
        register(&mut reg);
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// `p`'s first main phase, libraries stocked with Forests.
fn turn_of(reg: &CardRegistry, p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), FOREST); } }
    s.priority.give_to(p);
    s
}

/// A permanent that has been there since before this turn.
fn has(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    put(s, reg, p, Zone::Battlefield, name)
}

/// `name` enters the battlefield under `p`'s control, uncast.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    Effect::DestroyPermanent { target: id }.execute(s);
}

/// A permanent of `p`'s goes to the graveyard.
fn loses_a(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) {
    let id = has(s, reg, p, name);
    Effect::SacrificePermanent { target: id }.execute(s);
}

fn hurt(s: &mut GameState, p: PlayerId, amount: u32) {
    Effect::DealDamage { source: NULL_OBJECT_ID, target: DamageTarget::Player(p), amount }.execute(s);
}

fn plus(s: &mut GameState, id: ObjectId, count: u32) {
    Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count }.execute(s);
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne))
}

fn hand(s: &GameState, p: PlayerId) -> u32 { script::hand_size(s, p) }

fn on_the_battlefield(s: &GameState, reg: &CardRegistry, name: &str) -> Option<ObjectId> {
    let card = reg.card_id_by_name(name).expect("a registered card");
    s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == card).map(|o| o.id)
}

fn tokens(s: &GameState, p: PlayerId) -> usize {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token && o.controller == p).count()
}

fn mana(s: &mut GameState, p: PlayerId) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(p).mana_pool.add_mana(color, 5, 0);
    }
}

/// One step: say yes, else pass, attack and block with nothing, else give the
/// longest answer there is.
fn go_on(s: GameState, reg: &CardRegistry) -> GameState {
    let acts = legal_actions(&s, reg);
    let act = acts.iter()
        .find(|a| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. }))
        .or_else(|| acts.iter().find(|a| a.is_pass()))
        .or_else(|| acts.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())
            || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
        .or_else(|| acts.iter().max_by_key(|a| format!("{a:?}").len()))
        .expect("an action").clone();
    engine::step(s, act, reg).0
}

/// The abilities of `source` now on the stack.
fn abilities_of(s: &GameState, source: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
    s.stack.iter().filter(move |e| e.source == source
        && matches!(e.kind, StackEntryKind::TriggeredAbility { .. })).map(|e| e.id)
}

/// Play on until `stop`, and count the abilities of `source` that triggered.
fn play_until(
    mut s: GameState, reg: &CardRegistry, source: ObjectId, stop: impl Fn(&GameState) -> bool,
) -> (GameState, usize) {
    let mut seen = BTreeSet::new();
    for _ in 0..400 {
        seen.extend(abilities_of(&s, source));
        if s.pending_choice.is_none() && s.stack_is_empty() && stop(&s) { return (s, seen.len()); }
        s = go_on(s, reg);
    }
    panic!("never reached");
}

/// Let what has happened trigger, and resolve it all. Somebody has to act first.
fn settle(s: GameState, reg: &CardRegistry, source: ObjectId) -> (GameState, usize) {
    let s = go_on(s, reg);
    play_until(s, reg, source, |_| true)
}

/// Take the action `want` describes, passing until there is one.
fn act(mut s: GameState, reg: &CardRegistry, want: impl Fn(&Action) -> bool) -> GameState {
    for _ in 0..60 {
        if let Some(a) = legal_actions(&s, reg).iter().find(|a| want(a)) {
            return engine::step(s, a.clone(), reg).0;
        }
        s = go_on(s, reg);
    }
    panic!("never offered");
}

/// The active player attacks the other with exactly `with`.
fn attack(s: GameState, reg: &CardRegistry, with: &[ObjectId]) -> GameState {
    let defending = DefendingEntity::Player(1 - s.turn.active_player);
    act(s, reg, |a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == with.len()
        && with.iter().all(|&w| attackers.contains(&AttackerDeclaration { attacker: w, defending: defending.clone() }))))
}

fn block(s: GameState, reg: &CardRegistry, blocker: ObjectId, blocking: ObjectId) -> GameState {
    act(s, reg, |a| matches!(a, Action::DeclareBlockers { blockers }
        if *blockers == [BlockerDeclaration { blocker, blocking }]))
}

fn combat_is_over(s: &GameState) -> bool { s.turn.phase == Phase::PostCombatMain }

type Happens = fn(&mut GameState, &CardRegistry, ObjectId);

/// One ability with a condition: player 0 has `card` in `zone`, one of the two
/// things happens in player 0's main phase, and play goes on for `turns`.
struct Case {
    card: &'static str,
    zone: Zone,
    turns: u32,
    no: Happens,
    yes: Happens,
}

const fn this_turn(card: &'static str, no: Happens, yes: Happens) -> Case {
    Case { card, zone: Zone::Battlefield, turns: 1, no, yes }
}

/// The condition is about the turn before, or about each upkeep.
const fn later(card: &'static str, turns: u32, no: Happens, yes: Happens) -> Case {
    Case { card, zone: Zone::Battlefield, turns, no, yes }
}

fn nothing(_: &mut GameState, _: &CardRegistry, _: ObjectId) {}
fn a_land_goes(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { loses_a(s, reg, 0, FOREST) }
fn a_creature_dies(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { loses_a(s, reg, 1, BEAR) }
fn a_card_leaves(s: &mut GameState, reg: &CardRegistry, p: PlayerId) {
    let card = put(s, reg, p, Zone::Graveyard(p), BEAR);
    s.move_object_to_zone(card, Zone::Exile, MoveCause::SpellResolution);
}

const CASES: &[Case] = &[
    this_turn("Kavaron Skywarden", a_land_goes, a_creature_dies),
    this_turn("Gau, Feral Youth", |s, r, _| a_card_leaves(s, r, 1), |s, r, _| a_card_leaves(s, r, 0)),
    this_turn("Relic Retriever", |s, r, _| a_card_leaves(s, r, 1), |s, r, _| a_card_leaves(s, r, 0)),
    this_turn("Fairgrounds Trumpeter",
        |s, r, _| { let id = has(s, r, 1, BEAR); plus(s, id, 1) },
        |s, r, _| { let id = has(s, r, 0, BEAR); plus(s, id, 1) }),
    // Two doses of damage add up, and life paid is no damage.
    Case { card: "Lightning Phoenix", zone: Zone::Graveyard(0), turns: 1,
        no: |s, _, _| { hurt(s, 1, 2); Effect::LoseLife { player: 1, amount: 5 }.execute(s) },
        yes: |s, _, _| { hurt(s, 1, 2); hurt(s, 1, 1) } },
    later("First Response", 2, |s, _, _| hurt(s, 1, 1), |s, _, _| hurt(s, 0, 1)),
    later("Paladin of Atonement", 2, nothing, |s, _, _| hurt(s, 0, 1)),
    later("Feast on the Fallen", 2, |s, _, _| hurt(s, 0, 1), |s, r, _| { has(s, r, 0, BEAR); hurt(s, 1, 1) }),
    later("Zealots en-Dal", 3, |s, r, _| { has(s, r, 0, BEAR); }, |s, r, _| { has(s, r, 0, FOREST); has(s, r, 1, BEAR); }),
    later("Rasputin Dreamweaver", 3,
        // Tapped on the opponent's turn, it is untapped only after its
        // controller's turn has begun.
        |s, _, id| { s.objects.get_mut(id).unwrap().status.tapped = true; }, nothing),
];

#[test]
fn each_condition_is_asked() {
    let reg = registry();
    for c in CASES {
        for (happens, times) in [(c.no, false), (c.yes, true)] {
            let mut s = turn_of(&reg, 0);
            let id = put(&mut s, &reg, 0, c.zone, c.card);
            happens(&mut s, &reg, id);
            let end = s.turn.turn_number + c.turns;
            // Feast on the Fallen and its like are asked at every upkeep.
            let (_, fired) = play_until(s, &reg, id, |s| s.turn.turn_number >= end
                && !matches!(s.turn.step, Step::Untap | Step::Upkeep) || s.turn.turn_number > end);
            assert_eq!(fired > 0, times, "{}, met: {times}, triggered {fired} times", c.card);
        }
    }
}

// --- Attacking and blocking.

/// Preacher of the Schism: whoever has the most life, one ability or the other
/// triggers, and both on a tie.
#[test]
fn the_preacher_asks_who_has_the_most_life() {
    let reg = registry();
    for (mine, theirs, vampires, drawn) in [(20, 21, 1, 0), (20, 20, 1, 1), (21, 20, 0, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Preacher of the Schism");
        s.player_mut(0).life = mine;
        s.player_mut(1).life = theirs;
        let before = hand(&s, 0);
        let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!((tokens(&s, 0), hand(&s, 0) - before), (vampires, drawn), "{mine} to {theirs}");
    }
}

/// Scourge of the Throne: its first attack of the turn earns a second combat,
/// and the second attack earns no third.
#[test]
fn the_scourge_attacks_twice_and_no_more() {
    let reg = registry();
    for (theirs, attacks) in [(30, 2), (19, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Scourge of the Throne");
        s.player_mut(1).life = theirs;
        for n in 1..=attacks {
            s = attack(s, &reg, &[id]);
            (s, _) = play_until(s, &reg, id, |s| s.turn.phase != Phase::Combat || s.turn.step == Step::BeginCombat
                || s.turn.step == Step::EndCombat);
            assert_eq!(script::times_attacked_this_turn(&s, id), n);
        }
        let turn = s.turn.turn_number;
        let (s, _) = play_until(s, &reg, id, |s| combat_is_over(s) || s.turn.turn_number > turn);
        assert_eq!(script::times_attacked_this_turn(&s, id), attacks, "against {theirs} life");
        assert_eq!(s.turn.turn_number, turn);
    }
}

/// Minion of the Mighty: total power six or more, the minion's included.
#[test]
fn pack_tactics_adds_up_the_attackers() {
    let reg = registry();
    for (bears, triggers) in [(2, 0), (3, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Minion of the Mighty");
        let mut with = vec![id];
        for _ in 0..bears { with.push(has(&mut s, &reg, 0, BEAR)); }
        // One that stays at home is no help.
        has(&mut s, &reg, 0, "Kavaron Skywarden");
        let (_, fired) = play_until(attack(s, &reg, &with), &reg, id, combat_is_over);
        assert_eq!(fired, triggers, "beside {bears} bears");
    }
}

/// Guildsworn Prowler ("if it wasn't blocking") and Fyndhorn Druid ("if it was
/// blocked this turn") remember the combat they died in.
#[test]
fn a_dead_creature_remembers_its_combat() {
    let reg = registry();
    for (card, on_its_own, blocking, blocked) in
        [("Guildsworn Prowler", 1, 0, 1), ("Fyndhorn Druid", 0, 0, 1)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, card);
        dies(&mut s, id);
        assert_eq!(settle(s, &reg, id).1, on_its_own, "{card} dies in a main phase");

        let mut s = turn_of(&reg, 1);
        let id = has(&mut s, &reg, 0, card);
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &[big]), &reg, id, big);
        assert_eq!(play_until(s, &reg, id, combat_is_over).1, blocking, "{card} blocks");

        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, card);
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &[id]), &reg, big, id);
        assert_eq!(play_until(s, &reg, id, combat_is_over).1, blocked, "{card} is blocked");
    }
}

/// Thijarian Witness: "if it was attacking or blocking alone".
#[test]
fn the_witness_mourns_only_the_lone_fighter() {
    let reg = registry();
    for (attackers, clues) in [(1, 1), (2, 0)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Thijarian Witness");
        let with: Vec<_> = (0..attackers).map(|_| has(&mut s, &reg, 0, BEAR)).collect();
        let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
        let s = block(attack(s, &reg, &with), &reg, big, with[0]);
        let (s, fired) = play_until(s, &reg, id, combat_is_over);
        assert_eq!((fired, tokens(&s, 0)), (clues, clues), "{attackers} attack");
        assert_eq!(s.zone_count(Zone::Exile), clues);
    }
    // "Another creature": it does not mourn itself.
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Thijarian Witness");
    let big = has(&mut s, &reg, 1, "Kavaron Skywarden");
    let s = block(attack(s, &reg, &[id]), &reg, big, id);
    assert_eq!(play_until(s, &reg, id, combat_is_over).1, 0);
}

/// Guardian of the Ages wakes once: then it no longer has defender.
#[test]
fn the_guardian_wakes_once() {
    let reg = registry();
    let mut s = turn_of(&reg, 1);
    let id = has(&mut s, &reg, 0, "Guardian of the Ages");
    let with: Vec<_> = (0..2).map(|_| has(&mut s, &reg, 1, BEAR)).collect();
    let (s, fired) = play_until(attack(s, &reg, &with), &reg, id, combat_is_over);
    assert_eq!(fired, 2, "each attacker, as both are declared at once");
    assert!(!s.has_keyword(id, &KeywordAbility::Defender) && s.has_keyword(id, &KeywordAbility::Trample));
    let (mut s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 0 && s.turn.phase == Phase::PostCombatMain);
    let late = has(&mut s, &reg, 1, BEAR);
    let (s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 1 && s.turn.phase == Phase::PreCombatMain);
    assert_eq!(play_until(attack(s, &reg, &[late]), &reg, id, combat_is_over).1, 0);
}

/// O-Kagachi: "if that player attacked you during their last turn".
#[test]
fn o_kagachi_repays_an_attack() {
    let reg = registry();
    for attacked in [true, false] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "O-Kagachi, Vengeful Kami");
        let bear = has(&mut s, &reg, 1, BEAR);
        let (mut s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 1 && s.turn.phase == Phase::PreCombatMain);
        if attacked { s = attack(s, &reg, &[bear]); }
        let (s, _) = play_until(s, &reg, id, |s| s.turn.active_player == 0 && s.turn.phase == Phase::PreCombatMain);
        let (s, fired) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!((fired, s.objects.get(bear).is_none()), (usize::from(attacked), attacked));
    }
}

/// Samut: "if that creature entered this turn".
#[test]
fn samut_draws_for_the_newcomers() {
    let reg = registry();
    for (new, drawn) in [(true, 1), (false, 0)] {
        let mut s = turn_of(&reg, 0);
        // Samut herself has haste.
        let id = if new { enters(&mut s, &reg, 0, "Samut, Vizier of Naktamun") }
            else { has(&mut s, &reg, 0, "Samut, Vizier of Naktamun") };
        let before = hand(&s, 0);
        let (s, _) = play_until(attack(s, &reg, &[id]), &reg, id, combat_is_over);
        assert_eq!(hand(&s, 0) - before, drawn, "new: {new}");
    }
}

// --- Entering, dying and counters.

/// Tunnel Ignus: a player's second land of the turn, and not their first.
#[test]
fn the_second_land_burns() {
    let reg = registry();
    let mut s = turn_of(&reg, 1);
    let id = has(&mut s, &reg, 0, "Tunnel Ignus");
    enters(&mut s, &reg, 0, FOREST);
    enters(&mut s, &reg, 1, FOREST);
    let (mut s, fired) = settle(s, &reg, id);
    assert_eq!(fired, 0, "one land each");
    enters(&mut s, &reg, 1, FOREST);
    let (s, _) = settle(s, &reg, id);
    assert_eq!((s.player(0).life, s.player(1).life), (20, 17));
}

/// Botanical Brawler: the first counters on each permanent each turn.
#[test]
fn the_brawler_grows_once_for_each_permanent() {
    let reg = registry();
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Botanical Brawler");
    plus(&mut s, id, 2);
    let bears = [0, 0, 1].map(|p| has(&mut s, &reg, p, BEAR));
    for (on, total) in [(bears[0], 3), (bears[0], 3), (bears[1], 4), (bears[2], 4), (id, 5)] {
        plus(&mut s, on, 1);
        s = settle(s, &reg, id).0;
        assert_eq!(counters(&s, id), total);
    }
}

/// Host of the Hereafter: only a creature that had counters, and all of them.
#[test]
fn the_host_passes_the_counters_on() {
    let reg = registry();
    for n in [0, 3] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Host of the Hereafter");
        let bear = has(&mut s, &reg, 0, BEAR);
        if n > 0 { plus(&mut s, bear, n); }
        dies(&mut s, bear);
        let (s, fired) = settle(s, &reg, id);
        assert_eq!((fired, counters(&s, id)), (usize::from(n > 0), n));
    }
}

/// Blowfly Infestation: "if it had a -1/-1 counter on it".
#[test]
fn the_flies_need_a_minus_counter() {
    let reg = registry();
    for kind in [CounterKind::PlusOnePlusOne, CounterKind::MinusOneMinusOne] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Blowfly Infestation");
        has(&mut s, &reg, 1, "Kavaron Skywarden");
        let bear = has(&mut s, &reg, 1, BEAR);
        Effect::AddCounters { target: bear, kind, count: 1 }.execute(&mut s);
        dies(&mut s, bear);
        assert_eq!(settle(s, &reg, id).1, usize::from(kind == CounterKind::MinusOneMinusOne));
    }
}

/// Enduring Innocence comes back as an enchantment and no creature, so the
/// second time it stays dead.
#[test]
fn enduring_innocence_returns_once() {
    let reg = registry();
    let name = "Enduring Innocence";
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, name);
    dies(&mut s, id);
    let (mut s, _) = settle(s, &reg, id);
    let back = on_the_battlefield(&s, &reg, name).expect("it returned");
    assert!(!s.is_creature_now(back));
    dies(&mut s, back);
    let (s, fired) = settle(s, &reg, back);
    assert_eq!((fired, on_the_battlefield(&s, &reg, name)), (0, None));
}

/// Shirei returns what had power one or less, at the end step, while Shirei is
/// still there.
#[test]
fn shirei_returns_the_small_ones() {
    let reg = registry();
    for (card, shirei_lives, returns) in
        [("Minion of the Mighty", true, true), ("Minion of the Mighty", false, false), (BEAR, true, false)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Shirei, Shizo's Caretaker");
        let small = has(&mut s, &reg, 0, card);
        dies(&mut s, small);
        let (mut s, _) = settle(s, &reg, id);
        if !shirei_lives { dies(&mut s, id); }
        let turn = s.turn.turn_number;
        let (s, _) = play_until(s, &reg, id, |s| s.turn.turn_number > turn);
        assert_eq!(on_the_battlefield(&s, &reg, card).is_some(), returns, "{card}, {shirei_lives}");
    }
}

/// Rapid Augmenter: base power, so counters do not matter, and "wasn't cast".
#[test]
fn rapid_augmenter_reads_base_power() {
    let reg = registry();
    for (card, haste) in [("Shirei, Shizo's Caretaker", false), ("Llanowar Elves", true)] {
        let mut s = turn_of(&reg, 0);
        let id = has(&mut s, &reg, 0, "Rapid Augmenter");
        let new = enters(&mut s, &reg, 0, card);
        plus(&mut s, new, 1);
        let (s, _) = settle(s, &reg, id);
        assert_eq!(s.has_keyword(new, &KeywordAbility::Haste), haste, "{card}");
        assert_eq!(counters(&s, id), 1, "it was not cast");
    }
    let mut s = turn_of(&reg, 0);
    let id = enters(&mut s, &reg, 0, "Rapid Augmenter");
    assert_eq!(settle(s, &reg, id).1, 0, "another creature, so not itself");
    let mut s = turn_of(&reg, 0);
    let id = has(&mut s, &reg, 0, "Rapid Augmenter");
    let elves = put(&mut s, &reg, 0, Zone::Hand(0), "Llanowar Elves");
    mana(&mut s, 0);
    let s = act(s, &reg, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == elves));
    let (s, fired) = play_until(s, &reg, id, |_| true);
    assert_eq!((fired, counters(&s, id)), (1, 0), "haste for the elves, and no counter");
}

/// Skulking Killer: "if that opponent controls no other creatures".
#[test]
fn the_killer_wants_a_creature_alone() {
    let reg = registry();
    for alone in [true, false] {
        let mut s = turn_of(&reg, 0);
        let bear = has(&mut s, &reg, 1, BEAR);
        has(&mut s, &reg, 0, BEAR);
        if !alone { has(&mut s, &reg, 1, BEAR); }
        let id = enters(&mut s, &reg, 0, "Skulking Killer");
        let (s, _) = settle(s, &reg, id);
        let left = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == 1).count();
        assert_eq!((left, s.objects.get(bear).is_none() && !alone), (if alone { 0 } else { 2 }, false));
    }
}
