// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A player puts their triggered abilities on the stack in the order they
//! choose (CR 603.3b, roadmap A1.5dy).

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::engine::{step, EngineYield};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::render::render_action;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

struct Table { s: GameState, reg: CardRegistry }

impl Table {
    /// A game on player 0's turn, with `cards` registered. `readers` of them
    /// have an ability that can tell what set it off.
    fn new(cards: &[fn(&mut CardRegistry) -> CardId], readers: &[usize]) -> (Self, Vec<CardId>) {
        let mut reg = CardRegistry::new();
        let first = reg.next_id();
        let ids: Vec<CardId> = cards.iter().map(|register| register(&mut reg)).collect();
        reg.only_these_read_their_event(first, &readers.iter().map(|i| ids[*i]).collect::<Vec<_>>());
        let mut s = GameState::new(2, 0);
        s.turn.phase = arcana_core::turn::Phase::PreCombatMain;
        s.turn.step = arcana_core::turn::Step::Main;
        s.priority.give_to(0);
        (Table { s, reg }, ids)
    }

    fn put(&mut self, card: CardId, who: PlayerId, zone: Zone) -> ObjectId {
        let id = self.s.allocate_object_id();
        self.s.objects.insert(GameObject::new(
            id, who, zone, card, self.reg.get(card).unwrap().base_characteristics.clone()));
        id
    }

    fn step(&mut self, a: Action) {
        let s = std::mem::replace(&mut self.s, GameState::new(1, 0));
        let (s, y) = step(s, a, &self.reg);
        assert!(matches!(y, EngineYield::PendingDecision { .. }), "the game goes on");
        self.s = s;
    }

    /// Player 0 casts `card` with `mana`, and it resolves.
    fn cast(&mut self, card: CardId, mana: &[(ManaColor, u32)]) {
        let spell = self.put(card, 0, Zone::Hand(0));
        for (color, n) in mana { self.s.player_mut(0).mana_pool.add_mana(*color, *n, 0); }
        let cast = arcana_core::legal_actions::legal_actions(&self.s, &self.reg).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).expect("it can be cast");
        self.step(cast);
        while self.s.stack.first().is_some_and(|e| e.is_spell()) { self.step(Action::PassPriority); }
    }

    fn answers(&self) -> Vec<Action> {
        arcana_core::legal_actions::legal_actions(&self.s, &self.reg).into_iter()
            .filter(|a| !matches!(a, Action::Concede)).collect()
    }

    /// What the open question offers, in words, if it is which ability goes
    /// on the stack next, and who is asked.
    fn asked(&self) -> Option<(PlayerId, Vec<String>)> {
        let open = self.s.pending_choice.as_ref().filter(|c| matches!(c.kind, ChoiceKind::NextTrigger { .. }))?;
        Some((open.choosing_player, self.answers().iter().map(|a| render_action(a, &self.s, &self.reg)).collect()))
    }

    fn pick(&mut self, pick: usize) {
        let a = self.answers().into_iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::NextTrigger { pick: p }, .. } if *p == pick)).expect("it is offered");
        self.step(a);
    }

    /// Aims the ability just put on the stack.
    fn aim(&mut self, at: ObjectOrPlayer) {
        let a = self.answers().into_iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::ChooseTargets { selection }, .. } if match (&selection.targets[0], &at) {
                (TargetChoice::ObjectOrPlayer(t), _) => *t == at,
                (TargetChoice::Player(p), ObjectOrPlayer::Player(q)) => p == q,
                (TargetChoice::Object(o), ObjectOrPlayer::Object(q)) => o == q,
                _ => false,
            })).expect("it can be aimed there");
        self.step(a);
    }

    /// The sources on the stack, from the bottom up.
    fn stack(&self) -> Vec<ObjectId> { self.s.stack.iter().map(|e| e.source).collect() }
}

