// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nb: cards that ask for a keyword whatever its number or cost, "with
//! toxic" or "with a cycling ability". Before, a filter compared the number or
//! cost too, so these cards took any creature or card, or did nothing.
//!
//! Each card is played beside something it is for, with two different numbers
//! or costs, and something it is not for.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility, KeywordKind};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::DamageTarget;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

struct Game {
    s: GameState,
    /// The answer to "you may".
    yes: bool,
    /// What a trigger is to target, if it can.
    aim: Option<ObjectId>,
    /// The targets a trigger was last offered.
    offered: Vec<ObjectId>,
}

impl Game {
    /// Player 0's first main phase, with cards to draw.
    fn new() -> Self {
        let mut s = GameState::new(2, 1);
        s.turn.turn_number = 3;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let mut g = Self { s, yes: true, aim: None, offered: Vec::new() };
        for player in [0, 1] {
            for _ in 0..8 {
                let id = g.put(player, Zone::Library(player), "Forest");
                g.s.put_on_top_of_library(id, player);
            }
        }
        g
    }

    fn put(&mut self, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
        let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn creature(&mut self, player: PlayerId, name: &str) -> ObjectId {
        self.put(player, Zone::Battlefield, name)
    }

    fn act(&mut self, a: Action) {
        let s = std::mem::replace(&mut self.s, GameState::new(2, 0));
        self.s = step(s, a, catalog()).0;
    }

    /// The ways to cast `id` or to activate an ability of it, with all the
    /// mana one could want.
    fn plays(&mut self, id: ObjectId) -> Vec<(Action, Option<ObjectId>)> {
        self.s.player_mut(0).mana_pool = Default::default();
        for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
            for _ in 0..4 { self.s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
        legal_actions(&self.s, catalog()).into_iter().filter_map(|a| {
            let target = match &a {
                Action::CastSpell { object_id, targets, .. } if *object_id == id => targets.targets.first().and_then(object),
                Action::ActivateAbility { source, targets, .. } if *source == id => targets.targets.first().and_then(object),
                _ => return None,
            };
            Some((a, target))
        }).collect()
    }

    /// The objects that `id`, cast or activated, can target.
    fn targets(&mut self, id: ObjectId) -> Vec<ObjectId> {
        let mut t: Vec<ObjectId> = self.plays(id).into_iter().filter_map(|(_, t)| t).collect();
        t.sort_unstable();
        t.dedup();
        t
    }

    /// Cast `id` or activate its ability, at `target`, and let it resolve.
    fn play(&mut self, id: ObjectId, target: Option<ObjectId>) {
        let (action, _) = self.plays(id).into_iter().find(|(_, t)| *t == target).expect("it can be played so");
        self.act(action);
        self.settle();
    }

    /// Cast Maze's Mantle on `creature` and stop as it enters, its trigger
    /// on the stack.
    fn enchant(&mut self, creature: ObjectId) {
        let mantle = self.put(0, Zone::Hand(0), "Maze's Mantle");
        let (cast, _) = self.plays(mantle).into_iter().find(|(_, t)| *t == Some(creature)).unwrap();
        self.act(cast);
        while self.in_zone(Zone::Battlefield, "Maze's Mantle") == 0 { self.next(&[]); }
    }

    /// Pass, and answer what is asked, until the stack is empty.
    fn settle(&mut self) {
        for _ in 0..60 {
            if self.s.stack.is_empty() && self.s.pending_choice.is_none() { return; }
            self.next(&[]);
        }
        panic!("the stack did not empty");
    }

    /// The next thing to do in a game in which nobody does more than attack
    /// with `attackers`.
    fn next(&mut self, attackers: &[ObjectId]) {
        let legal = legal_actions(&self.s, catalog());
        let asked = self.s.pending_choice.as_ref().map(|c| c.kind.clone());
        let answer = |want: &dyn Fn(&ChoiceResponse) -> bool| legal.iter()
            .find(|a| matches!(a, Action::SubmitResolutionChoice { response, .. } if want(response))).cloned();
        let action = match asked {
            Some(ChoiceKind::ChooseTargets { .. }) => {
                self.offered = legal.iter().filter_map(|a| match a {
                    Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
                        selection.targets.first().and_then(object),
                    _ => None,
                }).collect();
                let aim = self.aim;
                answer(&|r| matches!(r, ChoiceResponse::ChooseTargets { selection } if selection.targets.first().and_then(object) == aim))
                    .expect("the target is legal")
            }
            Some(ChoiceKind::YesNo { .. }) => {
                let yes = self.yes;
                answer(&|r| *r == ChoiceResponse::YesNo { answer: yes }).expect("yes or no")
            }
            Some(_) => legal[0].clone(),
            None if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) => Action::DeclareAttackers {
                attackers: attackers.iter()
                    .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect(),
            },
            None => legal.iter().find(|a| a.is_pass()).or(legal.first()).expect("the game goes on").clone(),
        };
        self.act(action);
    }

    /// Go on, attacking with `attackers`, until `there`.
    fn until(&mut self, attackers: &[ObjectId], there: impl Fn(&GameState) -> bool) {
        for _ in 0..200 {
            if there(&self.s) && self.s.stack.is_empty() && self.s.pending_choice.is_none() { return; }
            self.next(attackers);
        }
        panic!("the game did not get there");
    }

    fn size(&self, id: ObjectId) -> (i32, i32) {
        (self.s.computed_power(id).unwrap(), self.s.computed_toughness(id).unwrap())
    }

    fn has(&self, id: ObjectId, keyword: KeywordAbility) -> bool { self.s.has_keyword(id, &keyword) }

    fn in_zone(&self, zone: Zone, name: &str) -> usize {
        let name = catalog().interner().lookup(name).unwrap();
        self.s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).count()
    }

