// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A continuous effect keeps its own controller (A1.5lz).
//!
//! An effect whose filter says "you" or "your opponents" used to ask its
//! source who that was. A spell that has resolved is a new object in the
//! graveyard (CR 400.7), and a permanent may be sacrificed for the ability
//! that made the effect, so the effect of either answered for nobody and did
//! nothing: "creatures can't block this turn" stopped no block once the spell
//! had left the stack. The effect is now the player's who controlled the
//! spell or ability as it resolved ([`GameState::effect_controller`]).
//!
//! Each spell is cast and resolved, never read from its effect function: the
//! fault is in what happens after the spell has gone. Each is cast from
//! both seats, since "your opponents" is the caster's.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::layers::{ContinuousEffect, ContinuousEffectKind, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId, SmallString, SubtypeSet};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// The main phase of `me`, who has Grizzly Bears, as the other player has.
/// Each has three cards to draw.
fn board(me: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    let mine = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
    let theirs = put(&mut s, 1 - me, Zone::Battlefield, "Grizzly Bears");
    (s, mine, theirs)
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Exactly the mana of `cost`, in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, cost: &str) {
    for pip in &ManaCost::parse(cost).expect("a cost").components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, *n),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Green) => (ManaColor::Green, 1),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            other => panic!("not paid for here: {other:?}"),
        };
        for _ in 0..n { s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// Players pass until the stack is empty or somebody is asked something.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..20 {
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

/// `me` casts `name` from hand at `at`, and it resolves: the card is in the
/// graveyard as a new object by the time anything is asked of its effect.
fn cast(mut s: GameState, me: PlayerId, name: &str, cost: &str, at: &[TargetChoice]) -> GameState {
    let spell = put(&mut s, me, Zone::Hand(me), name);
    let printed = s.objects.get(spell).unwrap().characteristics.name;
    pay_for(&mut s, me, cost);
    let s = resolve(act(s, "the spell", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == at)));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name} resolved");
    assert!(s.objects.get(spell).is_none(), "{name} left the stack as a new object");
    assert!(s.objects.objects_in_zone(Zone::Graveyard(me)).any(|o| o.characteristics.name == printed),
        "{name} is in its caster's graveyard");
    s
}

/// From the main phase of `me`: `me` attacks the other player with `attacker`.
fn attack(mut s: GameState, me: PlayerId, attacker: ObjectId) -> GameState {
    let want = vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1 - me) }];
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            return act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want));
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

fn sorted(mut ids: Vec<ObjectId>) -> Vec<ObjectId> {
    ids.sort();
    ids.dedup();
    ids
}