const WARDEN: fn(&mut CardRegistry) -> CardId = arcana_cards::mm3::soul_warden::register;
const TREMORS: fn(&mut CardRegistry) -> CardId = arcana_cards::fdn::impact_tremors::register;
const CHARGE: fn(&mut CardRegistry) -> CardId = arcana_cards::ons::aether_charge::register;
const BEARS: fn(&mut CardRegistry) -> CardId = arcana_cards::lea::grizzly_bears::register;
const LIONS: fn(&mut CardRegistry) -> CardId = arcana_cards::fdn::savannah_lions::register;
const ARTIST: fn(&mut CardRegistry) -> CardId = arcana_cards::soc::blood_artist::register;
const CUTTHROAT: fn(&mut CardRegistry) -> CardId = arcana_cards::soc::zulaport_cutthroat::register;
const WRATH: fn(&mut CardRegistry) -> CardId = arcana_cards::cmm::wrath_of_god::register;
const FOR_WRATH: &[(ManaColor, u32)] = &[(ManaColor::White, 4)];

/// Two different abilities, one creature entering. The first option is the
/// order the engine used before it asked, and either order can be had.
#[test]
fn a_player_orders_two_different_abilities() {
    for first in [0, 1] {
        let (mut t, c) = Table::new(&[WARDEN, TREMORS, BEARS], &[]);
        let warden = t.put(c[0], 0, Zone::Battlefield);
        let tremors = t.put(c[1], 0, Zone::Battlefield);
        t.cast(c[2], &[(ManaColor::Green, 2)]);
        assert_eq!(t.asked(), Some((0, vec![
            "Soul Warden: Grizzly Bears entered".to_string(), "Impact Tremors: Grizzly Bears entered".to_string()])));
        assert!(t.stack().is_empty(), "nothing goes on the stack before the player picks");
        t.pick(first);
        assert_eq!(t.asked(), None, "the last one needs no question");
        assert_eq!(t.stack(), if first == 0 { [warden, tremors] } else { [tremors, warden] });
    }
}

/// Copies of one card that saw one thing are alike, and so are the abilities
/// of a card that cannot tell what set them off. A card that can is asked
/// about, but for creatures nothing tells apart.
#[test]
fn alike_abilities_are_not_asked_about() {
    // Four different creatures die: five abilities a watcher, all alike.
    let (mut t, c) = Table::new(&[CUTTHROAT, BEARS, LIONS, WRATH], &[]);
    for card in [c[0], c[0], c[1], c[1], c[2]] { t.put(card, 0, Zone::Battlefield); }
    t.cast(c[3], FOR_WRATH);
    assert_eq!((t.asked(), t.stack().len()), (None, 10));

    // The same with a watcher taken to read what died.
    let (mut t, c) = Table::new(&[CUTTHROAT, BEARS, LIONS, WRATH], &[0]);
    for card in [c[0], c[1], c[1], c[2]] { t.put(card, 0, Zone::Battlefield); }
    t.cast(c[3], FOR_WRATH);
    assert_eq!(t.asked().unwrap().1, [
        "Zulaport Cutthroat: Zulaport Cutthroat died", "Zulaport Cutthroat: Grizzly Bears died (2 waiting)",
        "Zulaport Cutthroat: Savannah Lions died"]);
}

/// Permanents that share a name and are not the same are told apart. (Where
/// nothing on the card says how, they are numbered, as in
/// [`hidden_cards_do_not_show_in_the_question`].)
#[test]
fn no_two_options_read_the_same() {
    let (mut t, c) = Table::new(&[WARDEN, BEARS], &[]);
    for n in 0..4 {
        let id = t.put(c[0], 0, Zone::Battlefield);
        let o = t.s.objects.get_mut(id).unwrap();
        match n { 1 => o.status.tapped = true, 3 => o.status.summoning_sick = true, 2 => { o.counters.insert(CounterKind::PlusOnePlusOne, 1); } _ => {} }
    }
    t.cast(c[1], &[(ManaColor::Green, 2)]);
    let (_, labels) = t.asked().unwrap();
    assert_eq!(labels, ["Soul Warden 1/1: Grizzly Bears entered", "Soul Warden 1/1, tapped: Grizzly Bears entered",
        "Soul Warden 2/2: Grizzly Bears entered", "Soul Warden 1/1, summoning sick: Grizzly Bears entered"]);
}