    fn lose_abilities(&mut self, id: ObjectId) {
        self.s.add_continuous_effect(ContinuousEffect::lose_all_abilities(NULL_OBJECT_ID, id, Duration::EndOfTurn));
    }

    fn gain(&mut self, id: ObjectId, keyword: KeywordAbility) {
        self.s.add_continuous_effect(ContinuousEffect::grant_keyword(NULL_OBJECT_ID, id, keyword, Duration::EndOfTurn));
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    if let TargetChoice::Object(id) = t { Some(*id) } else { None }
}

/// Player 0's Blightbelly Rat (toxic 1), Venomous Brutalizer (toxic 3) and
/// Grizzly Bears, and what they are as creatures "with toxic".
fn three(g: &mut Game) -> [(ObjectId, bool); 3] {
    [("Blightbelly Rat", true), ("Venomous Brutalizer", true), ("Grizzly Bears", false)]
        .map(|(name, toxic)| (g.creature(0, name), toxic))
}

#[test]
fn slaughter_singer_pumps_attackers_with_toxic() {
    let mut g = Game::new();
    let singer = g.creature(0, "Slaughter Singer");
    let three = three(&mut g);
    let before = three.map(|(id, _)| g.size(id));
    let own = g.size(singer);
    let attackers: Vec<_> = three.iter().map(|t| t.0).chain([singer]).collect();
    g.until(&attackers, |s| s.turn.step == Step::DeclareBlockers);
    for ((id, toxic), (p, t)) in three.into_iter().zip(before) {
        let n = i32::from(toxic);
        assert_eq!(g.size(id), (p + n, t + n), "toxic: {toxic}");
    }
    assert_eq!(g.size(singer), own, "another creature");
}

#[test]
fn flensing_raptor_targets_a_creature_with_toxic() {
    let mut g = Game::new();
    let [(rat, _), (brutalizer, _), (bears, _)] = three(&mut g);
    let theirs = g.creature(1, "Blightbelly Rat");
    let raptor = g.put(0, Zone::Hand(0), "Flensing Raptor");
    let (p, t) = g.size(brutalizer);
    g.aim = Some(brutalizer);
    g.play(raptor, None);
    assert_eq!(g.offered, [rat, brutalizer], "not the Bears ({bears}), nor {theirs}, nor itself");
    assert_eq!(g.size(brutalizer), (p + 1, t + 1));
    assert!(g.has(brutalizer, KeywordAbility::Flying));

    // Alone with the Bears it has nothing to target (CR 603.3d).
    let mut g = Game::new();
    let bears = g.creature(0, "Grizzly Bears");
    let raptor = g.put(0, Zone::Hand(0), "Flensing Raptor");
    g.play(raptor, None);
    assert!(g.offered.is_empty() && !g.has(bears, KeywordAbility::Flying));
}

/// Rotpriest is no attacker here, so the counters are the attacker's own
/// toxic and the additional one.
#[test]
fn necrogen_rotpriest_adds_a_counter_for_a_creature_with_toxic() {
    for (name, poison) in [("Blightbelly Rat", 2), ("Venomous Brutalizer", 4), ("Grizzly Bears", 0)] {
        let mut g = Game::new();
        g.creature(0, "Necrogen Rotpriest");
        let attacker = g.creature(0, name);
        g.until(&[attacker], |s| s.turn.phase == Phase::PostCombatMain);
        assert_eq!(g.s.players[1].poison_counters, poison, "{name}");
    }
}

#[test]
fn necrogen_rotpriest_gives_deathtouch_to_a_creature_with_toxic() {
    let mut g = Game::new();
    let rotpriest = g.creature(0, "Necrogen Rotpriest");
    let [(rat, _), (brutalizer, _), (bears, _)] = three(&mut g);
    assert_eq!(g.targets(rotpriest), [rotpriest, rat, brutalizer]);
    // Toxic from an effect counts, and a creature that lost it has none.
    g.gain(bears, KeywordAbility::Toxic(5));
    g.lose_abilities(brutalizer);
    assert_eq!(g.targets(rotpriest), [rotpriest, rat, bears]);
    g.play(rotpriest, Some(bears));
    assert!(g.has(bears, KeywordAbility::Deathtouch));
}

/// Total toxic is a sum, so a creature with toxic 1 has 2 (CR 702.164b).
#[test]
fn plague_nurse_gives_toxic_to_each_other_creature_with_toxic() {
    let mut g = Game::new();
    let nurse = g.creature(0, "Plague Nurse");
    let mine = three(&mut g).map(|t| t.0);
    let theirs = g.creature(1, "Blightbelly Rat");
    g.play(nurse, None);
    let poison = |g: &Game, id: ObjectId, player: PlayerId| {
        let mut s = g.s.clone();
        s.deal_damage(id, DamageTarget::Player(player), 1, true);
        s.players[player as usize].poison_counters
    };
    assert_eq!(mine.map(|id| poison(&g, id, 1)), [2, 4, 0], "Rat, Brutalizer, Bears");
    assert_eq!(poison(&g, nurse, 1), 2, "not itself");
    assert_eq!(poison(&g, theirs, 0), 1, "not theirs");
    assert!(g.plays(nurse).is_empty(), "once each turn");
}

#[test]
fn arcbound_overseer_puts_counters_on_creatures_with_modular() {
    let mut g = Game::new();
    // Put here by no spell they have no counters, so one keeps them alive.
    let ids = ["Arcbound Overseer", "Arcbound Worker", "Arcbound Hybrid", "Grizzly Bears", "Ornithopter"].map(|name| {
        let id = g.creature(0, name);
        Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut g.s);
        id
    });
    let theirs = g.creature(1, "Arcbound Worker");
    Effect::AddCounters { target: theirs, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut g.s);
    g.until(&[], |s| s.turn.active_player == 0 && s.turn.turn_number > 3 && s.turn.step == Step::Draw);
    let counters = |id: ObjectId| g.s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne);
    assert_eq!(ids.map(counters), [2, 2, 2, 1, 1], "itself, modular 1, modular 2, none, none");
    assert_eq!(counters(theirs), 1);
}

