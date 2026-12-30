// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jx: combat damage is dealt at once (CR 510.2), and damage from a
//! source with deathtouch destroys however it lands (CR 704.5h).
//!
//! Before, the attackers' damage was dealt first and each blocker's power
//! was read after it, so a blocker that an attacker with wither or infect
//! had just shrunk dealt less than it had assigned. And the deathtouch
//! state-based action asked for marked damage, which damage dealt as -1/-1
//! counters never is (CR 120.3d).
use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility as K;
use arcana_core::engine::step;
use arcana_core::events::{DamageTarget, GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

struct Cards { reg: CardRegistry, bears: CardId, mountain: CardId }

fn cards() -> Cards {
    let mut reg = CardRegistry::new();
    Cards {
        bears: arcana_cards::lea::grizzly_bears::register(&mut reg),
        mountain: arcana_cards::lea::mountain::register(&mut reg),
        reg,
    }
}

fn add(s: &mut GameState, c: &Cards, p: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        c.reg.get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.insert(0, id);
    }
    id
}

/// Player 0's first main phase, with ten Mountains in each library.
fn table(c: &Cards) -> GameState {
    let mut s = GameState::new(2, 20261226);
    s.turn.active_player = 0;
    s.turn.turn_number = 2;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..10 { add(&mut s, c, p, c.mountain, Zone::Library(p)); }
    }
    s
}

/// A Grizzly Bears made into a `p`/`t` with `keywords`, on the battlefield
/// since before this turn.
fn body(s: &mut GameState, c: &Cards, who: PlayerId, p: i32, t: i32, keywords: &[K]) -> ObjectId {
    let id = add(s, c, who, c.bears, Zone::Hand(who));
    let id = s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("entered");
    let o = s.objects.get_mut(id).unwrap();
    o.status.summoning_sick = false;
    o.characteristics.power = Some(PtValue::Fixed(p));
    o.characteristics.toughness = Some(PtValue::Fixed(t));
    o.characteristics.keywords.extend(keywords.iter().cloned());
    s.trigger_event_cursor = s.event_log.len();
    id
}

fn act(s: GameState, c: &Cards, pick: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, &c.reg);
    let chosen = legal.iter().find(|a| pick(a))
        .unwrap_or_else(|| panic!("no such action at {:?}: {legal:?}", s.turn.step)).clone();
    step(s, chosen, &c.reg).0
}

fn pass(s: GameState, c: &Cards) -> GameState { act(s, c, Action::is_pass) }

/// The attack and the blocks, up to the blockers being declared.
fn declare(
    s: GameState, c: &Cards, attackers: &[ObjectId], defending: DefendingEntity, pairs: &[(ObjectId, ObjectId)],
) -> GameState {
    let want: Vec<AttackerDeclaration> = attackers.iter()
        .map(|a| AttackerDeclaration { attacker: *a, defending }).collect();
    let s = pass(pass(s, c), c);
    let s = pass(pass(s, c), c);
    let s = act(s, c, |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want));
    let s = pass(pass(s, c), c);
    let blocks: Vec<BlockerDeclaration> = pairs.iter()
        .map(|&(blocker, blocking)| BlockerDeclaration { blocker, blocking }).collect();
    assert!(legal_actions(&s, &c.reg).iter().any(|a| matches!(a, Action::DeclareBlockers { .. })),
        "blocks are being declared");
    step(s, Action::DeclareBlockers { blockers: blocks }, &c.reg).0
}

/// Attack player 1 with `attackers`, block as `pairs` say (blocker,
/// attacker), and pass until combat is over.
fn fight(s: GameState, c: &Cards, attackers: &[ObjectId], pairs: &[(ObjectId, ObjectId)]) -> GameState {
    let mut s = declare(s, c, attackers, DefendingEntity::Player(1), pairs);
    for _ in 0..40 {
        if s.turn.phase == Phase::PostCombatMain && s.stack_is_empty() { return s; }
        // An attacker with two blockers has its damage divided: some to
        // each of them, if it has enough. The other tests hold for every
        // division.
        let divide = legal_actions(&s, &c.reg).into_iter().rev().filter_map(|a| match &a {
            Action::AssignCombatDamage { distributions } => {
                Some((distributions.iter().flat_map(|d| &d.distribution).filter(|(_, n)| *n > 0).count(), a))
            }
            _ => None,
        }).max_by_key(|(damaged, _)| *damaged);
        s = match divide { Some((_, a)) => act(s, c, |x| *x == a), None => pass(s, c) };
    }
    panic!("combat did not end");
}

