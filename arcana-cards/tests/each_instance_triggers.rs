// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ne: a creature with ward, flanking or battle cry more than once has an
//! ability for each, and each triggers (CR 702.21a, 702.25b, 702.91b). Before,
//! one it got from an effect was lost if it had an equal one already, and of
//! two different wards only the first asked for its cost.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::render::describe_action;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

struct Game { s: GameState }

impl Game {
    /// Player 0's main phase.
    fn new() -> Self {
        let mut s = GameState::new(2, 1);
        s.turn.turn_number = 3;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        Game { s }
    }

    fn put(&mut self, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
        let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn creature(&mut self, player: PlayerId, name: &str) -> ObjectId { self.put(player, Zone::Battlefield, name) }

    fn act(&mut self, action: Action) { self.s = step(self.s.clone(), action, catalog()).0; }

    /// Three mana of each color and three colorless.
    fn mana(&mut self, player: PlayerId) {
        for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green, ManaColor::Colorless] {
            for _ in 0..3 { self.s.player_mut(player).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
    }

    fn pass(&mut self) {
        let pass = legal_actions(&self.s, catalog()).into_iter().find(|a| a.is_pass()).expect("nothing is asked");
        self.act(pass);
    }

    /// Player 0 casts `name`, at `target` if it has one, and it resolves.
    fn cast(&mut self, name: &str, target: Option<ObjectId>) -> ObjectId {
        let card = self.put(0, Zone::Hand(0), name);
        self.mana(0);
        self.announce(card, target);
        while !self.s.stack.is_empty() { self.pass(); }
        self.s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).max().unwrap()
    }

    fn announce(&mut self, card: ObjectId, target: Option<ObjectId>) {
        let cast = legal_actions(&self.s, catalog()).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.first().and_then(object) == target)).expect("it can be cast at that");
        self.act(cast);
    }

    /// `host` wears `equipment`, which entered as a spell that resolved.
    fn wear(&mut self, equipment: &str, host: ObjectId) -> ObjectId {
        let id = self.cast(equipment, None);
        Effect::Attach { equipment_or_aura: id, target: host }.execute(&mut self.s);
        id
    }

    /// Player 1 casts Lightning Bolt at `target`; the wards have triggered,
    /// and player 0 has yet to order them if they differ.
    fn bolt(&mut self, target: ObjectId) -> ObjectId {
        let card = self.put(1, Zone::Hand(1), "Lightning Bolt");
        self.pass();
        self.mana(1);
        self.announce(card, Some(target));
        card
    }

    /// What player 0 is asked to order, as the choices read.
    fn to_order(&self) -> Vec<String> {
        match self.s.pending_choice.as_ref().map(|c| &c.kind) {
            Some(ChoiceKind::NextTrigger { .. }) => legal_actions(&self.s, catalog()).iter()
                .filter(|a| matches!(a, Action::SubmitResolutionChoice { .. })).map(|a| describe_action(a, &self.s, catalog())).collect(),
            _ => Vec::new(),
        }
    }

    /// Everything on the stack resolves. Player 1 is asked for these costs,
    /// and answers with `pay` in turn.
    fn wards(&mut self, pay: &[bool]) -> Vec<String> {
        let mut asked = Vec::new();
        while !self.s.stack.is_empty() || self.s.pending_choice.is_some() {
            let Some(choice) = &self.s.pending_choice else { self.pass(); continue };
            let response = match &choice.kind {
                ChoiceKind::PayOrDecline { cost, .. } => {
                    assert_eq!(choice.choosing_player, 1);
                    asked.push(cost.to_string());
                    ChoiceResponse::PayOrDecline { pay: pay[asked.len() - 1] }
                }
                other => panic!("{other:?}"),
            };
            let answer = Action::SubmitResolutionChoice { id: choice.id, response };
            self.act(answer);
        }
        asked
    }

    fn there(&self, id: ObjectId) -> bool { self.s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

    /// Player 0 attacks player 1 with these.
    fn attack(&mut self, attackers: &[ObjectId]) {
        while !legal_actions(&self.s, catalog()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) { self.pass(); }
        self.act(Action::DeclareAttackers { attackers: attackers.iter()
            .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect() });
    }

    fn block(&mut self, blocker: ObjectId, attacker: ObjectId) {
        while !legal_actions(&self.s, catalog()).iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) { self.pass(); }
        self.act(Action::DeclareBlockers { blockers: vec![BlockerDeclaration { blocker, blocking: attacker }] });
    }

    fn resolve(&mut self) { while !self.s.stack.is_empty() { self.pass(); } }

    fn size(&self, id: ObjectId) -> (i32, i32) { (self.s.computed_power(id).unwrap(), self.s.computed_toughness(id).unwrap()) }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