#[test]
fn spellpyre_phoenix_returns_an_instant_or_sorcery_with_cycling() {
    for yes in [true, false] {
        let mut g = Game::new();
        let two = g.put(0, Zone::Graveyard(0), "Fuel the Flames");
        let other = g.put(0, Zone::Graveyard(0), "Skycrash");
        for (player, name) in [(0, "Lightning Bolt"), (0, "Sandbar Serpent"), (1, "Fuel the Flames")] {
            g.put(player, Zone::Graveyard(player), name);
        }
        let phoenix = g.put(0, Zone::Hand(0), "Spellpyre Phoenix");
        (g.aim, g.yes) = (Some(two), yes);
        g.play(phoenix, None);
        assert_eq!(g.offered, [two, other], "no other instant, no creature card, no card of theirs");
        assert_eq!(g.in_zone(Zone::Hand(0), "Fuel the Flames"), usize::from(yes), "you may: {yes}");
    }
    // With nothing to return, nothing is asked and the trigger is gone.
    let mut g = Game::new();
    g.put(0, Zone::Graveyard(0), "Lightning Bolt");
    let phoenix = g.put(0, Zone::Hand(0), "Spellpyre Phoenix");
    g.play(phoenix, None);
    assert_eq!((g.offered.len(), g.in_zone(Zone::Hand(0), "Lightning Bolt")), (0, 0));
}

/// A card exiled face down has no characteristics, so no flashback
/// (CR 406.3a).
#[test]
fn rootcoil_creeper_returns_a_card_with_flashback_from_exile() {
    let mut g = Game::new();
    let creeper = g.creature(0, "Rootcoil Creeper");
    let twice = g.put(0, Zone::Exile, "Think Twice");
    let souls = g.put(0, Zone::Exile, "Lingering Souls");
    let hidden = g.put(0, Zone::Exile, "Think Twice");
    g.s.objects.get_mut(hidden).unwrap().status.face_down = true;
    g.put(0, Zone::Exile, "Lightning Bolt");
    g.put(1, Zone::Exile, "Think Twice");
    g.put(0, Zone::Graveyard(0), "Think Twice");
    assert_eq!(g.targets(creeper), [twice, souls]);
    g.play(creeper, Some(souls));
    assert_eq!(g.in_zone(Zone::Hand(0), "Lingering Souls"), 1);
    assert_eq!(g.in_zone(Zone::Exile, "Rootcoil Creeper"), 1, "its cost");
}

