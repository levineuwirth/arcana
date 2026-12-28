// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ns, part 1: "at end of combat" happens as the end of combat step
//! begins (CR 511.2), not at the end step and not as the attack or block
//! trigger resolves.
//!
//! A card that says it schedules a delayed ability for the end of the combat
//! it was made in. That ability acts once, on the object it was made for: a
//! creature that left the battlefield and came back is a new object
//! (CR 400.7), and "sacrifice it" is for the ability's controller to do, so
//! it does nothing to a creature another player has by then (CR 701.21a).
//! "If this creature attacked or blocked this combat" is about being
//! declared in this combat: true of a creature since removed from combat,
//! false in a later combat of the same turn that it sat out.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn sym(word: &str) -> arcana_core::types::SmallString {
    reg().interner().lookup(word).unwrap_or_else(|| panic!("nothing is named {word}"))
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// `name` on the battlefield of `player`, with `n` counters of `kind`.
fn with_counters(s: &mut GameState, player: PlayerId, name: &str, kind: CounterKind, n: u32) -> ObjectId {
    let id = put(s, player, Zone::Battlefield, name);
    Effect::AddCounters { target: id, kind, count: n }.execute(s);
    id
}

/// Player 0's first main phase. Each player has cards to draw.
fn board() -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    s
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Is this the answer that puts the first waiting trigger on the stack next?
fn first_trigger(a: &Action) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { pick: 0 }, .. })
}

/// Whoever has several triggers waiting puts them on the stack in the order
/// they are listed.
fn ordered(mut s: GameState) -> GameState {
    while legal_actions(&s, reg()).iter().any(first_trigger) {
        s = act(s, "the first trigger", first_trigger);
    }
    s
}

/// Players pass until the stack is empty or somebody is asked something
/// other than the order of their triggers.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..40 {
        s = ordered(s);
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

/// The game goes on, nobody attacking or blocking, until `done`.
fn until(mut s: GameState, what: &str, done: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..80 {
        if done(&s) { return s; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| a.is_pass())
            .or_else(|| legal.iter().find(|a| first_trigger(a)))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .unwrap_or_else(|| panic!("nothing to do in {:?}: {legal:?}", s.turn.step))
            .clone();
        s = step(s, action, reg()).0;
    }
    panic!("never {what}: {:?}", s.turn.step);
}

/// The active player attacks the other with `attackers`, and what that
/// triggers resolves.
fn attack(mut s: GameState, attackers: &[ObjectId]) -> GameState {
    let me = s.turn.active_player;
    let attackers: Vec<AttackerDeclaration> = attackers.iter()
        .map(|a| AttackerDeclaration { attacker: *a, defending: DefendingEntity::Player(1 - me) }).collect();
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            return resolve(step(s, Action::DeclareAttackers { attackers }, reg()).0);
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The defending player blocks `attacker` with `blocker`, and what that
/// triggers resolves.
fn block(mut s: GameState, blocker: ObjectId, attacker: ObjectId) -> GameState {
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) {
            let blockers = vec![BlockerDeclaration { blocker, blocking: attacker }];
            return resolve(step(s, Action::DeclareBlockers { blockers }, reg()).0);
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to block: {:?}", s.turn.step);
}

/// Combat damage has been dealt and the end of combat step has not begun.
fn damage_dealt(s: GameState) -> GameState {
    until(s, "got to combat damage", |s| s.turn.step == Step::CombatDamageRegular)
}

/// The end of combat step has begun: what triggers then is on the stack.
fn end_of_combat_begins(s: GameState) -> GameState {
    ordered(until(s, "got to the end of combat", |s| s.turn.step == Step::EndCombat))
}

/// The end of combat step has begun and what triggered then has resolved.
fn end_of_combat(s: GameState) -> GameState {
    let s = resolve(end_of_combat_begins(s));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "the end of combat step settled");
    assert_eq!(s.turn.step, Step::EndCombat);
    s
}

const ZONES: [Zone; 8] = [
    Zone::Battlefield, Zone::Hand(0), Zone::Hand(1), Zone::Graveyard(0), Zone::Graveyard(1),
    Zone::Library(0), Zone::Library(1), Zone::Exile,
];

