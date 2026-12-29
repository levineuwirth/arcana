// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5of: "equipped" is asked of what is attached to a creature at the
//! moment, so it changes as soon as an Equipment is attached, moves or leaves.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility as K};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, owner: PlayerId) -> ObjectId {
    let id = add_to(s, name, Zone::Battlefield, owner);
    s.after_enter_battlefield(id);
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn add_to(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    let chars = registry().get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

fn attach(s: &mut GameState, equipment_or_aura: ObjectId, target: ObjectId) {
    Effect::Attach { equipment_or_aura, target }.execute(s);
    assert_eq!(s.objects.get(equipment_or_aura).unwrap().attached_to, Some(target), "attached");
}

/// Keywords in a fixed order, each once, and power and toughness.
fn looks(s: &GameState, id: ObjectId) -> (Vec<String>, i32, i32) {
    let mut keywords: Vec<_> = s.compute_characteristics(id).unwrap().keywords.iter().map(|k| format!("{k:?}")).collect();
    keywords.sort();
    keywords.dedup();
    (keywords, s.computed_power(id).unwrap(), s.computed_toughness(id).unwrap())
}

/// `player` has priority in their own first main phase, with mana to spend.
fn main_phase(s: &mut GameState, player: PlayerId) {
    s.turn.active_player = player;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(player);
}

/// Take the one legal action `wanted` picks, and pass until the stack is empty.
fn play(mut s: GameState, wanted: impl Fn(&Action) -> bool) -> GameState {
    let actions: Vec<_> = legal_actions(&s, registry()).into_iter().filter(|a| wanted(a)).collect();
    assert!(!actions.is_empty(), "no such action");
    s = step(s, actions[0].clone(), registry()).0;
    for _ in 0..8 {
        if s.stack.is_empty() { break }
        s = step(s, Action::PassPriority, registry()).0;
    }
    assert!(s.stack.is_empty());
    s
}

#[test]
fn blacksmith_s_talent_gives_its_keywords_to_equipped_creatures_in_your_turn() {
    for you in [0, 1] {
        let mut s = GameState::new(2, 7);
        let card = add_to(&mut s, "Blacksmith's Talent", Zone::Hand(you), you);
        let [bearer, other, theirs] = [you, you, 1 - you].map(|p| add(&mut s, "Grizzly Bears", p));
        let sword = add(&mut s, "Bonesplitter", you);
        let shield = add(&mut s, "Bonesplitter", 1 - you);
        attach(&mut s, shield, theirs);
        main_phase(&mut s, you);
        s.player_mut(you).mana_pool.add_mana(ManaColor::Red, 9, card);
        let gains = |s: &GameState| [bearer, other, theirs].map(|id| looks(s, id).0);
        let none = || Vec::<String>::new();
        let both = || vec!["DoubleStrike".to_string(), "Haste".to_string()];

        s = play(s, |a| matches!(a, Action::CastSpell { .. }));
        let talent = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).max().unwrap();
        for level in 1..=3 {
            assert_eq!(s.objects.get(talent).unwrap().count_counters(CounterKind::Level), level);
            assert_eq!(gains(&s), [none(), none(), none()], "level {level}");
            if level < 3 {
                s = play(s, |a| matches!(a, Action::ActivateAbility { source, ability_index, .. }
                    if *source == talent && *ability_index == level as usize - 1));
            }
        }
        attach(&mut s, sword, bearer);
        assert_eq!(gains(&s), [both(), none(), none()], "as soon as it is attached");
        s.turn.active_player = 1 - you;
        assert_eq!(gains(&s), [none(), none(), none()], "not in the other turn");
        s.turn.active_player = you;

        // Moved by its own equip ability.
        s = play(s, |a| matches!(a, Action::ActivateAbility { source, targets, .. }
            if *source == sword && targets.targets.iter().any(|t| t.object_id() == Some(other))));
        assert_eq!(gains(&s), [none(), both(), none()], "it moved");
        s.move_object_to_zone(sword, Zone::Graveyard(you), MoveCause::StateBasedAction);
        assert_eq!(gains(&s), [none(), none(), none()], "it left");
    }
}

/// Who gains something, and when.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    /// Each of your creatures that is equipped, if it is of the kind.
    Equipped,
    /// The same, or enchanted.
    EnchantedOrEquipped,
    /// The card itself while it is equipped.
    Itself,
    /// All of your creatures of the kind while the card is equipped.
    CardEquipped,
}
use When::*;