fn alive(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone == Zone::Battlefield)
}

fn minus(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::MinusOneMinusOne)
}

/// CR 510.2. A 2/2 with wither is blocked by a 3/3. Both deal their damage
/// at once: the 3/3 deals 3 and kills the attacker, and is left a 1/1 with
/// two -1/-1 counters.
#[test]
fn a_blocker_deals_the_power_it_had_when_damage_was_dealt() {
    for keyword in [K::Wither, K::Infect] {
        let c = cards();
        let mut s = table(&c);
        let attacker = body(&mut s, &c, 0, 2, 2, std::slice::from_ref(&keyword));
        let blocker = body(&mut s, &c, 1, 3, 3, &[]);
        let s = fight(s, &c, &[attacker], &[(blocker, attacker)]);
        assert!(alive(&s, blocker), "{keyword:?}: the blocker lives as a 1/1");
        assert_eq!(minus(&s, blocker), 2, "{keyword:?}: with two -1/-1 counters");
        assert!(!alive(&s, attacker), "{keyword:?}: the attacker took 3 and died");
    }
}

/// The same with two blockers on one attacker: neither blocker's damage
/// waits for the counters the attacker puts on it.
#[test]
fn two_blockers_both_deal_their_full_power() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 2, 4, &[K::Wither]);
    let first = body(&mut s, &c, 1, 2, 2, &[]);
    let second = body(&mut s, &c, 1, 2, 2, &[]);
    let s = fight(s, &c, &[attacker], &[(first, attacker), (second, attacker)]);
    assert!(!alive(&s, attacker), "2 and 2 kill the 2/4");
}

/// The side that was already right: a blocker with wither and an attacker
/// without. The attacker deals its full power and takes the counters.
#[test]
fn an_attacker_deals_its_full_power_to_a_withering_blocker() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 3, 3, &[]);
    let blocker = body(&mut s, &c, 1, 2, 2, &[K::Wither]);
    let s = fight(s, &c, &[attacker], &[(blocker, attacker)]);
    assert!(!alive(&s, blocker));
    assert!(alive(&s, attacker));
    assert_eq!(minus(&s, attacker), 2);
}

/// CR 704.5h. A 1/1 with deathtouch and wither is blocked by a 4/4. Its
/// damage is one -1/-1 counter and no marked damage (CR 120.3d); the 4/4
/// was dealt damage by a source with deathtouch and is destroyed.
#[test]
fn deathtouch_damage_dealt_as_counters_destroys() {
    for keyword in [K::Wither, K::Infect] {
        let c = cards();
        let mut s = table(&c);
        let attacker = body(&mut s, &c, 0, 1, 1, &[K::Deathtouch, keyword.clone()]);
        let blocker = body(&mut s, &c, 1, 4, 4, &[]);
        let s = fight(s, &c, &[attacker], &[(blocker, attacker)]);
        assert!(!alive(&s, blocker), "{keyword:?}: the 4/4 is destroyed");
    }
}

/// Deathtouch destroys, so an indestructible creature keeps its counter
/// and stays (CR 702.12b).
#[test]
fn an_indestructible_creature_survives_deathtouch_counters() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 1, 1, &[K::Deathtouch, K::Wither]);
    let blocker = body(&mut s, &c, 1, 4, 4, &[K::Indestructible]);
    let s = fight(s, &c, &[attacker], &[(blocker, attacker)]);
    assert!(alive(&s, blocker));
    assert_eq!(minus(&s, blocker), 1);
}

/// Wither without deathtouch only shrinks: the 4/4 lives as a 3/3.
#[test]
fn wither_alone_does_not_destroy() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 1, 1, &[K::Wither]);
    let blocker = body(&mut s, &c, 1, 4, 4, &[]);
    let s = fight(s, &c, &[attacker], &[(blocker, attacker)]);
    assert!(alive(&s, blocker));
    assert_eq!(minus(&s, blocker), 1);
}

// --- lifelink --------------------------------------------------------------

/// Each life gain so far: who, and how much.
fn gains(s: &GameState) -> Vec<(PlayerId, u32)> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::LifeGained { player, amount } => Some((*player, *amount)),
        _ => None,
    }).collect()
}

/// How many things `source` dealt damage to.
fn hits(s: &GameState, source: ObjectId) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::DamageDealt { source: by, .. } if *by == source)).count()
}

