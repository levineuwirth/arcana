// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ob: "During your turn, this creature has first strike", and the other
//! static abilities that hold in their controller's turn alone. Every card is
//! put beside one creature of each kind, for each player, and asked in both
//! players' turns: exactly what it names changes, and only in the right turn.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility as K};
use arcana_core::engine::{step, try_step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// What stands beside the card. All but the Vehicle are Grizzly Bears, each
/// with one thing more.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind { Plain, Artifact, Legendary, Saga, Enchantment, Token, Commander, Counter, Mount, Vehicle }
use Kind::*;

const KINDS: [Kind; 10] = [Plain, Artifact, Legendary, Saga, Enchantment, Token, Commander, Counter, Mount, Vehicle];
const CREATURES: &[Kind] = &[Plain, Artifact, Legendary, Saga, Enchantment, Token, Commander, Counter, Mount];

fn put(s: &mut GameState, kind: Kind, owner: PlayerId) -> ObjectId {
    if kind == Vehicle { return add(s, "Smuggler's Copter", Zone::Battlefield, owner) }
    let id = add(s, "Grizzly Bears", Zone::Battlefield, owner);
    let subtype = |name| registry().interner().lookup(name).unwrap();
    let o = s.objects.get_mut(id).unwrap();
    let c = &mut o.characteristics;
    match kind {
        Artifact => c.types = TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        Enchantment => c.types = TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        Legendary => c.supertypes = SupertypeSet(SupertypeSet::LEGENDARY),
        Saga => { c.subtypes.0.insert(subtype("Saga")); }
        Mount => { c.subtypes.0.insert(subtype("Mount")); }
        Token => o.is_token = true,
        Commander => o.is_commander = true,
        Counter => o.add_counters(CounterKind::PlusOnePlusOne, 1),
        Plain | Vehicle => {}
    }
    id
}

/// What is gained: keywords, and power and toughness.
type Gain = (Vec<K>, i32, i32);

/// The card, what it gains itself, which others of its controller gain
/// something, and what.
fn rows() -> Vec<(&'static str, Gain, &'static [Kind], Gain)> {
    let ward = || K::Ward(ManaCost::parse("{2}").unwrap());
    let own = [
        ("Ahn-Crop Invader", vec![K::FirstStrike]),
        ("Alpharael, Dreaming Acolyte", vec![K::Deathtouch]),
        ("Avatar Kyoshi, Earthbender", vec![K::Hexproof]),
        ("Bearer of Glory", vec![K::FirstStrike]),
        ("Cait, Cage Brawler", vec![K::Indestructible]),
        ("Cid, Freeflier Pilot", vec![K::Flying]),
        ("Duelist of Deep Faith", vec![K::FirstStrike]),
        ("Embereth Skyblazer", vec![K::Flying]),
        ("Faithful Pikemaster", vec![K::FirstStrike]),
        ("Freya Crescent", vec![K::Flying]),
        ("Gnoll Hunting Party", vec![K::FirstStrike]),
        ("Gruul Spellbreaker", vec![K::Hexproof]),
        ("Kain, Traitorous Dragoon", vec![K::Flying]),
        ("Leonin Surveyor", vec![K::FirstStrike]),
        ("Null Group Biological Assets", vec![K::FirstStrike]),
        ("Pompous Gadabout", vec![K::Hexproof]),
        ("Radha, Heart of Keld", vec![K::FirstStrike]),
        ("Ratcatcher Trainee", vec![K::FirstStrike]),
        ("Razorkin Needlehead", vec![K::FirstStrike]),
        ("Shao Jun", vec![K::Flying, K::FirstStrike]),
        ("Shocker, Unshakable", vec![K::FirstStrike]),
        ("Spartan Veteran", vec![K::FirstStrike]),
        ("Spider-Girl, Legacy Hero", vec![K::Flying]),
        ("Spiteful Prankster", vec![K::FirstStrike]),
        ("Sun-Spider, Nimble Webber", vec![K::Flying]),
        ("Sunlit Hoplite", vec![K::FirstStrike]),
        ("The River Warlock", vec![K::Flying, K::Lifelink, K::Indestructible]),
        ("Thrun, Breaker of Silence", vec![K::Indestructible]),
        ("Tonberry", vec![K::FirstStrike, K::Deathtouch]),
        ("Triumphant Adventurer", vec![K::FirstStrike]),
    ];
    let none = || (Vec::new(), 0, 0);
    let three = || (vec![K::Trample, K::Lifelink, ward()], 0, 0);
    let mut rows: Vec<(_, Gain, &'static [Kind], Gain)> = own.into_iter().map(|(name, k)| (name, (k, 0, 0), &[][..], none())).collect();
    rows.extend([
        ("Skophos Reaver", (vec![], 2, 0), &[][..], none()),
        ("Snowmelt Stag", (vec![], 3, -3), &[], none()),
        ("Anara, Wolvid Familiar", none(), &[Commander], (vec![K::Indestructible], 0, 0)),
        ("Bayek of Siwa", none(), &[Artifact, Legendary, Saga], (vec![K::DoubleStrike], 0, 0)),
        ("Inspiring Paladin", (vec![K::FirstStrike], 0, 0), &[Counter], (vec![K::FirstStrike], 0, 0)),
        ("Miriam, Herd Whisperer", none(), &[Mount, Vehicle], (vec![K::Hexproof], 0, 0)),
        ("Mite Overseer", none(), &[Token], (vec![K::FirstStrike], 1, 0)),
        ("Nahiri, Storm of Stone", none(), CREATURES, (vec![K::FirstStrike], 0, 0)),
        ("Prava of the Steel Legion", none(), &[Token], (vec![], 1, 4)),
        ("Yuna, Hope of Spira", three(), &[Enchantment], three()),
    ]);
    rows
}

/// Keywords in a fixed order, with repeats, and power and toughness.
fn looks(s: &GameState, id: ObjectId) -> (Vec<String>, Option<i32>, Option<i32>) {
    let mut keywords: Vec<_> = s.compute_characteristics(id).unwrap().keywords.iter().map(|k| format!("{k:?}")).collect();
    keywords.sort();
    (keywords, s.computed_power(id), s.computed_toughness(id))
}

fn plus(was: (Vec<String>, Option<i32>, Option<i32>), gain: &Gain) -> (Vec<String>, Option<i32>, Option<i32>) {
    let (mut keywords, power, toughness) = was;
    keywords.extend(gain.0.iter().map(|k| format!("{k:?}")));
    keywords.sort();
    (keywords, power.map(|n| n + gain.1), toughness.map(|n| n + gain.2))
}

#[test]
fn each_card_gives_what_it_names_in_its_controllers_turn() {
    let rows = rows();
    assert_eq!(rows.len(), 40);
    for (name, own, who, gain) in rows {
        for me in [0, 1] {
            let mut s = GameState::new(2, 7);
            let board: Vec<_> = [0, 1].into_iter().flat_map(|p| KINDS.map(|kind| (p, kind))).map(|(p, kind)| (p, kind, put(&mut s, kind, p))).collect();
            // As printed, before anything applies.
            let before: Vec<_> = board.iter().map(|(.., id)| looks(&s, *id)).collect();
            let card = add(&mut s, name, Zone::Battlefield, me);
            let printed = {
                let mut blank = s.clone();
                blank.turn.active_player = 1 - me;
                looks(&blank, card)
            };
            // Gruul Spellbreaker's riot gives it a counter.
            let o = s.objects.get(card).unwrap();
            let counters = o.count_counters(CounterKind::PlusOnePlusOne) as i32;
            assert_eq!(printed.0.len(), o.characteristics.keywords.len(), "{name} in the other turn");
            assert_eq!(printed.1, o.characteristics.power.and_then(|n| n.resolve(None)).map(|n| n + counters), "{name} in the other turn");
            for turn in [0, 1] {
                s.turn.active_player = turn;
                let holds = turn == me;
                assert_eq!(looks(&s, card), if holds { plus(printed.clone(), &own) } else { printed.clone() }, "{name} itself, player {turn}'s turn");
                for ((p, kind, id), was) in board.iter().zip(&before) {
                    let gets = holds && *p == me && who.contains(kind);
                    assert_eq!(looks(&s, *id), if gets { plus(was.clone(), &gain) } else { was.clone() },
                        "{name} of player {me}, {kind:?} of player {p}, player {turn}'s turn");
                }
            }
            // Without its abilities it gives nothing.
            s.turn.active_player = me;
            Effect::InstallContinuousEffect { effect: ContinuousEffect::lose_all_abilities(card, card, Duration::EndOfTurn) }.execute(&mut s);
            assert!(looks(&s, card).0.is_empty(), "{name}");
            for ((.., id), was) in board.iter().zip(&before) { assert_eq!(looks(&s, *id), *was, "{name}"); }
        }
    }
}

/// "Equipped creature gets +2/+0 and has first strike", in the turn of the
/// Equipment's controller.
#[test]
fn quick_draw_katana_is_drawn_in_its_controllers_turn() {
    let mut s = GameState::new(2, 7);
    let bears = [0, 0, 1].map(|p| put(&mut s, Plain, p));
    let katana = add(&mut s, "Quick-Draw Katana", Zone::Battlefield, 0);
    let was = looks(&s, bears[0]);
    let gain = (vec![K::FirstStrike], 2, 0);
    for equipped in bears {
        s.objects.get_mut(katana).unwrap().attached_to = Some(equipped);
        for turn in [0, 1] {
            s.turn.active_player = turn;
            for id in bears {
                let gets = turn == 0 && id == equipped;
                assert_eq!(looks(&s, id), if gets { plus(was.clone(), &gain) } else { was.clone() });
            }
        }
    }
}

/// Base power and toughness: a counter still counts.
#[test]
fn snowmelt_stag_changes_its_base_size() {
    let mut s = GameState::new(2, 7);
    let stag = add(&mut s, "Snowmelt Stag", Zone::Battlefield, 0);
    s.objects.get_mut(stag).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    let size = |s: &GameState| (s.computed_power(stag), s.computed_toughness(stag));
    s.turn.active_player = 0;
    assert_eq!(size(&s), (Some(6), Some(3)));
    s.turn.active_player = 1;
    assert_eq!(size(&s), (Some(3), Some(6)));
}

/// `turn`'s main phase, `me` to act with this much red mana.
fn main_phase(s: &GameState, turn: PlayerId, me: PlayerId, red: u32) -> GameState {
    let mut s = s.clone();
    s.turn.active_player = turn;
    (s.turn.phase, s.turn.step) = (Phase::PreCombatMain, Step::Main);
    s.priority.give_to(me);
    if red > 0 { s.player_mut(me).mana_pool.add_mana(ManaColor::Red, red, NULL_OBJECT_ID); }
    s
}

fn cast(s: &GameState, spell: ObjectId) -> Option<Action> {
    legal_actions(s, registry()).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
}

/// "Your opponents can't cast spells during your turn."
#[test]
fn an_opponent_casts_nothing_in_your_turn() {
    for name in ["Dragonlord Dromoka", "Kutzil, Malamet Exemplar", "Tidal Barracuda", "Voice of Victory", "Myrel, Shield of Argive"] {
        let mut s = GameState::new(2, 7);
        let shocks = [0, 1].map(|p| add(&mut s, "Shock", Zone::Hand(p), p));
        let without = s.clone();
        add(&mut s, name, Zone::Battlefield, 0);
        for turn in [0, 1] {
            for me in [0, 1] {
                let a = cast(&main_phase(&without, turn, me, 1), shocks[me as usize]).expect("castable without the card");
                let now = main_phase(&s, turn, me, 1);
                let may = (turn, me) != (0, 1);
                assert_eq!(cast(&now, shocks[me as usize]).is_some(), may, "{name}: player {me} in player {turn}'s turn");
                assert_eq!(try_step(&now, a, registry()).is_ok(), may, "{name}: player {me} in player {turn}'s turn");
            }
        }
    }
}

/// "Spells your opponents cast during your turn cost {1} more to cast", and
/// for Tithe Taker their abilities too, except mana abilities.
#[test]
fn an_opponent_pays_one_more_in_your_turn() {
    for (name, abilities) in [("Tithe Taker", true), ("Paladin Class", false)] {
        let mut s = GameState::new(2, 7);
        let shocks = [0, 1].map(|p| add(&mut s, "Shock", Zone::Hand(p), p));
        let pingers = [0, 1].map(|p| add(&mut s, "Prodigal Sorcerer", Zone::Battlefield, p));
        let elves = [0, 1].map(|p| add(&mut s, "Llanowar Elves", Zone::Battlefield, p));
        add(&mut s, name, Zone::Battlefield, 0);
        let activates = |s: &GameState, id| legal_actions(s, registry()).iter().any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == id));
        for turn in [0, 1] {
            for me in [0, 1] {
                let i = me as usize;
                let more = (turn, me) == (0, 1);
                for red in 0..3 {
                    let now = main_phase(&s, turn, me, red);
                    let what = format!("{name}: player {me} in player {turn}'s turn with {red}");
                    assert_eq!(cast(&now, shocks[i]).is_some(), red > u32::from(more), "{what}");
                    assert_eq!(activates(&now, pingers[i]), red >= u32::from(more && abilities), "{what}");
                    assert!(activates(&now, elves[i]), "{what}: a mana ability");
                }
            }
        }
    }
}