fn named_in(s: &GameState, zone: Zone, name: &str) -> Vec<ObjectId> {
    let name = sym(name);
    s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).map(|o| o.id).collect()
}

/// The zone the one card named `name` is in.
fn zone_of(s: &GameState, name: &str) -> Zone {
    let found: Vec<Zone> = ZONES.into_iter().filter(|z| !named_in(s, *z, name).is_empty()).collect();
    assert_eq!(found.len(), 1, "{name} is in {found:?}");
    found[0]
}

fn on_battlefield(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn counters(s: &GameState, id: ObjectId, kind: CounterKind) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(kind))
}

fn named_kind(word: &str) -> CounterKind { CounterKind::Named(sym(word)) }

/// The permanent leaves the battlefield and comes straight back: a new object.
fn flicker(s: &mut GameState, id: ObjectId, name: &str) -> ObjectId {
    Effect::ExilePermanent { target: id }.execute(s);
    let exiled = named_in(s, Zone::Exile, name);
    assert_eq!(exiled.len(), 1, "{name} was exiled");
    Effect::ReturnFromExileToBattlefield { target: exiled[0] }.execute(s);
    let back = named_in(s, Zone::Battlefield, name);
    assert_eq!(back.len(), 1, "{name} came back");
    assert_ne!(back[0], id, "as a new object");
    back[0]
}

fn sacrifices(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::Sacrifice { .. })).count()
}

// ---- the four the end of combat asks for ----------------------------------

/// An extra combat phase in the same turn. Clockwork Beetle and Mardu
/// Blazebringer attack in the first: each delayed ability waits for that
/// combat's end, not for the turn's last combat or the end step, and happens
/// once. Clockwork Beast attacked in the first combat and stays home in the
/// second: "this combat" is the first only.
#[test]
fn a_delayed_ability_belongs_to_the_combat_it_was_made_in() {
    let mut s = board();
    let beetle = with_counters(&mut s, 0, "Clockwork Beetle", CounterKind::PlusOnePlusOne, 2);
    let blazebringer = put(&mut s, 0, Zone::Battlefield, "Mardu Blazebringer");
    let beast = with_counters(&mut s, 0, "Clockwork Beast", named_kind("+1/+0"), 7);
    let count = |s: &GameState| (
        counters(s, beetle, CounterKind::PlusOnePlusOne),
        on_battlefield(s, blazebringer),
        counters(s, beast, named_kind("+1/+0")),
    );
    s.turn.queue_extra_combat();

    let s = damage_dealt(attack(s, &[beetle, blazebringer, beast]));
    assert_eq!(count(&s), (2, true, 7), "nothing yet as combat damage is dealt");
    assert_eq!(s.delayed_triggers.len(), 2, "the Beetle's and the Blazebringer's");

    let s = end_of_combat_begins(s);
    assert_eq!(s.stack.len(), 3, "both delayed abilities and the Beast's own trigger");
    let s = end_of_combat(s);
    assert_eq!(count(&s), (1, false, 6), "at the end of the first combat");
    assert!(s.delayed_triggers.is_empty(), "each was for this one end of combat");

    let s = until(s, "began the second combat", |s| s.turn.step == Step::BeginCombat);
    assert_eq!(s.turn.phase, Phase::Combat);
    assert!(!s.attacked_this_combat(beast), "a new combat: nobody has attacked in it");
    let s = end_of_combat_begins(s);
    assert!(s.stack.is_empty(), "nothing waits for the second end of combat, and the Beast sat this one out");
    let s = until(s, "got to the second main phase", |s| s.turn.phase == Phase::PostCombatMain);
    let s = until(s, "got to the end step", |s| s.turn.step == Step::End);
    assert_eq!((counters(&s, beetle, CounterKind::PlusOnePlusOne), counters(&s, beast, named_kind("+1/+0"))), (1, 6),
        "once each, and not again at the end step");
}