/// Lavaspur Boots and Leather Armor both give ward {1}. Neither goes before
/// the other for any reason, so nobody is asked to order them.
#[test]
fn equal_wards_each_ask_for_their_cost() {
    for (pay, asked, dies) in [(&[true, true][..], 2, true), (&[true, false], 2, false)] {
        let mut g = Game::new();
        let bear = g.creature(0, "Grizzly Bears");
        g.wear("Lavaspur Boots", bear);
        g.wear("Leather Armor", bear);
        g.bolt(bear);
        assert!(g.to_order().is_empty());
        assert_eq!(g.s.stack.len(), 3, "the spell and two wards");
        assert_eq!(g.wards(pay), vec!["{1}"; asked]);
        assert_eq!(g.there(bear), !dies, "{pay:?}");
    }
}

/// Lavaspur Boots gives ward {1} and Winged Boots ward {4}. The creature's
/// controller puts them on the stack in either order, and the last one asks
/// first.
#[test]
fn different_wards_each_ask_for_their_own_cost() {
    for (first, asked) in [("ward {1}", ["{4}", "{1}"]), ("ward {4}", ["{1}", "{4}"])] {
        let mut g = Game::new();
        let bear = g.creature(0, "Grizzly Bears");
        g.wear("Lavaspur Boots", bear);
        g.wear("Winged Boots", bear);
        g.bolt(bear);
        let order = g.to_order();
        assert_eq!(order.len(), 2, "{order:?}");
        let pick = order.iter().position(|o| o.contains(first)).unwrap_or_else(|| panic!("{first} in {order:?}"));
        let id = g.s.pending_choice.as_ref().unwrap().id;
        g.act(Action::SubmitResolutionChoice { id, response: ChoiceResponse::NextTrigger { pick } });
        assert_eq!(g.wards(&[true, true]), asked);
        assert!(!g.there(bear));
    }
}

/// Once a ward has countered the spell, the next has nothing to counter and
/// asks for nothing.
#[test]
fn a_ward_asks_nothing_for_a_spell_that_is_gone() {
    let mut g = Game::new();
    let bear = g.creature(0, "Grizzly Bears");
    g.wear("Lavaspur Boots", bear);
    g.wear("Leather Armor", bear);
    g.bolt(bear);
    assert_eq!(g.wards(&[false]), ["{1}"]);
    assert!(g.there(bear));
    assert_eq!(g.s.objects.objects_in_zone(Zone::Graveyard(1)).count(), 1);
}

/// An ability on the stack does not depend on its source any more (CR
/// 113.7a): the ward counts though the Equipment that gave it, or the
/// creature itself, is gone.
#[test]
fn a_ward_that_triggered_keeps_its_cost() {
    for creature_dies in [false, true] {
        let mut g = Game::new();
        let bear = g.creature(0, "Grizzly Bears");
        let boots = g.wear("Winged Boots", bear);
        g.bolt(bear);
        assert_eq!(g.s.stack.len(), 2);
        Effect::DestroyPermanent { target: if creature_dies { bear } else { boots } }.execute(&mut g.s);
        assert_eq!(g.wards(&[false]), ["{4}"], "creature dies: {creature_dies}");
        assert_eq!(g.there(bear), !creature_dies);
    }
}

/// "Other Spiders you control have deathtouch and ward {2}": Shelob has only
/// the ward it prints.
#[test]
fn shelob_gives_ward_to_the_other_spiders() {
    let mut g = Game::new();
    let spider = g.creature(0, "Giant Spider");
    let shelob = g.cast("Shelob, Child of Ungoliant", None);
    let bear = g.creature(0, "Grizzly Bears");
    for (target, wards) in [(shelob, 1), (spider, 1), (bear, 0)] {
        let mut g = Game { s: g.s.clone() };
        g.bolt(target);
        assert_eq!(g.wards(&[true, true]), vec!["{2}"; wards]);
    }
}

/// Benalish Cavalry has flanking, and Agility gives it another: a blocker
/// without flanking gets -1/-1 twice, by two abilities. The attacker need not
/// live to see it.
#[test]
fn each_flanking_shrinks_the_blocker() {
    for attacker_dies in [false, true] {
        let mut g = Game::new();
        let cavalry = g.creature(0, "Benalish Cavalry");
        g.cast("Agility", Some(cavalry));
        let elemental = g.creature(1, "Fire Elemental");
        g.attack(&[cavalry]);
        g.block(elemental, cavalry);
        assert_eq!(g.s.stack.len(), 2);
        if attacker_dies { Effect::DestroyPermanent { target: cavalry }.execute(&mut g.s); }
        g.pass();
        g.pass();
        assert_eq!(g.size(elemental), (4, 3), "after the first");
        g.resolve();
        assert_eq!(g.size(elemental), (3, 2), "attacker dies: {attacker_dies}");
    }
    let mut g = Game::new();
    let cavalry = g.creature(0, "Benalish Cavalry");
    g.cast("Agility", Some(cavalry));
    let blocker = g.creature(1, "Benalish Cavalry");
    g.attack(&[cavalry]);
    g.block(blocker, cavalry);
    assert!(g.s.stack.is_empty(), "the blocker has flanking");
}