/// The card, when it gives, to which kinds (none named: any), and what:
/// keywords, and power and toughness.
type Row = (&'static str, When, &'static [&'static str], Vec<K>, i32, i32);

fn rows() -> Vec<Row> {
    vec![
        ("Dalakos, Crafter of Wonders", Equipped, &[], vec![K::Flying, K::Haste], 0, 0),
        ("Firion, Wild Rose Warrior", Equipped, &[], vec![K::Haste], 0, 0),
        ("Kemba, Kha Enduring", Equipped, &[], vec![], 1, 1),
        ("Kor Blademaster", Equipped, &["Warrior"], vec![K::DoubleStrike], 0, 0),
        ("Stone Haven Outfitter", Equipped, &[], vec![], 1, 1),
        ("The Bringer of the Red Beard", Equipped, &[], vec![], 1, 0),
        ("The Keeper of Four Scythes", Equipped, &[], vec![], 1, 1),
        ("Grusilda, Monster Masher", EnchantedOrEquipped, &[], vec![K::Menace], 0, 0),
        ("Halvar, God of Battle", EnchantedOrEquipped, &[], vec![K::DoubleStrike], 0, 0),
        ("Koll, the Forgemaster", EnchantedOrEquipped, &["token"], vec![], 1, 1),
        ("Cloud, Planet's Champion", Itself, &[], vec![K::DoubleStrike, K::Indestructible], 0, 0),
        ("Fireblade Charger", Itself, &[], vec![K::Haste], 0, 0),
        ("Leonin Lightbringer", Itself, &[], vec![], 1, 1),
        ("Auriok Steelshaper", CardEquipped, &["Soldier", "Knight"], vec![], 1, 1),
        ("Raksha Golden Cub", CardEquipped, &["Cat"], vec![K::DoubleStrike], 2, 2),
    ]
}

/// The kinds a bear is given one of.
const KINDS: [&str; 6] = ["Bear", "Warrior", "Soldier", "Knight", "Cat", "token"];

fn is_kind(s: &GameState, id: ObjectId, kind: &str) -> bool {
    let o = s.objects.get(id).unwrap();
    if kind == "token" { return o.is_token }
    registry().interner().lookup(kind).is_some_and(|k| o.characteristics.subtypes.contains(k))
}

/// An Equipment or an Aura that changes nothing by itself.
fn blank(s: &mut GameState, name: &str, owner: PlayerId) -> ObjectId {
    let id = add_to(s, name, Zone::Battlefield, owner);
    s.objects.get_mut(id).unwrap().characteristics.static_abilities = None;
    id
}

/// Each card beside one bear of each kind for each player. An Equipment of
/// either player's, then an Aura, goes from one creature to the next, and at
/// every stop exactly the right creatures have gained the right thing.
#[test]
fn each_card_asks_what_is_attached_at_the_moment() {
    for (name, when, kinds, keywords, power, toughness) in rows() {
        for (me, turn) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let mut s = GameState::new(2, 7);
            s.turn.active_player = turn;
            let card = add(&mut s, name, me);
            let mut all = vec![card];
            for owner in [0, 1] {
                for kind in KINDS {
                    let id = add(&mut s, "Grizzly Bears", owner);
                    let o = s.objects.get_mut(id).unwrap();
                    if kind == "token" { o.is_token = true }
                    else { o.characteristics.subtypes.0.insert(registry().interner().lookup(kind).unwrap()); }
                    all.push(id);
                }
            }
            let bare: Vec<_> = all.iter().map(|&id| looks(&s, id)).collect();
            let things = [("Bonesplitter", me), ("Bonesplitter", 1 - me), ("Pacifism", me)];
            for (thing, owner) in things {
                let equipment = thing == "Bonesplitter";
                let on = blank(&mut s, thing, owner);
                for &wearer in &all {
                    attach(&mut s, on, wearer);
                    for (&id, bare) in all.iter().zip(&bare) {
                        let of_kind = s.objects.get(id).unwrap().controller == me
                            && (kinds.is_empty() || kinds.iter().any(|k| is_kind(&s, id, k)));
                        let gains = match when {
                            Equipped => equipment && id == wearer && of_kind,
                            EnchantedOrEquipped => id == wearer && of_kind,
                            Itself => equipment && id == wearer && id == card
                                && (turn == me || !name.starts_with("Cloud")),
                            CardEquipped => equipment && wearer == card && of_kind,
                        };
                        let mut expected = bare.clone();
                        if gains {
                            expected.0.extend(keywords.iter().map(|k| format!("{k:?}")));
                            expected.0.sort();
                            expected.0.dedup();
                            expected.1 += power;
                            expected.2 += toughness;
                        }
                        assert_eq!(looks(&s, id), expected, "{name} of player {me} in player {turn}'s turn: {id} with {thing} on {wearer}");
                    }
                }
                s.move_object_to_zone(on, Zone::Graveyard(owner), MoveCause::StateBasedAction);
                assert_eq!(all.iter().map(|&id| looks(&s, id)).collect::<Vec<_>>(), bare, "{name}: {thing} has left");
            }
        }
    }
}

/// The Bringer of the Red Beard's other line.
#[test]
fn red_creatures_get_one_power() {
    let mut s = GameState::new(2, 7);
    let [yours, theirs] = [0, 1].map(|p| {
        let id = add(&mut s, "Grizzly Bears", p);
        s.objects.get_mut(id).unwrap().characteristics.colors = ColorSet::red();
        id
    });
    let green = add(&mut s, "Grizzly Bears", 0);
    let card = add(&mut s, "The Bringer of the Red Beard", 0);
    assert_eq!([yours, theirs, green, card].map(|id| looks(&s, id).1), [3, 2, 2, 2]);
}

/// Player 0's first main phase, with cards to draw.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        for _ in 0..12 {
            let id = add_to(&mut s, "Forest", Zone::Library(p), p);
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    main_phase(&mut s, 0);
    s
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, registry());
    let action = legal.iter().find(|a| want(a)).unwrap_or_else(|| panic!("no {what} in {legal:?}")).clone();
    step(s, action, registry()).0
}