/// A creature that left the battlefield and came back before the end of
/// combat is a new object: the delayed ability made for the old one does
/// nothing to it. Mardu Blazebringer is not sacrificed, Clockwork Beetle
/// keeps its counters, and the creature Kaijin of the Vanishing Touch
/// blocked stays on the battlefield.
#[test]
fn a_creature_that_left_and_came_back_is_not_touched() {
    let mut s = board();
    let blazebringer = put(&mut s, 0, Zone::Battlefield, "Mardu Blazebringer");
    let beetle = with_counters(&mut s, 0, "Clockwork Beetle", CounterKind::PlusOnePlusOne, 2);
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let kaijin = put(&mut s, 1, Zone::Battlefield, "Kaijin of the Vanishing Touch");
    let mut s = block(attack(s, &[blazebringer, beetle, giant]), kaijin, giant);
    assert_eq!(s.delayed_triggers.len(), 3, "one for each");

    let blazebringer = flicker(&mut s, blazebringer, "Mardu Blazebringer");
    let beetle = flicker(&mut s, beetle, "Clockwork Beetle");
    let giant = flicker(&mut s, giant, "Hill Giant");
    let had = counters(&s, beetle, CounterKind::PlusOnePlusOne);
    assert!(had > 0, "the Beetle came back with its counters");

    let s = end_of_combat_begins(s);
    assert_eq!(s.stack.len(), 3, "the three delayed abilities still trigger");
    let s = end_of_combat(s);
    assert!(on_battlefield(&s, blazebringer), "the new Blazebringer is not sacrificed");
    assert_eq!(counters(&s, beetle, CounterKind::PlusOnePlusOne), had, "the new Beetle keeps its counters");
    assert!(on_battlefield(&s, giant), "the new Hill Giant is not returned");
    assert_eq!(sacrifices(&s), 0);
    assert!(named_in(&s, Zone::Hand(0), "Hill Giant").is_empty());
}

/// "Sacrifice it" does nothing when the ability's controller no longer
/// controls the creature. Player 1 takes Mardu Blazebringer and Time
/// Elemental after they attacked: neither is sacrificed, and Time Elemental
/// still deals its 5 damage to the player whose ability it is. Basalt Golem
/// says "that creature's controller sacrifices it", which follows the
/// creature to its new controller.
#[test]
fn sacrifice_it_is_only_for_the_player_who_still_controls_it() {
    let mut s = board();
    let blazebringer = put(&mut s, 0, Zone::Battlefield, "Mardu Blazebringer");
    let elemental = put(&mut s, 0, Zone::Battlefield, "Time Elemental");
    let golem = put(&mut s, 0, Zone::Battlefield, "Basalt Golem");
    let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let mut s = block(attack(s, &[blazebringer, elemental, golem]), giant, golem);
    assert_eq!(s.delayed_triggers.len(), 3);
    for id in [blazebringer, elemental] {
        Effect::ChangeControl { target: id, new_controller: 1 }.execute(&mut s);
        assert_eq!(s.objects.get(id).unwrap().controller, 1, "player 1 has it now");
    }
    Effect::ChangeControl { target: giant, new_controller: 0 }.execute(&mut s);
    let life = s.player(0).life;

    let s = end_of_combat_begins(s);
    assert_eq!(s.stack.len(), 3);
    let s = end_of_combat(s);
    assert!(on_battlefield(&s, blazebringer), "player 0 can't sacrifice player 1's Blazebringer");
    assert!(on_battlefield(&s, elemental), "nor the Time Elemental");
    assert_eq!(s.objects.get(blazebringer).unwrap().controller, 1);
    assert_eq!(s.player(0).life, life - 5, "it still deals 5 damage to the ability's controller");
    assert_eq!(zone_of(&s, "Hill Giant"), Zone::Graveyard(1), "its controller, now player 0, sacrificed it");
    assert_eq!(sacrifices(&s), 1, "the Hill Giant only");
}