/// Played: Spartan Veteran strikes first as it attacks, and not as it blocks.
#[test]
fn spartan_veteran_wins_a_fight_in_its_own_turn_only() {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = add(&mut s, "Forest", Zone::Library(p), p);
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    let veteran = add(&mut s, "Spartan Veteran", Zone::Battlefield, 0);
    let memnite = add(&mut s, "Memnite", Zone::Battlefield, 1);
    for (turn, attacker, blocker) in [(0, veteran, memnite), (1, memnite, veteran)] {
        let wanted = |s: &GameState| legal_actions(s, registry()).into_iter().find(|a| match a {
            Action::DeclareAttackers { attackers } => attackers.iter().any(|a| a.attacker == attacker),
            Action::DeclareBlockers { blockers } => blockers.iter().any(|b| b.blocker == blocker),
            _ => a.is_pass(),
        });
        let mut s = main_phase(&s, turn, turn, 0);
        while s.turn.phase != Phase::PostCombatMain {
            let a = wanted(&s).unwrap_or_else(|| legal_actions(&s, registry())[0].clone());
            s = step(s, a, registry()).0;
        }
        let there = |id| s.objects.get(id).is_some_and(|o| o.zone.is_battlefield());
        assert_eq!((there(veteran), there(memnite)), (turn == 0, false), "player {turn}'s turn");
    }
}
