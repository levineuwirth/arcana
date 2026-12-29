// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5og: a printed "Prevent all damage that would be dealt to this
//! creature" shields that permanent, "other creatures you control" shields
//! all but it, and neither shields anything once the card has lost its
//! abilities or left. Nor does it stop damage that can't be prevented.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerInfo, BlockerInfo, CombatState};
use arcana_core::effects::{Effect, KeywordAbility as K};
use arcana_core::engine::step;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::replacement::ReplacementDuration;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add_to(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    let chars = registry().get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

fn add(s: &mut GameState, name: &str, owner: PlayerId) -> ObjectId {
    let id = add_to(s, name, Zone::Battlefield, owner);
    s.after_enter_battlefield(id);
    let o = s.objects.get_mut(id).unwrap();
    o.status.summoning_sick = false;
    // Not cast, so it doesn't enter with these by itself.
    if name == "Woolly Razorback" {
        o.add_counters(CounterKind::Named(registry().interner().lookup("ice").unwrap()), 3);
    }
    id
}

/// A bear that is also a `kind`.
fn a(s: &mut GameState, kind: &str, owner: PlayerId) -> ObjectId {
    let id = add(s, "Grizzly Bears", owner);
    let kind = registry().interner().lookup(kind).unwrap();
    s.objects.get_mut(id).unwrap().characteristics.subtypes.0.insert(kind);
    id
}

/// One blow, as the printed lines speak of it: `me` controls the card.
struct Blow<'a> {
    s: &'a GameState,
    card: ObjectId,
    me: PlayerId,
    by: ObjectId,
    to: DamageTarget,
    combat: bool,
}

impl Blow<'_> {
    fn is(&self, id: ObjectId, kind: &str) -> bool {
        let kind = registry().interner().lookup(kind).unwrap();
        self.s.objects.get(id).unwrap().characteristics.subtypes.contains(kind)
    }
    fn is_artifact_creature(&self, id: ObjectId) -> bool {
        let types = self.s.objects.get(id).unwrap().characteristics.types;
        types.is_artifact() && types.is_creature()
    }
    fn attacks(&self, id: ObjectId) -> bool {
        self.s.combat.as_ref().is_some_and(|c| c.attackers.iter().any(|a| a.object_id == id))
    }
    fn my_turn(&self) -> bool { self.s.turn.active_player == self.me }
    /// The permanent of yours that is hit.
    fn mine(&self) -> Option<ObjectId> {
        match self.to {
            DamageTarget::Object(id) if self.s.objects.get(id).unwrap().controller == self.me => Some(id),
            _ => None,
        }
    }
    fn hits_the_card(&self) -> bool { self.to == DamageTarget::Object(self.card) }
    fn hits_an_attacker_of_mine(&self, also: impl Fn(ObjectId) -> bool) -> bool {
        self.mine().is_some_and(|id| self.attacks(id) && self.s.is_creature_now(id) && also(id))
    }
}

type Shields = fn(&Blow) -> bool;