/// The same creatures when nobody takes them: sacrificed at end of combat.
#[test]
fn sacrifice_it_happens_for_the_player_who_controls_it() {
    let mut s = board();
    let blazebringer = put(&mut s, 0, Zone::Battlefield, "Mardu Blazebringer");
    let elemental = put(&mut s, 0, Zone::Battlefield, "Time Elemental");
    let life = s.player(0).life;
    let s = damage_dealt(attack(s, &[blazebringer, elemental]));
    assert!(on_battlefield(&s, blazebringer) && on_battlefield(&s, elemental));
    assert_eq!(s.player(0).life, life, "no damage from Time Elemental before the end of combat");
    let s = end_of_combat(s);
    assert_eq!(zone_of(&s, "Mardu Blazebringer"), Zone::Graveyard(0));
    assert_eq!(zone_of(&s, "Time Elemental"), Zone::Graveyard(0));
    assert_eq!(sacrifices(&s), 2);
    assert_eq!(s.player(0).life, life - 5);
}

/// Frostweb Spider gets its counter only for blocking a creature with
/// flying, and only at end of combat. Blocking a creature without flying, or
/// being blocked by one with flying, gives it nothing.
#[test]
fn frostweb_spider_grows_only_for_blocking_a_creature_with_flying() {
    for (attacker, flies) in [("Wind Drake", true), ("Grizzly Bears", false)] {
        let mut s = board();
        let attacker_id = put(&mut s, 0, Zone::Battlefield, attacker);
        let spider = put(&mut s, 1, Zone::Battlefield, "Frostweb Spider");
        let s = damage_dealt(block(attack(s, &[attacker_id]), spider, attacker_id));
        assert_eq!(s.delayed_triggers.len(), flies as usize, "blocking {attacker}");
        assert_eq!(counters(&s, spider, CounterKind::PlusOnePlusOne), 0, "no counter before the end of combat");
        let s = end_of_combat(s);
        assert_eq!(counters(&s, spider, CounterKind::PlusOnePlusOne), flies as u32, "after blocking {attacker}");
    }
    let mut s = board();
    let spider = put(&mut s, 0, Zone::Battlefield, "Frostweb Spider");
    let drake = put(&mut s, 1, Zone::Battlefield, "Wind Drake");
    let s = block(attack(s, &[spider]), drake, spider);
    assert!(s.delayed_triggers.is_empty(), "blocked by a creature with flying is not blocking one");
    assert_eq!(counters(&end_of_combat(s), spider, CounterKind::PlusOnePlusOne), 0);
}

// ---- "if this creature attacked or blocked this combat" --------------------

/// Each Clockwork creature loses a +1/+0 counter at the end of a combat it
/// was declared in as an attacker or a blocker, also when it has been
/// removed from that combat since, and keeps them when it stayed home.
#[test]
fn a_clockwork_creature_loses_a_counter_only_for_a_combat_it_fought_in() {
    for (name, word) in [
        ("Clockwork Beast", "+1/+0"), ("Clockwork Steed", "+1/+0"),
        ("Clockwork Avian", "p1p0"), ("Clockwork Swarm", "+1/+0"),
    ] {
        let kind = named_kind(word);
        // It stays home while Grizzly Bears attacks.
        let mut s = board();
        let it = with_counters(&mut s, 0, name, kind, 4);
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        let s = end_of_combat_begins(attack(s, &[bears]));
        assert!(s.stack.is_empty(), "{name} stayed home: its ability does not trigger");
        assert_eq!(counters(&s, it, kind), 4, "{name} stayed home");

        // It attacks and is then removed from combat.
        let mut s = board();
        let it = with_counters(&mut s, 0, name, kind, 4);
        let mut s = attack(s, &[it]);
        s.remove_from_combat(it);
        assert!(!s.combat.as_ref().unwrap().is_attacker(it), "{name} is out of combat");
        let s = end_of_combat_begins(s);
        assert_eq!(s.stack.len(), 1, "{name} attacked this combat all the same");
        assert_eq!(counters(&end_of_combat(s), it, kind), 3, "{name} attacked");

        // It blocks.
        let mut s = board();
        let raiders = put(&mut s, 0, Zone::Battlefield, "Mons's Goblin Raiders");
        let it = with_counters(&mut s, 1, name, kind, 4);
        let s = damage_dealt(block(attack(s, &[raiders]), it, raiders));
        assert_eq!(counters(&s, it, kind), 4, "{name} keeps it through combat damage");
        assert_eq!(counters(&end_of_combat(s), it, kind), 3, "{name} blocked");
    }
}