/// An ability's targets are chosen as it goes on the stack, before the next
/// pick, and the active player's all go on before the other player is asked.
#[test]
fn each_is_aimed_before_the_next_pick_and_the_active_player_goes_first() {
    let (mut t, c) = Table::new(&[ARTIST, CUTTHROAT, WRATH], &[]);
    // The other player's are the older ones.
    let (their_artist, their_cutthroat) = (t.put(c[0], 1, Zone::Battlefield), t.put(c[1], 1, Zone::Battlefield));
    let (my_artist, my_cutthroat) = (t.put(c[0], 0, Zone::Battlefield), t.put(c[1], 0, Zone::Battlefield));
    t.cast(c[2], FOR_WRATH);

    // An Artist sees all four deaths, and a Cutthroat its own side's two.
    let mut aimed = 0;
    let mut asked = Vec::new();
    while let Some(open) = t.s.pending_choice.clone() {
        if let Some((who, labels)) = t.asked() {
            asked.push(who);
            assert_eq!(aimed, t.stack().iter().filter(|s| [my_artist, their_artist].contains(s)).count(),
                "every Artist on the stack has its target");
            // The Cutthroat's first, as long as there are any.
            t.pick(labels.iter().position(|l| l.starts_with("Zulaport")).expect("one of each is left"));
        } else {
            assert!(matches!(open.kind, ChoiceKind::ChooseTargets { .. }), "{open:?}");
            t.aim(ObjectOrPlayer::Player(1 - open.choosing_player));
            aimed += 1;
        }
    }
    assert_eq!(asked, [0, 0, 1, 1]);
    let each = |a, b| [vec![b; 2], vec![a; 4]].concat();
    assert_eq!(t.stack(), [each(my_artist, my_cutthroat), each(their_artist, their_cutthroat)].concat());
}

/// Putting an ability on the stack can trigger another: Tethered Skirge
/// becomes the target of Aether Charge's. That one is not part of the batch
/// being ordered. It goes on the stack after all of them.
#[test]
fn an_ability_triggered_while_ordering_waits_for_the_next_batch() {
    let (mut t, c) = Table::new(&[CHARGE, WARDEN, TREMORS, arcana_cards::ulg::tethered_skirge::register,
        arcana_cards::jmp::rumbling_baloth::register], &[0]);
    let charge = t.put(c[0], 0, Zone::Battlefield);
    let warden = t.put(c[1], 0, Zone::Battlefield);
    let tremors = t.put(c[2], 0, Zone::Battlefield);
    let skirge = t.put(c[3], 0, Zone::Battlefield);
    t.cast(c[4], &[(ManaColor::Green, 4)]);

    assert_eq!(t.asked().unwrap().1.len(), 3);
    t.pick(0);
    t.aim(ObjectOrPlayer::Object(skirge));
    let was_targeted = t.s.event_log.iter().any(|e|
        matches!(e, arcana_core::events::GameEvent::BecomesTarget { target, .. } if *target == skirge));
    assert!(was_targeted, "the Skirge's ability has been set off");
    let (_, left) = t.asked().expect("two of the batch are left");
    assert_eq!(left, ["Soul Warden: Rumbling Baloth entered", "Impact Tremors: Rumbling Baloth entered"]);
    t.pick(1);
    assert_eq!(t.asked(), None);
    assert_eq!(t.stack(), [charge, tremors, warden, skirge]);
}

/// The question says nothing of cards its player cannot see: two cards the
/// opponent drew are alike, whatever they are. One the player knows is not.
#[test]
fn hidden_cards_do_not_show_in_the_question() {
    for knows_one in [false, true] {
        let (mut t, c) = Table::new(
            &[arcana_cards::leg::underworld_dreams::register, BEARS, LIONS, arcana_cards::m19::divination::register], &[0]);
        let dreams = t.put(c[0], 1, Zone::Battlefield);
        for card in [c[1], c[2]] {
            let id = t.put(card, 0, Zone::Library(0));
            t.s.player_mut(0).library_top_to_bottom.push(id);
            if knows_one && card == c[2] { t.s.player_mut(1).known_cards.insert(id); }
        }
        t.cast(c[3], &[(ManaColor::Blue, 3)]);
        assert_eq!(t.s.objects.count_in_zone(Zone::Hand(0)), 2, "two different cards were drawn");
        if knows_one {
            assert_eq!(t.asked().unwrap(), (1, vec![
                "Underworld Dreams: the opponent drew a card, #1".into(), "Underworld Dreams: the opponent drew a card, #2".into()]));
        } else {
            assert_eq!((t.asked(), t.stack()), (None, vec![dreams, dreams]));
        }
    }
}