#[test]
fn porcelain_zealot_gives_more_to_a_creature_with_toxic() {
    for (name, n) in [("Blightbelly Rat", 2), ("Venomous Brutalizer", 2), ("Grizzly Bears", 1)] {
        let mut g = Game::new();
        g.creature(0, "Porcelain Zealot");
        let creature = g.creature(0, name);
        let (p, t) = g.size(creature);
        g.aim = Some(creature);
        g.until(&[], |s| s.turn.phase == Phase::Combat);
        g.settle();
        assert_eq!(g.size(creature), (p + n, t + n), "{name}");
    }
}

#[test]
fn hexgold_slash_deals_more_to_a_creature_with_toxic() {
    for (gained, lost, damage) in [(None, false, 2), (Some(1), false, 4), (Some(3), false, 4), (Some(3), true, 2)] {
        let mut g = Game::new();
        let wall = g.creature(1, "Wall of Stone");
        if let Some(n) = gained { g.gain(wall, KeywordAbility::Toxic(n)); }
        if lost { g.lose_abilities(wall); }
        let slash = g.put(0, Zone::Hand(0), "Hexgold Slash");
        g.play(slash, Some(wall));
        assert_eq!(g.s.objects.get(wall).unwrap().damage_marked, damage, "toxic {gained:?}, lost: {lost}");
    }
}

#[test]
fn compleat_devotion_draws_for_a_creature_with_toxic() {
    for (name, cards) in [("Blightbelly Rat", 1), ("Venomous Brutalizer", 1), ("Grizzly Bears", 0)] {
        let mut g = Game::new();
        let creature = g.creature(0, name);
        let (p, t) = g.size(creature);
        let devotion = g.put(0, Zone::Hand(0), "Compleat Devotion");
        g.play(devotion, Some(creature));
        assert_eq!(g.size(creature), (p + 2, t + 2), "{name}");
        assert_eq!(g.in_zone(Zone::Hand(0), "Forest"), cards, "{name}");
    }
}

/// The +2/+2 is no part of the trigger. Hexproof ends with the turn.
#[test]
fn mazes_mantle_gives_hexproof_to_a_creature_with_toxic() {
    for (name, hexproof) in [("Blightbelly Rat", true), ("Venomous Brutalizer", true), ("Grizzly Bears", false)] {
        let mut g = Game::new();
        let creature = g.creature(0, name);
        let (p, t) = g.size(creature);
        g.enchant(creature);
        assert_eq!(g.size(creature), (p + 2, t + 2), "{name}, before the trigger resolves");
        assert_eq!(g.s.stack.len(), usize::from(hexproof), "{name}: an intervening if (CR 603.4)");
        g.settle();
        assert_eq!(g.has(creature, KeywordAbility::Hexproof), hexproof, "{name}");
        let turn = g.s.turn.turn_number;
        g.until(&[], |s| s.turn.turn_number > turn);
        assert_eq!((g.has(creature, KeywordAbility::Hexproof), g.size(creature)), (false, (p + 2, t + 2)), "{name}, the turn after");
    }
}

/// The trigger does nothing if the creature has lost toxic by then
/// (CR 603.4).
#[test]
fn mazes_mantle_asks_again_as_it_resolves() {
    let mut g = Game::new();
    let creature = g.creature(0, "Blightbelly Rat");
    g.enchant(creature);
    assert_eq!(g.s.stack.len(), 1, "the trigger");
    g.lose_abilities(creature);
    g.settle();
    assert!(!g.has(creature, KeywordAbility::Hexproof));
}

/// Each kind is found on registered cards with two numbers or costs, in every
/// zone, and not on a card without it.
#[test]
fn a_kind_is_found_on_the_registered_cards() {
    for (kind, with, without) in [
        (KeywordKind::Toxic, ["Blightbelly Rat", "Paladin of Predation"], "Grizzly Bears"),
        (KeywordKind::Modular, ["Arcbound Worker", "Arcbound Overseer"], "Ornithopter"),
        (KeywordKind::Cycling, ["Sandbar Serpent", "River Serpent"], "Lightning Bolt"),
        (KeywordKind::Flashback, ["Think Twice", "Lingering Souls"], "Lightning Bolt"),
    ] {
        let mut g = Game::new();
        for zone in [Zone::Battlefield, Zone::Graveyard(0), Zone::Hand(0), Zone::Exile] {
            for name in with {
                let id = g.put(0, zone, name);
                assert!(g.s.has_keyword_kind(id, kind), "{kind:?}: {name}, {zone:?}");
            }
            let id = g.put(0, zone, without);
            assert!(!g.s.has_keyword_kind(id, kind), "{kind:?}: {without}, {zone:?}");
        }
    }
}