/// Kytheon transforms only when he and at least two other creatures were
/// declared as attackers in this combat.
#[test]
fn kytheon_needs_himself_and_two_others_to_have_attacked() {
    let name = "Kytheon, Hero of Akros";
    for (kytheon_attacks, others, transforms) in [(true, 1, false), (true, 2, true), (false, 3, false)] {
        let mut s = board();
        let kytheon = put(&mut s, 0, Zone::Battlefield, name);
        let mut attackers: Vec<ObjectId> = (0..others).map(|_| put(&mut s, 0, Zone::Battlefield, "Grizzly Bears")).collect();
        if kytheon_attacks { attackers.push(kytheon); }
        let s = end_of_combat_begins(attack(s, &attackers));
        assert_eq!(s.stack.len(), transforms as usize, "Kytheon attacking: {kytheon_attacks}, with {others}");
        let s = end_of_combat(s);
        assert_eq!(s.objects.get(kytheon).unwrap().status.transformed, transforms,
            "Kytheon attacking: {kytheon_attacks}, with {others}");
    }
}

// ---- the cards, one by one --------------------------------------------------

/// The cards that say what happens to themselves "at end of combat" when
/// they attack: each is still on the battlefield once combat damage has been
/// dealt, and where its text sends it once the end of combat step has begun.
#[test]
fn an_attacker_meets_its_end_at_end_of_combat() {
    for (name, ends) in [
        ("Quicksilver Behemoth", Zone::Hand(0)),
        ("Phantom Whelp", Zone::Hand(0)),
        ("Windscouter", Zone::Hand(0)),
        ("Mardu Blazebringer", Zone::Graveyard(0)),
        ("Fog Elemental", Zone::Graveyard(0)),
        ("Crumbling Colossus", Zone::Graveyard(0)),
        ("Runaway Carriage", Zone::Graveyard(0)),
        ("Dorothea, Vengeful Victim", Zone::Graveyard(0)),
        ("Ceremonial Guard", Zone::Graveyard(0)),
        ("Vebulid", Zone::Graveyard(0)),
        ("Saprazzan Outrigger", Zone::Library(0)),
        ("Time Elemental", Zone::Graveyard(0)),
    ] {
        let mut s = board();
        let it = with_counters(&mut s, 0, name, CounterKind::PlusOnePlusOne, (name == "Vebulid") as u32);
        let s = damage_dealt(attack(s, &[it]));
        assert!(on_battlefield(&s, it), "{name} is there as combat damage is dealt");
        assert_eq!(s.delayed_triggers.len(), 1, "{name}");
        let s = end_of_combat(s);
        assert_eq!(zone_of(&s, name), ends, "{name}");
        if ends == Zone::Library(0) {
            assert_eq!(s.player(0).library_top_to_bottom.first().copied(), named_in(&s, ends, name).first().copied(),
                "{name} is on top");
        }
        assert!(s.delayed_triggers.is_empty());
    }
}

/// The same for the ones that block. Ceremonial Guard, Saprazzan Outrigger
/// and Time Elemental did nothing when they blocked before.
#[test]
fn a_blocker_meets_its_end_at_end_of_combat() {
    for (name, ends) in [
        ("Wall of Junk", Zone::Hand(1)),
        ("Stoic Ephemera", Zone::Graveyard(1)),
        ("Cinder Wall", Zone::Graveyard(1)),
        ("Ceremonial Guard", Zone::Graveyard(1)),
        ("Saprazzan Outrigger", Zone::Library(1)),
        ("Time Elemental", Zone::Graveyard(1)),
        ("Quicksilver Behemoth", Zone::Hand(1)),
        ("Mardu Blazebringer", Zone::Graveyard(1)),
    ] {
        let mut s = board();
        let raiders = put(&mut s, 0, Zone::Battlefield, "Mons's Goblin Raiders");
        let it = put(&mut s, 1, Zone::Battlefield, name);
        let s = damage_dealt(block(attack(s, &[raiders]), it, raiders));
        assert!(on_battlefield(&s, it), "{name} is there as combat damage is dealt");
        assert_eq!(s.delayed_triggers.len(), 1, "{name}");
        assert_eq!(zone_of(&end_of_combat(s), name), ends, "{name}");
    }
}