/// Each card, and which blows its printed line prevents.
const CARDS: &[(&str, Shields)] = &[
    ("Dawn Elemental", |b| b.hits_the_card()),
    ("Sevinne, the Chronoclasm", |b| b.hits_the_card()),
    ("Diamond Weapon", |b| b.combat && b.hits_the_card()),
    ("Guard Gomazoa", |b| b.combat && b.hits_the_card()),
    ("Seraph of the Sword", |b| b.combat && b.hits_the_card()),
    ("Fog Bank", |b| b.combat && (b.hits_the_card() || b.by == b.card)),
    ("Woolly Razorback", |b| b.combat && b.by == b.card),
    ("Frodo, Determined Hero", |b| b.my_turn() && b.hits_the_card()),
    ("Guardian Naga", |b| b.my_turn() && b.hits_the_card()),
    ("Sanwell, Avenger Ace", |b| b.hits_the_card()
        && b.s.objects.iter().any(|o| o.controller == b.me && b.attacks(o.id) && b.is_artifact_creature(o.id))),
    ("Argothian Pixies", |b| b.hits_the_card() && b.is_artifact_creature(b.by)),
    ("Marble Priest", |b| b.combat && b.hits_the_card() && b.is(b.by, "Wall")),
    ("Wall of Putrid Flesh", |b| b.hits_the_card() && !b.s.objects.get(b.by).unwrap().attachments.is_empty()),
    ("Crystal Barricade", |b| !b.combat && !b.hits_the_card() && b.mine().is_some()),
    ("Tajic, Legion's Edge", |b| !b.combat && !b.hits_the_card() && b.mine().is_some()),
    ("The Wanderer", |b| !b.combat && !b.hits_the_card() && (b.mine().is_some() || b.to == DamageTarget::Player(b.me))),
    ("Drogskol Reinforcements", |b| !b.combat && b.mine().is_some_and(|id| b.is(id, "Spirit"))),
    ("Rescue Retriever", |b| b.hits_an_attacker_of_mine(|id| id != b.card && b.is(id, "Soldier"))),
    ("Iroas, God of Victory", |b| b.hits_an_attacker_of_mine(|_| true)),
    ("Losheel, Clockwork Scholar", |b| b.combat && b.hits_an_attacker_of_mine(|id| b.is_artifact_creature(id))),
    ("Goldbug, Humanity's Ally", |b| b.combat && b.hits_an_attacker_of_mine(|id| b.is(id, "Human"))),
    ("New Master of Arms", |b| b.combat && b.s.objects.get(b.by).unwrap().status.tapped
        && b.s.combat.as_ref().is_some_and(|c| c.blockers.iter().any(|x| x.object_id == b.by))),
];

/// `me` has the card in `turn`'s turn, beside creatures of each kind on both
/// sides. In a fight the active player's all attack but the last, a second
/// bear, and the other player's block, a Wall tapped. Returns the card and
/// every creature.
fn board(name: &str, me: PlayerId, turn: PlayerId, fight: bool) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut s = GameState::new(2, 7);
    s.turn.active_player = turn;
    let card = add(&mut s, name, me);
    let mut sides = [vec![], vec![]];
    for p in [me, 1 - me] {
        let side = &mut sides[p as usize];
        for kind in ["Soldier", "Human", "Spirit"] { side.push(a(&mut s, kind, p)); }
        side.push(add(&mut s, "Memnite", p));
        let wall = add(&mut s, "Wall of Stone", p);
        s.objects.get_mut(wall).unwrap().status.tapped = true;
        side.push(wall);
        let enchanted = add(&mut s, "Grizzly Bears", p);
        let aura = add(&mut s, "Holy Strength", p);
        Effect::Attach { equipment_or_aura: aura, target: enchanted }.execute(&mut s);
        side.push(enchanted);
        side.push(add(&mut s, "Grizzly Bears", p));
    }
    if fight {
        let mut attackers = sides[turn as usize][..6].to_vec();
        if turn == me { attackers.push(card) }
        let mut c = CombatState::new();
        for &object_id in &attackers {
            c.attackers.push(AttackerInfo { object_id, defending_player: 1 - turn,
                defending_planeswalker: None, blocked_by: vec![], is_blocked: false });
        }
        for (i, &object_id) in sides[1 - turn as usize][..6].iter().enumerate() {
            c.blockers.push(BlockerInfo { object_id, blocking: attackers[i] });
            c.attackers[i].blocked_by.push(object_id);
            c.attackers[i].is_blocked = true;
        }
        s.combat = Some(c);
    }
    let all = [vec![card], sides.concat()].concat();
    (s, card, all)
}

/// Every blow by each creature to each creature and player, in combat and
/// out of it, that is not dealt.
fn prevented(s: &GameState, card: ObjectId, me: PlayerId, all: &[ObjectId]) -> Vec<(ObjectId, DamageTarget, bool)> {
    blows(s, card, me, all).filter(|b| s.replace_damage(b.by, b.to, 3, b.combat).is_none())
        .map(|b| (b.by, b.to, b.combat)).collect()
}