/// The creatures the active player is offered as attackers of anything.
fn attackers_offered(mut s: GameState) -> Vec<ObjectId> {
    for _ in 0..20 {
        let offered: Vec<Vec<ObjectId>> = legal_actions(&s, reg()).into_iter().filter_map(|a| match a {
            Action::DeclareAttackers { attackers } => Some(attackers.iter().map(|a| a.attacker).collect()),
            _ => None,
        }).collect();
        if !offered.is_empty() { return sorted(offered.into_iter().flatten().collect()); }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The creatures the defending player is offered as blockers of anything.
fn blockers_offered(mut s: GameState) -> Vec<ObjectId> {
    for _ in 0..20 {
        let offered: Vec<Vec<ObjectId>> = legal_actions(&s, reg()).into_iter().filter_map(|a| match a {
            Action::DeclareBlockers { blockers } => Some(blockers.iter().map(|b| b.blocker).collect()),
            _ => None,
        }).collect();
        if !offered.is_empty() { return sorted(offered.into_iter().flatten().collect()); }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to block: {:?}", s.turn.step);
}

/// The game goes on, nobody attacking or blocking, until the next turn has
/// begun: this turn's cleanup step is over (CR 514.2).
fn next_turn(mut s: GameState) -> GameState {
    let turn = s.turn.turn_number;
    for _ in 0..60 {
        if s.turn.turn_number != turn { return s; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| a.is_pass())
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .unwrap_or_else(|| panic!("nothing to do in {:?}: {legal:?}", s.turn.step))
            .clone();
        s = step(s, action, reg()).0;
    }
    panic!("the turn never ended: {:?}", s.turn.step);
}

fn coward() -> SmallString {
    reg().interner().lookup("Coward").expect("Coward is a creature type")
}

fn is_coward(s: &GameState, id: ObjectId) -> bool {
    s.compute_characteristics(id).expect("on the battlefield").subtypes.0.contains(&coward())
}

fn make_coward(s: &mut GameState, id: ObjectId) {
    let mut cowards = SubtypeSet::default();
    cowards.0.insert(coward());
    s.add_continuous_effect(ContinuousEffect::add_subtypes(NULL_OBJECT_ID, id, cowards, Duration::Permanent));
}

/// What a spell's "can't block this turn" names.
#[derive(Clone, Copy, Debug)]
enum Names {
    /// "Creatures your opponents control", and "creatures target player
    /// controls" aimed at the other player.
    Theirs,
    /// "Creatures target player controls", aimed at the caster.
    Mine,
    /// "Creatures without flying".
    Grounded,
    /// "Cowards".
    Cowards,
}

impl Names {
    /// The one of four expectations that is this spell's.
    fn of<T>(self, theirs: T, mine: T, grounded: T, cowards: T) -> T {
        match self {
            Names::Theirs => theirs,
            Names::Mine => mine,
            Names::Grounded => grounded,
            Names::Cowards => cowards,
        }
    }
}

/// The six spells whose "can't block this turn" is a rule for the turn, and
/// Ember Gale aimed each way.
const SPELLS: [(&str, &str, Names); 7] = [
    ("Cosmotronic Wave", "{3}{R}", Names::Theirs),
    ("Hazardous Blast", "{3}{R}", Names::Theirs),
    ("Ember Gale", "{3}{R}", Names::Theirs),
    ("Ember Gale", "{3}{R}", Names::Mine),
    ("Tectonic Rift", "{3}{R}", Names::Grounded),
    ("Fire of Orthanc", "{3}{R}", Names::Grounded),
    ("Pyrophobia", "{1}{R}", Names::Cowards),
];

/// A game in which `me` has cast one of [`SPELLS`] and it has resolved.
#[derive(Clone)]
struct Cast {
    s: GameState,
    me: PlayerId,
    /// Grizzly Bears of the caster's, to attack with.
    attacker: ObjectId,
    /// More Grizzly Bears of the caster's.
    mine: ObjectId,
    /// Grizzly Bears of the other player's; a Coward for Pyrophobia.
    theirs: ObjectId,
    /// Storm Crow of the other player's, with flying.
    crow: ObjectId,
}

fn cast_one(name: &str, cost: &str, names: Names, me: PlayerId) -> Cast {
    let you = 1 - me;
    let (mut s, mine, theirs) = board(me);
    let attacker = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
    let crow = put(&mut s, you, Zone::Battlefield, "Storm Crow");
    let at = match (name, names) {
        (_, Names::Theirs) if name == "Ember Gale" => vec![TargetChoice::Player(you)],
        (_, Names::Mine) => vec![TargetChoice::Player(me)],
        (_, Names::Theirs) => Vec::new(),
        (_, Names::Grounded) => vec![TargetChoice::Object(put(&mut s, you, Zone::Battlefield, "Forest"))],
        // Pyrophobia's three damage goes to a creature that plays no other part.
        (_, Names::Cowards) => {
            make_coward(&mut s, theirs);
            vec![TargetChoice::Object(put(&mut s, you, Zone::Battlefield, "Grizzly Bears"))]
        }
    };
    Cast { s: cast(s, me, name, cost, &at), me, attacker, mine, theirs, crow }
}

/// Every spell and seat; what is wrong is gathered, so one run shows all of it.
fn for_each_cast(mut check: impl FnMut(&str, Names, Cast, &mut Vec<String>)) {
    let mut wrong = Vec::new();
    for (name, cost, names) in SPELLS {
        for me in [0, 1] {
            let mut found = Vec::new();
            check(name, names, cast_one(name, cost, names, me), &mut found);
            wrong.extend(found.into_iter().map(|w| format!("{name} ({names:?}), seat {me}: {w}")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

fn expect<T: PartialEq + std::fmt::Debug>(wrong: &mut Vec<String>, what: &str, got: T, want: T) {
    if got != want { wrong.push(format!("{what}: {got:?}, printed {want:?}")); }
}

/// After the spell has resolved and its card is in the graveyard, the
/// creatures it names can't block and the others can: "your opponents" are
/// still the caster's opponents (CR 608.2h), from either seat. The effect is
/// the caster's, and the defending player is offered only the blockers the
/// words leave free.
#[test]
fn a_spell_that_has_resolved_still_stops_the_blockers() {
    for_each_cast(|_, names, g, wrong| {
        let Cast { s, me, attacker, mine, theirs, crow } = g;
        let rule = s.continuous_effects.iter()
            .find(|e| matches!(e.kind, ContinuousEffectKind::FilteredCantBlock { .. }))
            .map(|e| (e.duration, s.effect_controller(e)));
        expect(wrong, "the effect and whose it is", rule, Some((Duration::EndOfTurn, Some(me))));
        expect(wrong, "can't block: the attacker, mine, theirs, their Storm Crow",
            [attacker, mine, theirs, crow].map(|id| s.cant_block(id)),
            names.of([false, false, true, true], [true, true, false, false],
                [true, true, true, false], [false, false, true, false]));
        expect(wrong, "blockers offered",
            blockers_offered(attack(s, me, attacker)),
            names.of(Vec::new(), sorted(vec![theirs, crow]), vec![crow], vec![crow]));
    });
}

/// CR 611.2c: an effect of a resolved spell that changes no object's
/// characteristics changes the rules, so it holds a creature that was not
/// there as it began, on whichever side the words name, and no other. A
/// creature that becomes a Coward after Pyrophobia can't block.
#[test]
fn the_spell_stops_a_creature_that_arrives_after_it() {
    for_each_cast(|_, names, g, wrong| {
        let Cast { mut s, me, attacker, theirs, crow, .. } = g;
        let my_late = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
        let their_late = put(&mut s, 1 - me, Zone::Battlefield, "Grizzly Bears");
        let their_late_crow = put(&mut s, 1 - me, Zone::Battlefield, "Storm Crow");
        expect(wrong, "late creatures can't block: mine, theirs, their Storm Crow",
            [my_late, their_late, their_late_crow].map(|id| s.cant_block(id)),
            names.of([false, true, true], [true, false, false], [true, true, false], [false, false, false]));
        let mut free = names.of(Vec::new(), vec![theirs, crow, their_late, their_late_crow],
            vec![crow, their_late_crow], vec![crow, their_late, their_late_crow]);
        if matches!(names, Names::Cowards) {
            make_coward(&mut s, their_late);
            expect(wrong, "a creature that becomes a Coward later can't block", s.cant_block(their_late), true);
            free.retain(|id| *id != their_late);
        }
        expect(wrong, "blockers offered", blockers_offered(attack(s, me, attacker)), sorted(free));
    });
}

/// A creature that changes controller is judged by the player who controls
/// it now: Bears that were the caster's as the spell resolved can't block
/// once the other player has them, and Bears taken from that player can.
/// Where the words name no player, changing hands changes nothing.
#[test]
fn a_creature_that_changes_hands_is_judged_by_its_controller_now() {
    for_each_cast(|_, names, g, wrong| {
        let Cast { mut s, me, attacker, mine, theirs, crow } = g;
        Effect::ChangeControl { target: mine, new_controller: 1 - me }.execute(&mut s);
        Effect::ChangeControl { target: theirs, new_controller: me }.execute(&mut s);
        expect(wrong, "who controls them now", [mine, theirs].map(|id| s.objects.get(id).unwrap().controller), [1 - me, me]);
        expect(wrong, "can't block: once mine, once theirs",
            [mine, theirs].map(|id| s.cant_block(id)),
            names.of([true, false], [false, true], [true, true], [false, true]));
        expect(wrong, "blockers offered",
            blockers_offered(attack(s, me, attacker)),
            names.of(Vec::new(), sorted(vec![mine, crow]), vec![crow], sorted(vec![mine, crow])));
    });
}

/// "Creatures without flying" is asked again as blockers are declared: Bears
/// given flying after the spell may block.
#[test]
fn a_creature_given_flying_after_the_spell_may_block() {
    for_each_cast(|_, names, g, wrong| {
        if !matches!(names, Names::Grounded) { return; }
        let Cast { mut s, me, attacker, theirs, crow, .. } = g;
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            NULL_OBJECT_ID, theirs, KeywordAbility::Flying, Duration::EndOfTurn));
        expect(wrong, "the Bears with flying can't block", s.cant_block(theirs), false);
        expect(wrong, "blockers offered", blockers_offered(attack(s, me, attacker)), sorted(vec![theirs, crow]));
    });
}

/// The effect ends in the cleanup step (CR 514.2): the turn is played to
/// its end with no attack, and in the next turn every creature may block.
#[test]
fn the_restriction_ends_at_cleanup() {
    for_each_cast(|_, _, g, wrong| {
        let Cast { s, attacker, mine, theirs, crow, .. } = g;
        let all = [attacker, mine, theirs, crow];
        expect(wrong, "somebody can't block this turn", all.iter().any(|&id| s.cant_block(id)), true);
        let s = next_turn(s);
        expect(wrong, "can't block next turn", all.map(|id| s.cant_block(id)), [false; 4]);
        expect(wrong, "effects left for the turn",
            s.continuous_effects.iter().filter(|e| e.duration == Duration::EndOfTurn).count(), 0);
    });
}

/// Craterous Stomp: "Craterous Stomp deals 3 damage to target creature an
/// opponent controls. Each other creature that player controls becomes a
/// Coward in addition to its other types and gains 'This creature can't
/// block Giants or Warriors.'" This one changes what the creatures are, so
/// it holds the creatures there as it resolves and not one that arrives
/// later (CR 611.2c), and it prints no end (CR 611.2a). The file used to
/// stop every creature of that player's from blocking anything for the
/// turn; it stops none, and the ability the Cowards gain is not written.
#[test]
fn craterous_stomp_makes_cowards_of_the_creatures_there() {
    for me in [0, 1] {
        let you = 1 - me;
        let (mut s, mine, theirs) = board(me);
        let big = put(&mut s, you, Zone::Battlefield, "Colossal Dreadmaw");
        let crow = put(&mut s, you, Zone::Battlefield, "Storm Crow");
        let types = |s: &GameState, id| s.compute_characteristics(id).unwrap().subtypes.0.len();
        let before = types(&s, theirs);
        let mut s = cast(s, me, "Craterous Stomp", "{1}{R}", &[TargetChoice::Object(big)]);
        let late = put(&mut s, you, Zone::Battlefield, "Grizzly Bears");
        let all = [theirs, crow, big, mine, late];
        assert_eq!(all.map(|id| is_coward(&s, id)), [true, true, false, false, false],
            "seat {me}: theirs, their Storm Crow, the target, mine, their late creature");
        assert_eq!(types(&s, theirs), before + 1, "seat {me}: in addition to its other types");
        assert_eq!(all.map(|id| s.cant_block(id)), [false; 5], "seat {me}: nothing is stopped from blocking");
        let s = next_turn(s);
        assert_eq!(all.map(|id| is_coward(&s, id)), [true, true, false, false, false], "seat {me}: next turn");
    }
}

/// Intimidation Bolt: "Intimidation Bolt deals 3 damage to target creature.
/// Other creatures can't attack this turn." The same fault on the attacking
/// side: after the instant has resolved no other creature may attack, one
/// that arrives later included, and next turn they may.
#[test]
fn intimidation_bolt_stops_the_other_attackers() {
    for me in [0, 1] {
        let (mut s, mine, theirs) = board(me);
        let big = put(&mut s, me, Zone::Battlefield, "Colossal Dreadmaw");
        let mut s = cast(s, me, "Intimidation Bolt", "{1}{R}{W}", &[TargetChoice::Object(big)]);
        let late = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
        assert_eq!([mine, theirs, late].map(|id| s.cant_attack(id)), [true; 3], "seat {me}");
        assert!(!s.cant_attack(big), "seat {me}: the target is not one of the others");
        assert_eq!(attackers_offered(s.clone()), vec![big], "seat {me}");
        let s = next_turn(s);
        assert_eq!([mine, theirs, late].map(|id| s.cant_attack(id)), [false; 3], "seat {me}: over at cleanup");
    }
}

/// Inspiring Call: "Draw a card for each creature you control with a +1/+1
/// counter on it. Those creatures gain indestructible until end of turn."
/// Another effect that asked the resolved spell who "you" was: the creature
/// with the counter is indestructible after the spell has gone, and the other
/// player's creature with a counter is not.
#[test]
fn inspiring_call_protects_after_it_has_resolved() {
    for me in [0, 1] {
        let (mut s, mine, theirs) = board(me);
        for id in [mine, theirs] {
            s.objects.get_mut(id).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        }
        let s = cast(s, me, "Inspiring Call", "{2}{G}", &[]);
        assert_eq!([mine, theirs].map(|id| s.has_keyword(id, &KeywordAbility::Indestructible)), [true, false], "seat {me}");
    }
}