/// "Destroy it at end of combat" is a destruction: an indestructible Cinder
/// Wall stays, where a sacrifice would have taken it.
#[test]
fn destroy_it_at_end_of_combat_is_a_destruction() {
    let mut s = board();
    let raiders = put(&mut s, 0, Zone::Battlefield, "Mons's Goblin Raiders");
    let wall = put(&mut s, 1, Zone::Battlefield, "Cinder Wall");
    s.objects.get_mut(wall).unwrap().characteristics.keywords.push(KeywordAbility::Indestructible);
    let s = end_of_combat_begins(block(attack(s, &[raiders]), wall, raiders));
    assert_eq!(s.stack.len(), 1, "the delayed ability");
    let s = end_of_combat(s);
    assert!(on_battlefield(&s, wall), "indestructible");
    assert_eq!(sacrifices(&s), 0);
}

/// Arrogant Bloodlord is destroyed at end of combat after being blocked by a
/// creature with power 1 or less, and not after being blocked by a bigger one.
#[test]
fn arrogant_bloodlord_dies_at_end_of_combat_to_a_small_blocker() {
    for (blocker, dies) in [("Mons's Goblin Raiders", true), ("Grizzly Bears", false)] {
        let mut s = board();
        let bloodlord = put(&mut s, 0, Zone::Battlefield, "Arrogant Bloodlord");
        let blocker_id = put(&mut s, 1, Zone::Battlefield, blocker);
        let s = damage_dealt(block(attack(s, &[bloodlord]), blocker_id, bloodlord));
        assert!(on_battlefield(&s, bloodlord), "there as combat damage is dealt");
        assert_eq!(on_battlefield(&end_of_combat(s), bloodlord), !dies, "blocked by {blocker}");
    }
}

/// The cards that take a counter off or put one on themselves at end of
/// combat: the count holds through combat damage and moves by one after.
#[test]
fn a_counter_moves_at_end_of_combat() {
    for (name, kind, starts, ends) in [
        ("Clockwork Condor", CounterKind::PlusOnePlusOne, 3, 2),
        ("Clockwork Beetle", CounterKind::PlusOnePlusOne, 2, 1),
        ("Clockwork Dragon", CounterKind::PlusOnePlusOne, 6, 5),
        ("Clockwork Vorrac", CounterKind::PlusOnePlusOne, 4, 3),
        ("Wicker Warcrawler", CounterKind::MinusOneMinusOne, 0, 1),
    ] {
        let mut s = board();
        let it = with_counters(&mut s, 0, name, kind, starts);
        let s = damage_dealt(attack(s, &[it]));
        assert_eq!(counters(&s, it, kind), starts, "{name} as combat damage is dealt");
        assert_eq!(counters(&end_of_combat(s), it, kind), ends, "{name} attacked");

        // Blocking a 0/1, so that a smaller Beetle is not also a dead one.
        let mut s = board();
        let kobolds = put(&mut s, 0, Zone::Battlefield, "Kobolds of Kher Keep");
        let it = with_counters(&mut s, 1, name, kind, starts);
        let s = damage_dealt(block(attack(s, &[kobolds]), it, kobolds));
        assert_eq!(counters(&s, it, kind), starts, "{name} as combat damage is dealt");
        assert_eq!(counters(&end_of_combat(s), it, kind), ends, "{name} blocked");
    }
}