fn blows<'a>(s: &'a GameState, card: ObjectId, me: PlayerId, all: &'a [ObjectId]) -> impl Iterator<Item = Blow<'a>> {
    let to = [0, 1].map(DamageTarget::Player).into_iter().chain(all.iter().map(|&id| DamageTarget::Object(id)));
    to.flat_map(move |to| all.iter().flat_map(move |&by| [false, true].map(|combat| Blow { s, card, me, by, to, combat })))
}

#[test]
fn each_card_shields_what_it_says_and_nothing_else() {
    for &(name, shields) in CARDS {
        let mut seen = 0;
        for (me, turn) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            for fight in [false, true] {
                let (s, card, all) = board(name, me, turn, fight);
                let expected: Vec<_> = blows(&s, card, me, &all).filter(|b| shields(b))
                    .map(|b| (b.by, b.to, b.combat)).collect();
                assert_eq!(prevented(&s, card, me, &all), expected,
                    "{name} ({card}) of player {me} in player {turn}'s turn, fight: {fight}");
                seen += expected.len();
            }
        }
        assert!(seen > 0, "{name} shields something");
    }
}

/// The shield is an ability of the card: gone while the card has none, back
/// when it has them again, and gone for good with the card.
#[test]
fn no_shield_without_the_ability() {
    for &(name, _) in CARDS {
        let (mut s, card, all) = board(name, 0, 0, true);
        let whole = prevented(&s, card, 0, &all);
        assert!(!whole.is_empty(), "{name}");
        let blank = add(&mut s, "Grizzly Bears", 1);
        s.add_continuous_effect(ContinuousEffect::lose_all_abilities(blank, card, Duration::WhileSourceOnBattlefield));
        assert_eq!(prevented(&s, card, 0, &all), [], "{name} without its abilities");
        s.move_object_to_zone(blank, Zone::Graveyard(1), MoveCause::StateBasedAction);
        assert_eq!(prevented(&s, card, 0, &all), whole, "{name} with them again");
        s.move_object_to_zone(card, Zone::Graveyard(0), MoveCause::StateBasedAction);
        assert_eq!(prevented(&s, card, 0, &all[1..]), [], "{name} has left");
    }
}

/// Two of a kind: each looks after itself, and each after the other.
#[test]
fn a_second_copy_is_another_creature() {
    for (name, itself, other) in [("Dawn Elemental", true, true), ("Tajic, Legion's Edge", true, true)] {
        let mut s = GameState::new(2, 7);
        let ids = [0, 0, 1].map(|p| add(&mut s, name, p));
        let bear = add(&mut s, "Grizzly Bears", 1);
        let safe = |s: &GameState, id| s.replace_damage(bear, DamageTarget::Object(id), 3, false).is_none();
        // Tajic of player 1 has no other to look after it.
        assert_eq!(ids.map(|id| safe(&s, id)), [itself, other, name == "Dawn Elemental"], "{name}");
        s.move_object_to_zone(ids[1], Zone::Graveyard(0), MoveCause::StateBasedAction);
        assert_eq!(safe(&s, ids[0]), name == "Dawn Elemental", "{name} alone");
    }
}

/// Goldbug's back face has no such line.
#[test]
fn goldbug_shields_from_the_front_only() {
    let (mut s, card, all) = board("Goldbug, Humanity's Ally", 0, 0, true);
    let back = registry().get(registry().card_id_by_name("Goldbug, Humanity's Ally").unwrap()).unwrap()
        .alternate_face.as_ref().and_then(|a| a.as_transform()).unwrap();
    s.objects.get_mut(card).unwrap().back_face_characteristics = Some(back.characteristics.clone());
    assert!(!prevented(&s, card, 0, &all).is_empty());
    Effect::Transform { target: card }.execute(&mut s);
    assert_eq!(s.objects.get(card).unwrap().visible_face, 1);
    assert_eq!(prevented(&s, card, 0, &all), []);
}