/// Reckless Pyrosurfer gains battle cry for each land that enters, and
/// Marshland Hordemaster for each Lizard, itself included.
#[test]
fn each_battle_cry_pumps_the_other_attackers() {
    for lands in 0..=2 {
        let mut g = Game::new();
        let surfer = g.creature(0, "Reckless Pyrosurfer");
        let bear = g.creature(0, "Grizzly Bears");
        g.s.player_mut(0).land_plays_remaining = 2;
        for _ in 0..lands {
            let land = g.put(0, Zone::Hand(0), "Forest");
            g.act(Action::PlayLand { object_id: land, mdfc_back: false });
            g.resolve();
        }
        g.attack(&[surfer, bear]);
        assert_eq!(g.s.stack.len(), lands);
        g.resolve();
        assert_eq!((g.size(surfer), g.size(bear)), ((2, 2), (2 + lands as i32, 2)), "{lands} lands");
    }
    let mut g = Game::new();
    let horde = g.cast("Marshland Hordemaster", None);
    g.cast("Agate-Blade Assassin", None);
    g.s.objects.get_mut(horde).unwrap().status.summoning_sick = false;
    let bear = g.creature(0, "Grizzly Bears");
    g.attack(&[horde, bear]);
    g.resolve();
    assert_eq!(g.size(bear), (4, 2));
}

/// How many flanking abilities each of `creatures` has.
fn flanking(g: &Game, creatures: &[ObjectId]) -> Vec<usize> {
    creatures.iter().map(|&id| g.s.effective_keywords(id).iter().filter(|k| **k == KeywordAbility::Flanking).count()).collect()
}

/// "Other creatures you control with flanking have flanking": one more for
/// each that has it, however many it has, and none for Cavalry Master itself,
/// a creature without flanking or another player's.
#[test]
fn cavalry_master_gives_one_more_flanking() {
    let mut g = Game::new();
    let cavalry = g.creature(0, "Benalish Cavalry");
    let twice = g.creature(0, "Benalish Cavalry");
    g.cast("Agility", Some(twice));
    let bear = g.creature(0, "Grizzly Bears");
    let theirs = g.creature(1, "Benalish Cavalry");
    let master = g.cast("Cavalry Master", None);
    assert_eq!(flanking(&g, &[cavalry, twice, bear, theirs, master]), [2, 3, 0, 1, 1]);
    let second = g.cast("Cavalry Master", None);
    assert_eq!(flanking(&g, &[cavalry, twice, bear, theirs, master, second]), [3, 4, 0, 1, 2, 2]);
    let elemental = g.creature(1, "Fire Elemental");
    g.attack(&[cavalry]);
    g.block(elemental, cavalry);
    assert_eq!(g.s.stack.len(), 3);
    g.resolve();
    assert_eq!(g.size(elemental), (2, 1));
}

/// What gives a creature flanking applies first, though it came later (CR
/// 613.8a), and so does what takes it away.
#[test]
fn cavalry_master_waits_for_what_gives_flanking() {
    let mut g = Game::new();
    let master = g.cast("Cavalry Master", None);
    let bear = g.creature(0, "Grizzly Bears");
    let cavalry = g.creature(0, "Benalish Cavalry");
    assert_eq!(flanking(&g, &[bear, cavalry]), [0, 2]);
    g.cast("Agility", Some(bear));
    assert_eq!(flanking(&g, &[bear, cavalry]), [2, 2]);
    g.cast("Cavalry Master", None);
    assert_eq!(flanking(&g, &[bear, cavalry, master]), [3, 3, 2]);
    g.s.add_continuous_effect(ContinuousEffect::lose_all_abilities(master, cavalry, Duration::EndOfTurn));
    assert_eq!(flanking(&g, &[bear, cavalry, master]), [3, 0, 2]);
    g.cast("Agility", Some(cavalry));
    assert_eq!(flanking(&g, &[cavalry]), [3], "Agility came after it lost its abilities");
    Effect::DestroyPermanent { target: master }.execute(&mut g.s);
    assert_eq!(flanking(&g, &[bear, cavalry]), [2, 2]);
}