/// The cards that act on the other creature in the block. The creature
/// belongs to the other player, and the delayed ability still reaches it:
/// returned to its owner's hand, or destroyed, at end of combat.
#[test]
fn the_other_creature_meets_its_end_at_end_of_combat() {
    for (name, ends) in [
        ("Kaijin of the Vanishing Touch", Zone::Hand(0)),
        ("Aether Membrane", Zone::Hand(0)),
        ("Wall of Tears", Zone::Hand(0)),
        ("Venomous Dragonfly", Zone::Graveyard(0)),
        ("Cockatrice", Zone::Graveyard(0)),
    ] {
        let mut s = board();
        let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
        let it = put(&mut s, 1, Zone::Battlefield, name);
        let s = damage_dealt(block(attack(s, &[giant]), it, giant));
        assert!(on_battlefield(&s, giant), "blocked by {name}: there as combat damage is dealt");
        assert_eq!(zone_of(&end_of_combat(s), "Hill Giant"), ends, "blocked by {name}");
    }
    // Basalt Golem: the creature that blocked it is sacrificed by its controller.
    let mut s = board();
    let golem = put(&mut s, 0, Zone::Battlefield, "Basalt Golem");
    let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let s = damage_dealt(block(attack(s, &[golem]), giant, golem));
    assert!(on_battlefield(&s, giant));
    let s = end_of_combat(s);
    assert_eq!((zone_of(&s, "Hill Giant"), sacrifices(&s)), (Zone::Graveyard(1), 1));
}

/// Geist of Saint Traft's Angel is exiled at end of combat, after it has
/// dealt its damage.
#[test]
fn geist_of_saint_trafts_angel_is_exiled_at_end_of_combat() {
    let mut s = board();
    let geist = put(&mut s, 0, Zone::Battlefield, "Geist of Saint Traft");
    let life = s.player(1).life;
    let s = damage_dealt(attack(s, &[geist]));
    let angels = named_in(&s, Zone::Battlefield, "Angel");
    assert_eq!(angels.len(), 1, "the Angel is there as combat damage is dealt");
    assert_eq!(s.player(1).life, life - 6, "2 from the Geist and 4 from the Angel");
    let s = end_of_combat(s);
    assert!(ZONES.into_iter().all(|z| named_in(&s, z, "Angel").is_empty()), "the token was exiled and is gone");
    assert!(on_battlefield(&s, geist));
}

/// The targets an answer chooses, if it chooses targets.
fn chosen(a: &Action) -> Option<&[TargetChoice]> {
    match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
            Some(&selection.targets),
        _ => None,
    }
}

/// Scrappy Bruiser targets an attacking creature only, and that creature
/// goes back to its owner's hand at end of combat, not as the trigger
/// resolves.
#[test]
fn scrappy_bruiser_returns_an_attacking_creature_at_end_of_combat() {
    let mut s = board();
    let bruiser = put(&mut s, 0, Zone::Battlefield, "Scrappy Bruiser");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let home = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let theirs = put(&mut s, 1, Zone::Battlefield, "Wind Drake");
    let s = attack(s, &[bruiser, bears]);
    let offered: Vec<TargetChoice> = legal_actions(&s, reg()).iter()
        .filter_map(|a| chosen(a)).flatten().cloned().collect();
    assert!(offered.contains(&TargetChoice::Object(bears)) && offered.contains(&TargetChoice::Object(bruiser)),
        "the attackers are offered: {offered:?}");
    assert!(!offered.contains(&TargetChoice::Object(home)) && !offered.contains(&TargetChoice::Object(theirs)),
        "a creature that isn't attacking is not: {offered:?}");
    let s = resolve(act(s, "the Bears as the target", |a| chosen(a) == Some(&[TargetChoice::Object(bears)])));
    let s = damage_dealt(s);
    assert!(on_battlefield(&s, bears), "the Bears deals its damage first");
    assert_eq!(zone_of(&end_of_combat(s), "Grizzly Bears"), Zone::Hand(0));
}