/// Woolly Razorback deals its damage and may attack once the ice is gone.
#[test]
fn woolly_razorback_thaws() {
    let mut s = GameState::new(2, 7);
    let card = add(&mut s, "Woolly Razorback", 0);
    let ice = CounterKind::Named(registry().interner().lookup("ice").unwrap());
    for left in [2, 1, 0] {
        let hits = |s: &GameState, combat| s.replace_damage(card, DamageTarget::Player(1), 7, combat).is_some();
        assert_eq!((hits(&s, true), hits(&s, false), s.has_keyword(card, &K::Defender)), (false, true, true));
        Effect::RemoveCounters { target: card, kind: ice, count: 1 }.execute(&mut s);
        assert_eq!(s.objects.get(card).unwrap().counters.get(&ice).copied().unwrap_or(0), left);
        assert_eq!((hits(&s, true), s.has_keyword(card, &K::Defender)), (left == 0, left > 0));
    }
}

/// "Damage can't be prevented": no shield holds, whoever controls the card,
/// for as long as the card is there and has the line.
#[test]
fn damage_that_cant_be_prevented_gets_through_every_shield() {
    for &(name, _) in CARDS {
        let (s, card, all) = board(name, 0, 0, true);
        let whole = prevented(&s, card, 0, &all);
        for (says_so, owner) in [("Sunspine Lynx", 0), ("Sunspine Lynx", 1), ("Spider-Punk", 1), ("Kevin, Questing Dragon", 0)] {
            let mut s = s.clone();
            let says_so_id = add(&mut s, says_so, owner);
            assert_eq!(prevented(&s, card, 0, &all), [], "{name} beside {says_so} of player {owner}");
            let blank = add(&mut s, "Grizzly Bears", 1);
            s.add_continuous_effect(ContinuousEffect::lose_all_abilities(blank, says_so_id, Duration::WhileSourceOnBattlefield));
            assert_eq!(prevented(&s, card, 0, &all), whole, "{says_so} without its abilities");
            s.move_object_to_zone(blank, Zone::Graveyard(1), MoveCause::StateBasedAction);
            assert_eq!(prevented(&s, card, 0, &all), [], "{says_so} with them again");
            s.move_object_to_zone(says_so_id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
            assert_eq!(prevented(&s, card, 0, &all), whole, "{says_so} has left");
        }
    }
}

/// Malignus speaks of its own damage, Questing Beast of combat damage by
/// its controller's creatures.
#[test]
fn malignus_and_questing_beast_speak_of_some_damage() {
    for (name, me) in [("Malignus", 0), ("Malignus", 1), ("Questing Beast", 0), ("Questing Beast", 1)] {
        let mut s = GameState::new(2, 7);
        let card = add(&mut s, name, me);
        let [mine, theirs] = [me, 1 - me].map(|p| add(&mut s, "Grizzly Bears", p));
        let shielded = add(&mut s, "Dawn Elemental", 1 - me);
        for by in [card, mine, theirs] {
            for combat in [false, true] {
                let dealt = s.replace_damage(by, DamageTarget::Object(shielded), 3, combat).is_some();
                let expected = if name == "Malignus" { by == card } else { combat && by != theirs };
                assert_eq!(dealt, expected, "{name} of player {me}: by {by}, combat: {combat}");
            }
        }
    }
}

/// Protection prevents damage too, as a "prevent the next 3 damage" does. An
/// effect that changes damage without preventing it goes on applying.
#[test]
fn what_else_cant_and_can_change_it() {
    let hit = |s: &GameState, by, to, amount| {
        let mut s = s.clone();
        s.deal_damage(by, DamageTarget::Object(to), amount, false);
        s.objects.get(to).unwrap().damage_marked
    };
    let mut s = GameState::new(2, 7);
    let red = add(&mut s, "Wall of Stone", 0);
    let [firewalker, wurm] = ["Kor Firewalker", "Craw Wurm"].map(|n| add(&mut s, n, 1));
    Effect::PreventDamage { target: DamageTarget::Object(wurm), amount: Some(3), duration: ReplacementDuration::EndOfTurn }.execute(&mut s);
    assert_eq!((hit(&s, red, firewalker, 5), hit(&s, red, wurm, 5)), (0, 2));
    let lynx = add(&mut s, "Sunspine Lynx", 0);
    assert_eq!((hit(&s, red, firewalker, 5), hit(&s, red, wurm, 5)), (5, 5));
    // "It deals 3 damage instead."
    let presence = add(&mut s, "Divine Presence", 1);
    assert_eq!((hit(&s, red, firewalker, 5), hit(&s, red, wurm, 5)), (3, 3));
    s.move_object_to_zone(presence, Zone::Graveyard(1), MoveCause::StateBasedAction);
    s.move_object_to_zone(lynx, Zone::Graveyard(0), MoveCause::StateBasedAction);
    assert_eq!((hit(&s, red, firewalker, 5), hit(&s, red, wurm, 5)), (0, 2));
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, registry());
    let action = legal.iter().find(|a| want(a)).unwrap_or_else(|| panic!("no {what} in {legal:?}")).clone();
    step(s, action, registry()).0
}

