// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nj: "creatures you control with [a keyword] have [another]". It reaches
//! a creature that gets the first keyword later (CR 613.8a), and only as long
//! as it has it.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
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

    fn there(&self, id: ObjectId) -> bool { self.s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

    /// Player 0 attacks player 1 with these.
    fn attack(&mut self, attackers: &[ObjectId]) {
        while !legal_actions(&self.s, catalog()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) { self.pass(); }
        self.act(Action::DeclareAttackers { attackers: attackers.iter()
            .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect() });
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

impl Game {
    fn no_blocks(&mut self) {
        while !legal_actions(&self.s, catalog()).iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) { self.pass(); }
        self.act(Action::DeclareBlockers { blockers: Vec::new() });
    }

    fn has(&self, id: ObjectId, keyword: KeywordAbility) -> bool { self.s.effective_keywords(id).contains(&keyword) }
}

/// "Creatures you control with first strike have double strike."
#[test]
fn kwende_gives_first_strikers_double_strike() {
    use KeywordAbility::DoubleStrike;
    let mut g = Game::new();
    let bear = g.creature(0, "Grizzly Bears");
    let knight = g.creature(0, "White Knight");
    let theirs = g.creature(1, "White Knight");
    let kwende = g.cast("Kwende, Pride of Femeref", None);
    assert_eq!([bear, knight, theirs, kwende].map(|id| g.has(id, DoubleStrike)), [false, true, false, true]);
    g.cast("Kindled Fury", Some(bear));
    assert!(g.has(bear, DoubleStrike), "it got first strike after Kwende came");
    let life = g.s.player(1).life;
    g.attack(&[bear]);
    g.no_blocks();
    while g.s.turn.phase == Phase::Combat { g.pass(); }
    assert_eq!(g.s.player(1).life, life - 6, "3 with first strike and 3 after");
    g.cast("Murder", Some(kwende));
    assert_eq!([bear, knight].map(|id| g.has(id, DoubleStrike)), [false, false]);
}

/// "Other creatures you control with flying have indestructible": not Sephara,
/// who flies.
#[test]
fn sephara_makes_the_other_fliers_indestructible() {
    use KeywordAbility::Indestructible;
    let mut g = Game::new();
    let bear = g.creature(0, "Grizzly Bears");
    let angel = g.creature(0, "Serra Angel");
    let theirs = g.creature(1, "Serra Angel");
    let sephara = g.cast("Sephara, Sky's Blade", None);
    assert_eq!([bear, angel, theirs, sephara].map(|id| g.has(id, Indestructible)), [false, true, false, false]);
    g.cast("Launch", Some(bear));
    assert!(g.has(bear, Indestructible), "it got flying after Sephara came");
    g.cast("Murder", Some(angel));
    assert!(g.there(angel));
    g.cast("Murder", Some(sephara));
    assert!(!g.there(sephara), "Sephara is not indestructible");
    assert_eq!([bear, angel].map(|id| g.has(id, Indestructible)), [false, false]);
}