/// Pass, each trigger in the order it is listed, until `done`.
fn until(mut s: GameState, done: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if done(&s) { return s }
        let first = |a: &Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { pick: 0 }, .. });
        let nobody = |a: &Action| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())
            || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty());
        let target = |a: &Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { .. }, .. });
        s = act(s, "way on", |a| a.is_pass() || first(a) || target(a) || nobody(a));
    }
    panic!("never done: {:?}", s.turn.step);
}

fn settled(s: GameState) -> GameState { until(s, |s| s.stack.is_empty() && s.pending_choice.is_none()) }

/// Player 0 attacks with these, and what that triggers resolves.
fn attack(s: GameState, attackers: &[ObjectId]) -> GameState {
    let s = until(s, |s| legal_actions(s, registry()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
    let attackers = attackers.iter()
        .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect();
    settled(step(s, Action::DeclareAttackers { attackers }, registry()).0)
}

/// The card, two bears of yours and one of your opponent's, with these of
/// them equipped: 0 is the card, 1 and 2 are your bears, 3 is theirs.
fn board(name: &str, equipped: &[usize]) -> (GameState, [ObjectId; 4]) {
    let mut s = table();
    let ids = [(name, 0), ("Grizzly Bears", 0), ("Grizzly Bears", 0), ("Grizzly Bears", 1)].map(|(n, p)| add(&mut s, n, p));
    for &i in equipped {
        let blade = add(&mut s, "Bonesplitter", 0);
        attach(&mut s, blade, ids[i]);
    }
    (s, ids)
}

fn hand(s: &GameState) -> usize { s.objects.count_in_zone(Zone::Hand(0)) }

fn has(s: &GameState, id: ObjectId, k: K) -> bool { s.has_keyword(id, &k) }

/// "Whenever an equipped creature you control attacks", "target attacking
/// equipped creature", and the counts of equipped creatures, in an attack.
#[test]
fn an_attack_asks_who_is_equipped() {
    // Syr Gwyn: a card and a life for each equipped attacker.
    for (equipped, times) in [(&[][..], 0), (&[1], 1), (&[1, 2], 2), (&[0, 3], 0)] {
        let (s, [_, a, b, _]) = board("Syr Gwyn, Hero of Ashvale", equipped);
        let s = attack(s, &[a, b]);
        assert_eq!((hand(&s), s.player(0).life), (times, 20 - times as i32), "Syr Gwyn with {equipped:?}");
    }

    // Reyav: the attacker itself gains double strike, enchanted or equipped.
    let (mut s, [reyav, a, b, _]) = board("Reyav, Master Smith", &[1]);
    let aura = add(&mut s, "Rancor", 0);
    attach(&mut s, aura, reyav);
    let s = attack(s, &[reyav, a, b]);
    assert_eq!([reyav, a, b].map(|id| has(&s, id, K::DoubleStrike)), [true, true, false]);

    // Item Shopkeep: once for the attack, at an attacker that is equipped.
    for (equipped, menace) in [(&[][..], [false; 3]), (&[1, 3], [true, false, false])] {
        let (s, [_, a, b, theirs]) = board("Item Shopkeep", equipped);
        let s = attack(s, &[a, b]);
        assert_eq!([a, b, theirs].map(|id| has(&s, id, K::Menace)), menace, "Item Shopkeep with {equipped:?}");
    }
    let (s, [_, a, b, _]) = board("Item Shopkeep", &[1, 2]);
    let s = attack(s, &[a, b]);
    assert_eq!([a, b].iter().filter(|&&id| has(&s, id, K::Menace)).count(), 1, "one target for one attack");

    // Jor Kadeen: +X/+X, and a card with power 4 or greater.
    for (equipped, size, cards) in [(&[3][..], (2, 2), 0), (&[1], (3, 3), 0), (&[1, 2], (4, 4), 1), (&[0], (5, 3), 1)] {
        let (s, [jor, ..]) = board("Jor Kadeen, First Goldwarden", equipped);
        let s = attack(s, &[jor]);
        assert_eq!((s.computed_power(jor), s.computed_toughness(jor), hand(&s)), (Some(size.0), Some(size.1), cards), "Jor Kadeen with {equipped:?}");
    }

    // Barret: that much damage to the defending player.
    for (equipped, damage) in [(&[3][..], 0), (&[1], 1), (&[0, 1, 2], 3)] {
        let (s, [barret, ..]) = board("Barret Wallace", equipped);
        assert_eq!(attack(s, &[barret]).player(1).life, 20 - damage, "Barret with {equipped:?}");
    }

    // Cloud: a card for each that is attacking and equipped; 4 power and two
    // Bonesplitters make 8.
    for (equipped, cards, treasures) in [(&[2][..], 0, 0), (&[1, 2], 1, 0), (&[0, 0, 1], 2, 2)] {
        let (s, [cloud, a, ..]) = board("Cloud, Ex-SOLDIER", equipped);
        let before = s.objects.count_in_zone(Zone::Battlefield);
        let s = attack(s, &[cloud, a]);
        assert_eq!((hand(&s), s.objects.count_in_zone(Zone::Battlefield) - before), (cards, treasures), "Cloud with {equipped:?}");
    }
}

/// Stone Haven Outfitter, and Koll with what was on the creature as it died.
#[test]
fn a_creature_that_died_was_equipped_or_not() {
    for (equipped, cards) in [(&[][..], 0), (&[1], 1), (&[2, 3], 0)] {
        for with_its_equipment in [false, true] {
            let (mut s, [_, a, _, _]) = board("Stone Haven Outfitter", equipped);
            let blade = s.objects.get(a).unwrap().attachments.first().copied();
            s.move_object_to_zone(a, Zone::Graveyard(0), MoveCause::StateBasedAction);
            if let (true, Some(blade)) = (with_its_equipment, blade) {
                s.move_object_to_zone(blade, Zone::Graveyard(0), MoveCause::StateBasedAction);
            }
            // The triggers are found when somebody next acts.
            s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 1, NULL_OBJECT_ID);
            let s = settled(act(s, "pass", |a| a.is_pass()));
            assert_eq!(hand(&s), cards, "with {equipped:?}, the Equipment too: {with_its_equipment}");
        }
    }
}

/// Planar Cleansing destroys the creature and its Equipment together, so it
/// was equipped as it died, whichever is moved first. A creature that has
/// lost its Equipment before was not.
#[test]
fn a_sweep_takes_the_creature_and_its_equipment_together() {
    for order in [["Grizzly Bears", "Bonesplitter"], ["Bonesplitter", "Grizzly Bears"]] {
        for equipped in [true, false] {
            let mut s = table();
            add(&mut s, "Stone Haven Outfitter", 0);
            let ids = order.map(|name| add(&mut s, name, 0));
            let (bear, blade) = if order[0] == "Bonesplitter" { (ids[1], ids[0]) } else { (ids[0], ids[1]) };
            attach(&mut s, blade, bear);
            if !equipped {
                let other = add(&mut s, "Grizzly Bears", 1);
                attach(&mut s, blade, other);
            }
            let sweep = add_to(&mut s, "Planar Cleansing", Zone::Hand(0), 0);
            s.player_mut(0).mana_pool.add_mana(ManaColor::White, 6, NULL_OBJECT_ID);
            let s = settled(act(s, "Planar Cleansing", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sweep)));
            assert!([bear, blade].iter().all(|&id| s.objects.get(id).is_none()), "destroyed");
            assert_eq!(hand(&s), equipped as usize, "{order:?}, equipped: {equipped}");
        }
    }
}

/// Avacynian Missionaries transform at your end step if equipped, and Lunarch
/// Inquisitors have no such line.
#[test]
fn avacynian_missionaries_transform_only_if_equipped() {
    for equipped in [false, true] {
        let (mut s, [card, ..]) = board("Avacynian Missionaries", if equipped { &[0] } else { &[] });
        let back = registry().get(registry().card_id_by_name("Avacynian Missionaries").unwrap()).unwrap()
            .alternate_face.as_ref().and_then(|a| a.as_transform()).unwrap();
        s.objects.get_mut(card).unwrap().back_face_characteristics = Some(back.characteristics.clone());
        for turn in [1, 3] {
            s = until(s, |s| s.turn.turn_number > turn && s.turn.active_player == 1);
            assert_eq!(s.objects.get(card).unwrap().visible_face, equipped as u8, "after turn {turn}");
        }
    }
}