/// Player 0's first main phase.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = add_to(&mut s, "Forest", Zone::Library(p), p);
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

/// `attacker` attacks, `blocker` blocks it if it can, and the combat is over.
fn fight(mut s: GameState, attacker: ObjectId, blocker: ObjectId) -> GameState {
    while s.turn.phase != Phase::PostCombatMain {
        s = act(s, "way on", |x| match x {
            Action::DeclareAttackers { attackers } => attackers.iter().any(|x| x.attacker == attacker),
            Action::DeclareBlockers { blockers } => blockers.iter().any(|x| x.blocker == blocker),
            _ => x.is_pass(),
        });
    }
    s
}

/// Player 0 casts Lightning Bolt at `target`.
fn bolt(mut s: GameState, target: ObjectId) -> GameState {
    let bolt = add_to(&mut s, "Lightning Bolt", Zone::Hand(0), 0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    s = act(s, "Lightning Bolt", |x| matches!(x, Action::CastSpell { object_id, targets, .. } if *object_id == bolt
        && matches!(targets.targets[..], [TargetChoice::Object(t) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(t))] if t == target)));
    while !s.stack.is_empty() { s = act(s, "a pass", |x| x.is_pass()); }
    s
}

fn there(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

/// Played: Fog Bank stops a wurm and hurts nobody, and a Lightning Bolt
/// kills it. Dawn Elemental survives both.
#[test]
fn a_block_and_a_lightning_bolt() {
    for (name, survives) in [("Fog Bank", false), ("Dawn Elemental", true)] {
        let mut s = table();
        let [wurm, card] = [("Craw Wurm", 0), ("Grizzly Bears", 1)].map(|(n, p)| add(&mut s, n, p));
        // The bear blocks and dies; the card in its place does not.
        assert!(!there(&fight(s.clone(), wurm, card), card));
        s.move_object_to_zone(card, Zone::Graveyard(1), MoveCause::StateBasedAction);
        let card = add(&mut s, name, 1);
        let s = fight(s, wurm, card);
        assert!(there(&s, wurm) && there(&s, card), "{name} blocked");
        assert_eq!(s.player(1).life, 20);
        assert_eq!(s.objects.get(wurm).unwrap().damage_marked, if name == "Fog Bank" { 0 } else { 3 }, "{name} dealt");
        assert_eq!(there(&bolt(s, card), card), survives, "{name} and Lightning Bolt");
    }

    // With Sunspine Lynx neither survives the block.
    for name in ["Fog Bank", "Dawn Elemental"] {
        let mut s = table();
        let [wurm, _] = ["Craw Wurm", "Sunspine Lynx"].map(|n| add(&mut s, n, 0));
        let card = add(&mut s, name, 1);
        assert!(!there(&fight(s, wurm, card), card), "{name}");
    }
}