/// Fickle Efreet's coin is flipped at end of combat.
#[test]
fn fickle_efreet_flips_at_end_of_combat() {
    let flips = |s: &GameState| -> Vec<bool> {
        s.event_log.iter().filter_map(|e| match e {
            GameEvent::CoinFlipped { won, .. } => Some(*won),
            _ => None,
        }).collect()
    };
    let mut s = board();
    let efreet = put(&mut s, 0, Zone::Battlefield, "Fickle Efreet");
    let s = damage_dealt(attack(s, &[efreet]));
    assert!(flips(&s).is_empty(), "no flip before the end of combat");
    let s = end_of_combat(s);
    let flipped = flips(&s);
    assert_eq!(flipped.len(), 1, "one flip");
    assert_eq!(s.objects.get(efreet).unwrap().controller, if flipped[0] { 0 } else { 1 },
        "an opponent has it after a lost flip");
}

/// Slicer's back face converts at the end of the combat in which it dealt
/// combat damage to a player, and stays as it is until then.
#[test]
fn slicer_converts_at_end_of_combat() {
    let mut s = board();
    let slicer = put(&mut s, 0, Zone::Battlefield, "Slicer, Hired Muscle");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    Effect::Transform { target: slicer }.execute(&mut s);
    assert!(s.objects.get(slicer).unwrap().status.transformed, "the back face is up");
    let mut s = damage_dealt(attack(s, &[bears]));
    s.deal_damage(slicer, DamageTarget::Player(1), 3, true);
    let s = resolve(act(s, "a pass", |a| a.is_pass()));
    assert_eq!(s.turn.step, Step::CombatDamageRegular);
    assert_eq!(s.delayed_triggers.len(), 1, "the conversion waits");
    assert!(s.objects.get(slicer).unwrap().status.transformed, "still the back face");
    let s = end_of_combat(s);
    assert!(!s.objects.get(slicer).unwrap().status.transformed, "converted at end of combat");
}

// ---- the same rule at the end step ------------------------------------------

/// `player` has exactly this mana.
fn mana(s: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for c in colors { s.player_mut(player).mana_pool.add(ManaUnit::plain(*c, NULL_OBJECT_ID)); }
}

/// `id`'s controller activates its one ability, and it resolves.
fn activate(s: GameState, id: ObjectId) -> GameState {
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source, .. } if *source == id)))
}

fn end_step(s: GameState) -> GameState {
    let s = resolve(until(s, "got to the end step", |s| s.turn.step == Step::End));
    assert!(s.stack.is_empty() && s.pending_choice.is_none());
    s
}

/// The delayed action's own word, at the next end step. Pyric Salamander
/// says "sacrifice this creature": nothing happens once player 1 has it.
/// Goblin Ski Patrol says "its controller sacrifices it": player 1 does.
/// Crazed Armodon says "destroy": it goes whoever has it, and stays when it
/// is indestructible.
#[test]
fn sacrifice_destroy_and_its_controller_sacrifices_are_three_things() {
    for (name, cost, taken, indestructible, stays) in [
        ("Pyric Salamander", &[ManaColor::Red][..], false, false, false),
        ("Pyric Salamander", &[ManaColor::Red][..], true, false, true),
        ("Goblin Ski Patrol", &[ManaColor::Colorless, ManaColor::Red][..], false, false, false),
        ("Goblin Ski Patrol", &[ManaColor::Colorless, ManaColor::Red][..], true, false, false),
        ("Crazed Armodon", &[ManaColor::Green][..], false, false, false),
        ("Crazed Armodon", &[ManaColor::Green][..], true, false, false),
        ("Crazed Armodon", &[ManaColor::Green][..], false, true, true),
    ] {
        let mut s = board();
        let it = put(&mut s, 0, Zone::Battlefield, name);
        mana(&mut s, 0, cost);
        let mut s = activate(s, it);
        assert_eq!(s.delayed_triggers.len(), 1, "{name}");
        if taken { Effect::ChangeControl { target: it, new_controller: 1 }.execute(&mut s); }
        if indestructible {
            s.objects.get_mut(it).unwrap().characteristics.keywords.push(KeywordAbility::Indestructible);
        }
        let s = end_step(s);
        assert_eq!(on_battlefield(&s, it), stays, "{name}, taken: {taken}, indestructible: {indestructible}");
    }
}