/// CR 702.15b, 510.2: a creature with lifelink deals its combat damage at
/// once, so its controller gains life once, whatever it damaged.
#[test]
fn a_lifelinker_with_two_blockers_gains_life_once() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 4, 6, &[K::Lifelink]);
    let blockers = [0, 1].map(|_| body(&mut s, &c, 1, 1, 2, &[]));
    let s = fight(s, &c, &[attacker], &blockers.map(|b| (b, attacker)));
    assert_eq!(gains(&s), vec![(0, 4)]);
    assert_eq!(s.player(0).life, 24);
}

/// Trample over a blocker to the player, or to a planeswalker.
#[test]
fn a_lifelinker_that_tramples_over_gains_life_once() {
    for at_planeswalker in [false, true] {
        let c = cards();
        let mut s = table(&c);
        let attacker = body(&mut s, &c, 0, 5, 5, &[K::Lifelink, K::Trample]);
        let blockers = [0, 1].map(|_| body(&mut s, &c, 1, 1, 1, &[]));
        let defending = if at_planeswalker {
            let walker = body(&mut s, &c, 1, 0, 0, &[]);
            let o = s.objects.get_mut(walker).unwrap();
            o.characteristics.types = TypeLine::PLANESWALKER.into();
            (o.characteristics.power, o.characteristics.toughness) = (None, None);
            o.add_counters(CounterKind::Loyalty, 9);
            DefendingEntity::Planeswalker(walker)
        } else {
            DefendingEntity::Player(1)
        };
        // Lethal damage to each blocker, the rest over.
        let mut s = declare(s, &c, &[attacker], defending, &blockers.map(|b| (b, attacker)));
        while s.turn.step != Step::CombatDamage && s.turn.step != Step::CombatDamageRegular { s = pass(s, &c); }
        let spread = |a: &Action| matches!(a, Action::AssignCombatDamage { distributions }
            if distributions[0].distribution.iter().all(|&(_, n)| n == 1));
        let s = act(s, &c, spread);
        assert_eq!(hits(&s, attacker), 3, "two blockers and what it attacks");
        assert_eq!(gains(&s), vec![(0, 5)], "planeswalker: {at_planeswalker}");
    }
}

/// CR 510.4: damage dealt in two steps is gained twice, each time all of it.
#[test]
fn double_strike_gains_life_once_in_each_step() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 2, 6, &[K::Lifelink, K::DoubleStrike]);
    let blockers = [0, 1].map(|_| body(&mut s, &c, 1, 1, 4, &[]));
    let s = fight(s, &c, &[attacker], &blockers.map(|b| (b, attacker)));
    assert_eq!(hits(&s, attacker), 4);
    assert_eq!(gains(&s), vec![(0, 2), (0, 2)]);
}

/// First strike changes the step, not the count.
#[test]
fn first_strike_gains_life_once() {
    let c = cards();
    let mut s = table(&c);
    let attacker = body(&mut s, &c, 0, 2, 6, &[K::Lifelink, K::FirstStrike]);
    let blockers = [0, 1].map(|_| body(&mut s, &c, 1, 1, 4, &[]));
    let s = fight(s, &c, &[attacker], &blockers.map(|b| (b, attacker)));
    assert_eq!(hits(&s, attacker), 2);
    assert_eq!(gains(&s), vec![(0, 2)]);
}

/// CR 702.15e: each source is its own life gain, on both sides.
#[test]
fn each_lifelinker_gains_life_for_itself() {
    let c = cards();
    let mut s = table(&c);
    let attackers = [2, 3].map(|p| body(&mut s, &c, 0, p, 6, &[K::Lifelink]));
    let blocker = body(&mut s, &c, 1, 1, 6, &[K::Lifelink]);
    let s = fight(s, &c, &attackers, &[(blocker, attackers[1])]);
    assert_eq!(gains(&s), vec![(0, 2), (0, 3), (1, 1)]);
    assert_eq!((s.player(0).life, s.player(1).life), (25, 19));
}

/// CR 120.3f: damage to a battle is damage too.
#[test]
fn lifelink_counts_damage_to_a_battle() {
    let c = cards();
    let mut s = table(&c);
    let source = body(&mut s, &c, 0, 3, 3, &[K::Lifelink]);
    let battle = body(&mut s, &c, 1, 0, 0, &[]);
    let o = s.objects.get_mut(battle).unwrap();
    o.characteristics.types = TypeLine::BATTLE.into();
    o.add_counters(CounterKind::Defense, 5);
    s.deal_damage(source, DamageTarget::Object(battle), 3, true);
    assert_eq!(gains(&s), vec![(0, 3)]);
    assert_eq!(s.objects.get(battle).unwrap().count_counters(CounterKind::Defense), 2);
}
