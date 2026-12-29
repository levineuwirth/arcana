// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A token copy is created by the player whose spell or ability makes it, who
//! owns and controls it (CR 111.2; A1.5ek), and no permanent that enters goes on
//! triggering itself without end (A1.5ej).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::combat::CombatState;
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, card: CardId) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(engine::instantiate_card_object(reg, id, owner, zone, card));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

fn put_named(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    put(s, reg, owner, zone, reg.card_id_by_name(name).expect("a registered card"))
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..30 { put_named(&mut s, reg, p, Zone::Library(p), "Llanowar Elves"); } }
    s.priority.give_to(0);
    s
}

/// Player 0 casts `card` from hand without paying for it.
fn cast_free(s: &mut GameState, reg: &CardRegistry, card: CardId) {
    let id = put(s, reg, 0, Zone::Hand(0), card);
    Effect::CastFromHandFree { player: 0, target: id }.execute(s);
}

fn settled(s: &GameState) -> bool { s.stack_is_empty() && s.pending_choice.is_none() }

/// Play on until nothing is left to resolve; `None` if that never comes.
/// `greedy` answers each choice with the newest object on offer, and otherwise
/// the first answer is taken.
fn settle(mut s: GameState, reg: &CardRegistry, greedy: bool) -> Option<GameState> {
    for n in 0..400 {
        if (n > 3 && settled(&s)) || s.is_game_over() { return Some(s); }
        let acts = legal_actions(&s, reg);
        let newest = greedy.then(|| acts.iter().rev().find(|a|
            !matches!(a, Action::ActivateAbility { .. } | Action::CastSpell { .. })
                && ["Object(", "picked: ["].iter().any(|k| format!("{a:?}").contains(k)))).flatten();
        let act = newest.or_else(|| acts.iter().find(|a| a.is_pass())).or_else(|| acts.first())
            .expect("an action").clone();
        s = engine::step(s, act, reg).0;
    }
    None
}

/// Who controls and who owns each token called `name`.
fn tokens(s: &GameState, reg: &CardRegistry, name: &str) -> Vec<(PlayerId, PlayerId)> {
    s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && reg.interner().resolve(o.characteristics.name) == Some(name))
        .map(|o| (o.controller, o.owner)).collect()
}

fn tokens_made(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::TokenCreated { .. })).count()
}

/// How many abilities have gone on the stack and resolved.
fn resolved(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::AbilityResolved { .. })).count()
}

#[test]
fn a_token_copy_belongs_to_the_player_who_makes_it() {
    let reg = registry();
    let card = |name: &str| reg.card_id_by_name(name).expect("a registered card");

    // A spell: player 0 copies player 1's creature.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 1, Zone::Battlefield, "Savannah Lions");
    put_named(&mut s, &reg, 0, Zone::Hand(0), "Heat Shimmer");
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
    let cast = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { .. })).expect("Heat Shimmer is castable");
    let s = settle(engine::step(s, cast, &reg).0, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(0, 0)], "Heat Shimmer");
    assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::TokenCreated { controller: 0, .. })));

    // An activated ability: player 0 copies player 1's artifact.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 0, Zone::Battlefield, "Cogwork Assembler");
    let ring = put_named(&mut s, &reg, 1, Zone::Battlefield, "Sol Ring");
    s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 7, 0);
    let activate = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { .. })
            && format!("{a:?}").contains(&format!("Object({ring})"))).expect("it can copy the ring");
    let s = settle(engine::step(s, activate, &reg).0, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Sol Ring"), [(0, 0)], "Cogwork Assembler");

    // A trigger: player 1's Faerie Artisans copies the creature player 0 casts.
    let mut s = table(&reg);
    put_named(&mut s, &reg, 1, Zone::Battlefield, "Faerie Artisans");
    cast_free(&mut s, &reg, card("Savannah Lions"));
    let s = settle(s, &reg, false).unwrap();
    assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(1, 1)], "Faerie Artisans");

    // "That creature's controller creates a token", whoever's the Sovereign is
    // and so pays the {1}{G}.
    for (sovereign, lions) in [(1, 0), (0, 1)] {
        let mut s = table(&reg);
        put_named(&mut s, &reg, sovereign, Zone::Battlefield, "Bramble Sovereign");
        let id = put_named(&mut s, &reg, lions, Zone::Hand(lions), "Savannah Lions");
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        s.player_mut(sovereign).mana_pool.add_mana(ManaColor::Green, 2, 0);
        let s = settle(s, &reg, false).unwrap();
        assert_eq!(tokens(&s, &reg, "Savannah Lions"), [(lions, lions)], "player {sovereign}'s Sovereign");
    }
}

/// Both printings copy another attacker, once, when they enter from the hand
/// attacking, and otherwise do nothing.
#[test]
fn thousand_faced_shadow_copies_an_attacker_only_when_it_enters_attacking() {
    let reg = registry();
    for name in ["Thousand-Faced Shadow", "A-Thousand-Faced Shadow"] {
        // The last is put from its owner's hand under another player's control,
        // which is not "from your hand".
        for (from, controller, attacking, copies) in [(Zone::Hand(0), 0, true, 1),
            (Zone::Graveyard(0), 0, true, 0), (Zone::Hand(0), 0, false, 0), (Zone::Hand(1), 0, true, 0)]
        {
            let mut s = table(&reg);
            s.turn.phase = Phase::Combat;
            s.turn.step = Step::DeclareBlockers;
            s.combat = Some(CombatState::default());
            let lions = put_named(&mut s, &reg, 0, Zone::Hand(0), "Savannah Lions");
            Effect::PutOntoBattlefieldTappedAttacking { target: lions, controller: 0 }.execute(&mut s);
            let owner = if from == Zone::Hand(1) { 1 } else { 0 };
            let shadow = put_named(&mut s, &reg, owner, from, name);
            if attacking {
                Effect::PutOntoBattlefieldTappedAttacking { target: shadow, controller }.execute(&mut s);
            } else {
                s.move_object_to_zone(shadow, Zone::Battlefield, MoveCause::AbilityResolution);
            }
            let s = settle(s, &reg, false).expect("it settles");
            assert_eq!((tokens_made(&s), tokens(&s, &reg, "Savannah Lions").len()), (copies, copies),
                "{name}: from {from:?}, attacking {attacking}");
            assert_eq!(resolved(&s), copies, "{name}: from {from:?}, attacking {attacking}");
        }
    }
}

#[test]
fn ran_and_shaw_are_copied_once_when_cast_with_three_dragons_or_lessons() {
    let reg = registry();
    let ran = reg.card_id_by_name("Ran and Shaw").unwrap();
    for (cards, cast, copies) in [(3, true, 1), (2, true, 0), (3, false, 0)] {
        let mut s = table(&reg);
        for name in ["Shivan Dragon", "Cracked Earth Technique", "Shivan Dragon"].iter().take(cards) {
            put_named(&mut s, &reg, 0, Zone::Graveyard(0), name);
        }
        if cast { cast_free(&mut s, &reg, ran); } else {
            let id = put(&mut s, &reg, 0, Zone::Hand(0), ran);
            s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        }
        let s = settle(s, &reg, true).expect("it settles");
        assert_eq!(tokens_made(&s), copies, "{cards} cards, cast {cast}");
        assert_eq!(resolved(&s), copies, "{cards} cards, cast {cast}");
    }
}

/// A copy of a permanent spell enters as a token that was not cast (CR 707.10,
/// 707.10f), so only the original triggers; nor does a card put onto the
/// battlefield.
#[test]
fn a_copied_or_uncast_permanent_was_not_cast() {
    let reg = registry();
    let name = "Zacama, Primal Calamity";
    let mut s = table(&reg);
    cast_free(&mut s, &reg, reg.card_id_by_name(name).unwrap());
    let spell = s.objects.objects_in_zone(Zone::Stack).next().expect("on the stack").id;
    Effect::CopySpell { target: spell }.execute(&mut s);
    let s = settle(s, &reg, true).expect("it settles");
    assert_eq!(resolved(&s), 1, "only the spell that was cast");

    let mut s = table(&reg);
    let id = put_named(&mut s, &reg, 0, Zone::Graveyard(0), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
    let s = settle(s, &reg, true).expect("it settles");
    assert_eq!(resolved(&s), 0, "put onto the battlefield");
}

/// Mark the spell just cast as kicked, which [`cast_free`] does not ask about.
fn kick(s: &mut GameState) {
    let entry = s.stack.last_mut().expect("a spell");
    entry.kicked = true;
    let id = entry.id;
    s.objects.get_mut(id).unwrap().kicked = true;
}

/// A copy of a kicked spell is kicked (CR 707.10), so the token it becomes
/// makes a copy too. A copy of the kicked creature was not kicked.
#[test]
fn a_copy_of_a_kicked_spell_is_kicked() {
    let reg = registry();
    let name = "Elvish Hydromancer";
    for (kicked, abilities, made) in [(true, 2, 3), (false, 0, 1)] {
        let mut s = table(&reg);
        cast_free(&mut s, &reg, reg.card_id_by_name(name).unwrap());
        if kicked { kick(&mut s); }
        let spell = s.objects.objects_in_zone(Zone::Stack).next().expect("on the stack").id;
        Effect::CopySpell { target: spell }.execute(&mut s);
        let s = settle(s, &reg, true).expect("it settles");
        assert_eq!((resolved(&s), tokens(&s, &reg, name).len()), (abilities, made), "kicked: {kicked}");
    }
}

#[test]
fn a_wolf_is_no_ally() {
    let reg = registry();
    for (name, entering, made) in [
        ("Turntimber Ranger", None, 1),
        ("Turntimber Ranger", Some("Hada Freeblade"), 2),
        ("Turntimber Ranger", Some("Savannah Lions"), 1),
    ] {
        let mut s = table(&reg);
        cast_free(&mut s, &reg, reg.card_id_by_name(name).unwrap());
        let mut s = settle(s, &reg, true).expect("it settles");
        if let Some(entering) = entering {
            cast_free(&mut s, &reg, reg.card_id_by_name(entering).unwrap());
            s = settle(s, &reg, true).expect("it settles");
        }
        assert_eq!(tokens_made(&s), made, "{name}, then {entering:?}");
    }
}

/// The permanents called `name`.
fn named<'a>(s: &'a GameState, reg: &CardRegistry, name: &str) -> Vec<&'a GameObject> {
    s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| reg.interner().resolve(o.characteristics.name) == Some(name)).collect()
}

fn dies(s: &mut GameState, id: ObjectId) {
    let owner = s.objects.get(id).unwrap().owner;
    s.move_object_to_zone(id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
}

/// "Return it to the battlefield transformed": the back face enters, under the
/// player the card says, and it did not transform. A token has no card to return.
#[test]
fn a_card_that_dies_returns_with_its_back_face_up() {
    let reg = registry();
    // Player 0 owns each card and player 1 controls it when it dies.
    for (name, back, controller, tapped, time) in [
        ("Edgar, Charmed Groom", "Edgar Markov's Coffin", 0, false, 0),
        ("Aclazotz, Deepest Betrayal", "Temple of the Dead", 0, true, 0),
        ("Ojer Taq, Deepest Foundation", "Temple of Civilization", 0, true, 0),
        ("Ojer Pakpatiq, Deepest Epoch", "Temple of Cyclical Time", 0, true, 3),
        ("Harvest Hand", "Scrounged Scythe", 1, false, 0),
        ("Loyal Cathar", "Unhallowed Cathar", 1, false, 0),
    ] {
        let mut s = table(&reg);
        let id = put_named(&mut s, &reg, 0, Zone::Battlefield, name);
        s.objects.get_mut(id).unwrap().controller = 1;
        dies(&mut s, id);
        let s = settle(s, &reg, false).expect("it settles");
        let [o] = named(&s, &reg, back)[..] else { panic!("{name} returns once as {back}") };
        assert_eq!((o.controller, o.is_tapped(), o.count_counters(CounterKind::Time)),
            (controller, tapped, time), "{name}");
        assert!(named(&s, &reg, name).is_empty());
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::Transformed { .. })), "{name}");

        // The ability is the front face's: the back face, made a creature,
        // dies and stays dead.
        let (id, mut s) = (o.id, s.clone());
        let chars = &mut s.objects.get_mut(id).unwrap().characteristics;
        chars.types = chars.types.with(TypeLine::CREATURE);
        dies(&mut s, id);
        let s = settle(s, &reg, false).expect("it settles");
        assert!(named(&s, &reg, back).is_empty() && named(&s, &reg, name).is_empty(), "{back} dies");
    }

    // A card that is not a transforming double-faced card stays in the
    // graveyard (CR 712.14a), a modal one included.
    for name in ["Savannah Lions", "Birgi, God of Storytelling"] {
        let mut s = table(&reg);
        let id = put_named(&mut s, &reg, 0, Zone::Graveyard(0), name);
        let back = |transformed| Effect::ReturnFromGraveyardAs {
            target: id, controller: None, tapped: false, transformed, counters: Vec::new(),
            becomes: Vec::new(), };
        back(true).execute(&mut s);
        assert_eq!(s.objects.get(id).map(|o| o.zone), Some(Zone::Graveyard(0)), "{name}");
        back(false).execute(&mut s);
        assert_eq!(named(&s, &reg, name).len(), 1, "{name}");
    }

    let mut s = table(&reg);
    let id = put_named(&mut s, &reg, 0, Zone::Battlefield, "Edgar, Charmed Groom");
    s.objects.get_mut(id).unwrap().is_token = true;
    dies(&mut s, id);
    let s = settle(s, &reg, false).expect("it settles");
    assert!(named(&s, &reg, "Edgar Markov's Coffin").is_empty(), "a token");
}

/// Orah's and Havi's targets have lesser mana value than the creature that
/// died, not than Orah or Havi.
#[test]
fn a_death_returns_only_a_card_of_lesser_mana_value() {
    let reg = registry();
    for (watcher, dying, lesser, equal, tapped) in [
        ("Orah, Skyclave Hierophant", "Battlefield Medic", "Soul Warden", "Stone Haven Medic", false),
        ("Havi, the All-Father", "Isamaru, Hound of Konda", "", "Isamaru, Hound of Konda", true),
        ("Havi, the All-Father", "Orah, Skyclave Hierophant", "Isamaru, Hound of Konda", "Marchesa, the Black Rose", true),
    ] {
        for with_lesser in [true, false] {
            if with_lesser && lesser.is_empty() { continue; }
            let mut s = table(&reg);
            put_named(&mut s, &reg, 0, Zone::Battlefield, watcher);
            let id = put_named(&mut s, &reg, 0, Zone::Battlefield, dying);
            put_named(&mut s, &reg, 0, Zone::Graveyard(0), equal);
            if with_lesser { put_named(&mut s, &reg, 0, Zone::Graveyard(0), lesser); }
            dies(&mut s, id);
            let s = settle(s, &reg, false).expect("it settles");
            assert!(named(&s, &reg, equal).is_empty(), "{watcher}: {equal} for {dying}");
            assert_eq!(resolved(&s), with_lesser as usize, "{watcher}: {dying}");
            if with_lesser {
                let [o] = named(&s, &reg, lesser)[..] else { panic!("{watcher}: {lesser} for {dying}") };
                assert_eq!(o.is_tapped(), tapped, "{watcher}");
            }
        }
    }
}

/// Which of `cards` are in player 0's hand or on the battlefield besides `board`,
/// once `event` has happened to `board`'s last card and all has settled, and how
/// many abilities resolved.
fn moved(
    reg: &CardRegistry, board: &[&str], graveyard: &[&str], event: impl Fn(&mut GameState, ObjectId),
) -> (Vec<String>, usize) {
    let mut s = table(reg);
    let ids: Vec<_> = board.iter().map(|n| put_named(&mut s, reg, 0, Zone::Battlefield, n)).collect();
    for n in graveyard { put_named(&mut s, reg, 0, Zone::Graveyard(0), n); }
    event(&mut s, *ids.last().unwrap());
    let s = settle(s, reg, true).expect("it settles");
    let mut back: Vec<String> = s.objects.iter()
        .filter(|o| matches!(o.zone, Zone::Battlefield | Zone::Hand(0)) && !ids.contains(&o.id))
        .map(|o| {
            let name = reg.interner().resolve(o.characteristics.name).unwrap();
            format!("{name}{}", if o.is_tapped() { " (tapped)" } else { "" })
        }).collect();
    back.sort();
    (back, resolved(&s))
}

/// Jackdaw Savior sees its own death and a flying creature's; Scrap Trawler sees
/// each death once. Both return only a card of lesser mana value (A1.5ff).
#[test]
fn jackdaw_savior_and_scrap_trawler_return_a_card_of_lesser_mana_value() {
    let reg = registry();
    let (jackdaw, trawler) = ("Jackdaw Savior", "Scrap Trawler");
    for (board, graveyard, back) in [
        (&[jackdaw, "Air Elemental"][..], &["Hill Giant", "Serra Angel"][..], &["Hill Giant"][..]),
        (&[jackdaw, "Air Elemental"], &["Serra Angel"], &[]),
        (&[jackdaw, "Craw Wurm"], &["Grizzly Bears"], &[]),
        (&[jackdaw], &["Grizzly Bears", "Hill Giant"], &["Grizzly Bears"]),
        (&[jackdaw], &["Hill Giant"], &[]),
        (&[trawler, "Fellwar Stone"], &["Sol Ring", "Gilded Lotus"], &["Sol Ring"]),
        (&[trawler, "Fellwar Stone"], &["Gilded Lotus"], &[]),
        (&[trawler], &["Sol Ring", "Fellwar Stone", "Gilded Lotus"], &["Fellwar Stone"]),
    ] {
        assert_eq!(moved(&reg, board, graveyard, dies), (back.iter().map(|n| n.to_string()).collect(), back.len()),
            "{board:?} {graveyard:?}");
    }
    // Each card's own death is one trigger; two Trawlers make two, and the second
    // still knows what died once the first has its target.
    for (board, triggers) in [(&[jackdaw][..], 1), (&[trawler], 1), (&[trawler, trawler, "Gilded Lotus"], 2)] {
        let mut s = table(&reg);
        let ids: Vec<_> = board.iter().map(|n| put_named(&mut s, &reg, 0, Zone::Battlefield, n)).collect();
        for n in ["Sol Ring", "Grizzly Bears"] { put_named(&mut s, &reg, 0, Zone::Graveyard(0), n); }
        dies(&mut s, *ids.last().unwrap());
        let mut most = 0;
        for _ in 0..8 {
            let act = legal_actions(&s, &reg)[0].clone();
            s = engine::step(s, act, &reg).0;
            most = most.max(s.stack.iter().filter(|e| !e.targets.targets.is_empty()).count());
        }
        assert_eq!(most, triggers, "{board:?}");
    }
    // "Another": a card that died as something more expensive, here a costlier
    // back face, has lesser mana value than it died with. It is still no target.
    let dies_costlier = |s: &mut GameState, id: ObjectId| {
        let o = s.objects.get_mut(id).unwrap();
        o.default_face_characteristics = Some(o.characteristics.clone());
        o.visible_face = 1;
        o.characteristics.mana_cost = Some(ManaCost::parse("{7}").unwrap());
        dies(s, id);
    };
    for board in [&[jackdaw][..], &[jackdaw, "Storm Crow"]] {
        assert_eq!(moved(&reg, board, &[], dies_costlier), (vec![], 0), "{board:?}");
    }
    assert_eq!(moved(&reg, &[trawler], &[], dies_costlier), (vec![trawler.to_string()], 1));
}

/// Clement returns a creature of lesser mana value than the one that entered,
/// himself included, or none.
#[test]
fn clement_returns_a_creature_of_lesser_mana_value_than_the_one_that_enters() {
    let reg = registry();
    let clement = "Clement, the Worrywort";
    for (board, enters, back) in [
        (&["Air Elemental", "Grizzly Bears", clement][..], "Hill Giant", true),
        (&["Air Elemental", "Hill Giant", clement], "Grizzly Bears", false),
        (&["Air Elemental", "Grizzly Bears"], clement, true),
        (&["Air Elemental", "Hill Giant"], clement, false),
    ] {
        let mut s = table(&reg);
        for n in board { put_named(&mut s, &reg, 0, Zone::Battlefield, n); }
        let id = put_named(&mut s, &reg, 0, Zone::Hand(0), enters);
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        let s = settle(s, &reg, true).expect("it settles");
        let hand: Vec<_> = s.objects.objects_in_zone(Zone::Hand(0))
            .map(|o| reg.interner().resolve(o.characteristics.name).unwrap()).collect();
        // Clement costs three, so a Hill Giant may send him back too.
        assert_eq!(!hand.is_empty(), back, "{board:?} {enters}: {hand:?}");
        assert!(!hand.contains(&"Air Elemental") && !hand.contains(&"Hill Giant"), "{hand:?}");
    }
}

/// Riveteers Ascendancy returns the card tapped, for its controller's sacrifice only.
#[test]
fn riveteers_ascendancy_returns_a_card_of_lesser_mana_value_tapped() {
    let reg = registry();
    let ascendancy = "Riveteers Ascendancy";
    let sacrifice = |s: &mut GameState, id| { Effect::SacrificePermanent { target: id }.execute(s); };
    let theirs = |s: &mut GameState, id: ObjectId| {
        s.objects.get_mut(id).unwrap().controller = 1;
        Effect::SacrificePermanent { target: id }.execute(s);
    };
    let board = [ascendancy, "Hill Giant"];
    assert_eq!(moved(&reg, &board, &["Grizzly Bears", "Air Elemental"], sacrifice),
        (vec!["Grizzly Bears (tapped)".to_string()], 1));
    assert_eq!(moved(&reg, &board, &["Air Elemental"], sacrifice), (vec![], 0));
    assert_eq!(moved(&reg, &board, &["Grizzly Bears"], theirs), (vec![], 0));
    // "You may": the answer decides.
    for yes in [true, false] {
        let mut s = table(&reg);
        put_named(&mut s, &reg, 0, Zone::Battlefield, ascendancy);
        let id = put_named(&mut s, &reg, 0, Zone::Battlefield, "Hill Giant");
        put_named(&mut s, &reg, 0, Zone::Graveyard(0), "Grizzly Bears");
        sacrifice(&mut s, id);
        let mut asked = 0;
        for _ in 0..12 {
            let acts = legal_actions(&s, &reg);
            let act = if matches!(s.pending_choice.as_ref().map(|c| &c.kind), Some(ChoiceKind::YesNo { .. })) {
                asked += 1;
                acts.iter().find(|a| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes)).unwrap()
            } else { &acts[0] }.clone();
            s = engine::step(s, act, &reg).0;
            if asked > 0 && settled(&s) { break; }
        }
        assert_eq!((asked, named(&s, &reg, "Grizzly Bears").len()), (1, yes as usize));
    }
}

/// "From your graveyard": a card in the opponent's is no target.
#[test]
fn a_card_in_the_opponents_graveyard_is_not_returned() {
    let reg = registry();
    let mut wrong = Vec::new();
    for (board, card) in [
        (&["Jackdaw Savior"][..], "Grizzly Bears"),
        (&["Jackdaw Savior", "Air Elemental"], "Grizzly Bears"),
        (&["Scrap Trawler"], "Sol Ring"),
        (&["Scrap Trawler", "Fellwar Stone"], "Sol Ring"),
        (&["Riveteers Ascendancy", "Hill Giant"], "Grizzly Bears"),
        (&["Orah, Skyclave Hierophant", "Battlefield Medic"], "Soul Warden"),
        (&["Havi, the All-Father", "Orah, Skyclave Hierophant"], "Isamaru, Hound of Konda"),
    ] {
        for (owner, returned) in [(1, 0), (0, 1)] {
            let (_, resolved) = moved(&reg, board, &[], |s, id| {
                put_named(s, &reg, owner, Zone::Graveyard(owner), card);
                Effect::SacrificePermanent { target: id }.execute(s);
            });
            if resolved != returned { wrong.push(format!("{board:?}, player {owner}'s {card}")); }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Marchesa returns a creature that had a +1/+1 counter, at the next end step
/// and under her controller's control.
#[test]
fn marchesa_returns_a_creature_with_a_counter_at_the_end_step() {
    let reg = registry();
    for counters in [1, 0] {
        let mut s = table(&reg);
        put_named(&mut s, &reg, 0, Zone::Battlefield, "Marchesa, the Black Rose");
        // Player 1's creature, under player 0's control.
        let id = put_named(&mut s, &reg, 1, Zone::Battlefield, "Savannah Lions");
        let lions = s.objects.get_mut(id).unwrap();
        lions.controller = 0;
        lions.add_counters(CounterKind::PlusOnePlusOne, counters);
        dies(&mut s, id);
        let (mut early, mut returned) = (false, false);
        for _ in 0..200 {
            if s.turn.step != Step::Main && s.turn.step != Step::End && s.turn.phase == Phase::Ending { break; }
            let acts = legal_actions(&s, &reg);
            let act = acts.iter().find(|a| a.is_pass()).unwrap_or(&acts[0]).clone();
            s = engine::step(s, act, &reg).0;
            let here = named(&s, &reg, "Savannah Lions");
            assert!(here.iter().all(|o| o.controller == 0 && o.count_counters(CounterKind::PlusOnePlusOne) == 0));
            if s.turn.step == Step::End { returned |= !here.is_empty(); } else { early |= !here.is_empty() && !returned; }
        }
        assert_eq!((early, returned), (false, counters > 0), "{counters} counters");
    }
}

#[test]
fn twilight_diviner_copies_what_comes_from_a_graveyard() {
    let reg = registry();
    let name = "Savannah Lions";
    for (from, cast, owner, copies) in [
        (Zone::Graveyard(0), false, 0, 1), (Zone::Graveyard(0), true, 0, 1),
        (Zone::Hand(0), false, 0, 0), (Zone::Hand(0), true, 0, 0),
        (Zone::Graveyard(1), false, 1, 0),
    ] {
        let mut s = table(&reg);
        put_named(&mut s, &reg, 0, Zone::Battlefield, "Twilight Diviner");
        let id = put_named(&mut s, &reg, owner, from, name);
        if !cast { s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution); }
        else if from == Zone::Hand(0) { Effect::CastFromHandFree { player: 0, target: id }.execute(&mut s); }
        else { Effect::CastFromGraveyard { player: 0, target: id }.execute(&mut s); }
        let s = settle(s, &reg, false).expect("it settles");
        assert_eq!(named(&s, &reg, name).len(), 1 + copies, "from {from:?}, cast {cast}");
        assert_eq!(resolved(&s), copies, "from {from:?}, cast {cast}");
    }
    // Its own return from the graveyard is not another creature's, but another
    // Diviner's is.
    for watching in [false, true] {
        let mut s = table(&reg);
        if watching { put_named(&mut s, &reg, 0, Zone::Battlefield, "Twilight Diviner"); }
        let id = put_named(&mut s, &reg, 0, Zone::Graveyard(0), "Twilight Diviner");
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        assert_eq!(tokens_made(&settle(s, &reg, false).unwrap()), watching as usize);
    }
}

/// Dutiful Replicator copies a token of any type that isn't a Replicator, for {1}.
#[test]
fn dutiful_replicator_pays_for_a_copy_of_another_token() {
    let reg = registry();
    let name = "Dutiful Replicator";
    for (token, mana, copies) in [("Sol Ring", 1, 1), ("Savannah Lions", 1, 1), ("Sol Ring", 0, 0), (name, 1, 0)] {
        let mut s = table(&reg);
        let id = put_named(&mut s, &reg, 0, Zone::Battlefield, token);
        s.objects.get_mut(id).unwrap().is_token = true;
        s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, mana, 0);
        let id = put_named(&mut s, &reg, 0, Zone::Hand(0), name);
        s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        let s = settle(s, &reg, false).expect("it settles");
        assert_eq!(tokens_made(&s), copies, "{token} with {mana} mana");
    }
}

/// Player 0's `name`, beside `others`, copied by `copy`. The permanent copied has
/// nine +1/+1 counters, which are not copied, and `change` has happened to it.
/// Nothing has resolved since, and no state-based action was checked.
fn copied(
    reg: &CardRegistry, name: &str, others: &[&str], change: impl Fn(&mut GameState, ObjectId),
    copy: impl Fn(ObjectId) -> Effect,
) -> (GameState, Vec<ObjectId>) {
    let mut s = table(reg);
    for other in others {
        // A token multiplier is installed as its permanent enters.
        let id = put_named(&mut s, reg, 0, Zone::Battlefield, other);
        s.after_enter_battlefield(id);
    }
    let id = put_named(&mut s, reg, 0, Zone::Battlefield, name);
    s.objects.get_mut(id).unwrap().add_counters(CounterKind::PlusOnePlusOne, 9);
    // The engine reads the cards in the game as a step begins.
    let pass = legal_actions(&s, reg).into_iter().find(|a| a.is_pass()).expect("a pass");
    let mut s = engine::step(s, pass, reg).0;
    change(&mut s, id);
    copy(id).execute(&mut s);
    let tokens = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).map(|o| o.id).collect();
    (s, tokens)
}

fn as_it_is(_: &mut GameState, _: ObjectId) {}

fn plus_ones(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne))
}

/// A creature whose toughness is 0 lives as a copy by the counters it enters
/// with (CR 614.1c, 707.5), however the copy is made. They are on it
/// before anything sees it enter, and each token of a doubled copy has its own.
#[test]
fn a_copy_enters_with_its_counters() {
    let reg = registry();
    let makers: [fn(ObjectId) -> Effect; 4] = [
        |target| Effect::CopyPermanent { target },
        |target| Effect::CopyPermanentFor { target, controller: 1 },
        |target| Effect::CopyPermanentAs { target, types: TypeLine::ARTIFACT.into() },
        |target| Effect::CopyPermanentTapped { target },
    ];
    for (name, counters) in [("Yorvo, Lord of Garenbrig", 4), ("Spike Weaver", 3), ("Iron Apprentice", 1)] {
        for (n, make) in makers.iter().enumerate() {
            for doubled in [false, true] {
                let what = format!("{name}, maker {n}, doubled: {doubled}");
                // The other player's tokens are not doubled.
                let others: &[&str] = if doubled { &["Parallel Lives"] } else { &[] };
                let (s, tokens) = copied(&reg, name, others, as_it_is, make);
                assert_eq!(tokens.len(), if doubled && n != 1 { 2 } else { 1 }, "{what}");
                for id in &tokens {
                    assert_eq!(plus_ones(&s, *id), counters, "{what}");
                    assert_eq!(s.objects.get(*id).unwrap().is_tapped(), n == 3, "{what}");
                    let placed = s.event_log.iter().position(|e|
                        matches!(e, GameEvent::CounterAdded { object_id, .. } if object_id == id));
                    let entered = s.event_log.iter().position(|e|
                        matches!(e, GameEvent::EntersBattlefield { object_id, .. } if object_id == id));
                    assert!(placed.is_some() && placed < entered, "{what}: {placed:?}, {entered:?}");
                }
                // The legend rule is not what is asked here.
                if name.contains(',') { continue; }
                let s = settle(s, &reg, false).expect("it settles");
                for id in tokens { assert!(plus_ones(&s, id) >= counters, "{what} lives"); }
            }
        }
    }
}

/// X is 0 for a permanent that was not cast, and nothing was exiled to delve.
#[test]
fn a_copy_of_a_card_that_enters_with_x_counters_has_none() {
    let reg = registry();
    let copy = |target| Effect::CopyPermanent { target };
    for name in ["Endless One", "Walking Ballista", "Hangarback Walker", "Murktide Regent"] {
        let (s, tokens) = copied(&reg, name, &[], as_it_is, copy);
        let [token] = tokens[..] else { panic!("one copy of {name}") };
        assert_eq!(plus_ones(&s, token), 0, "{name}");
        let s = settle(s, &reg, false).expect("it settles");
        assert_eq!(s.objects.get(token).is_some(), name == "Murktide Regent", "{name}: a 0/0 dies");
    }
}

/// "Enters tapped" is asked of each copy with the permanents already there. A
/// land that could be paid or revealed for enters as if that were declined.
#[test]
fn a_copy_enters_tapped_as_its_card_does() {
    let reg = registry();
    for (name, others, tapped) in [
        ("Diregraf Ghoul", &[][..], true),
        ("Savannah Lions", &[], false),
        // "Unless you control two or fewer other lands."
        ("Copperline Gorge", &["Forest"], false),
        ("Copperline Gorge", &["Forest", "Forest"], true),
        ("Steam Vents", &[], true),
        ("Port Town", &[], true),
    ] {
        let (s, tokens) = copied(&reg, name, others, as_it_is, |target| Effect::CopyPermanent { target });
        let [token] = tokens[..] else { panic!("one copy of {name}") };
        assert_eq!(s.objects.get(token).unwrap().is_tapped(), tapped, "{name} beside {others:?}");
    }
    let (s, tokens) = copied(&reg, "Diregraf Ghoul", &["Parallel Lives"], as_it_is, |target| Effect::CopyPermanent { target });
    assert_eq!(tokens.iter().map(|id| s.objects.get(*id).unwrap().is_tapped()).collect::<Vec<_>>(), [true, true]);
}

/// The clauses are the front face's: a copy of a permanent that is back face up
/// or face down has not got them.
#[test]
fn a_copy_of_another_face_has_no_clauses_of_the_front() {
    let reg = registry();
    let copy = |target| Effect::CopyPermanent { target };
    let has = |s: &GameState, id| s.objects.get(id).unwrap().has_any_counter();
    let (s, tokens) = copied(&reg, "Thing in the Ice", &[], as_it_is, copy);
    assert!(has(&s, tokens[0]), "the front enters with ice counters");
    let (mut s, tokens) = copied(&reg, "Thing in the Ice", &[],
        |s, id| Effect::Transform { target: id }.execute(s), copy);
    assert_eq!(s.objects.get(tokens[0]).unwrap().visible_face, 1);
    assert!(!has(&s, tokens[0]), "Awoken Horror");
    // A copy of the copy.
    copy(tokens[0]).execute(&mut s);
    assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token && !o.has_any_counter()).count(), 2);

    let (s, tokens) = copied(&reg, "Iron Apprentice", &[],
        |s, id| s.objects.get_mut(id).unwrap().status.face_down = true, copy);
    assert!(!has(&s, tokens[0]), "face down");
}

/// Set up `cases` of every registered card's board and let it settle; the names
/// of the cards that never do.
fn endless(reg: &CardRegistry, cases: &[bool], board: impl Fn(CardId, bool) -> GameState + Sync) -> BTreeSet<String> {
    let ids: Vec<CardId> = reg.iter().map(|(id, _)| id).collect();
    assert!(ids.len() > 20_000);
    let (next, endless) = (AtomicUsize::new(0), Mutex::new(BTreeSet::new()));
    std::thread::scope(|scope| for _ in 0..8 {
        scope.spawn(|| while let Some(&card) = ids.get(next.fetch_add(1, Ordering::Relaxed)) {
            for &case in cases { for greedy in [false, true] {
                if settle(board(card, case), reg, greedy).is_none() {
                    let name = reg.get(card).unwrap().initial_characteristics().name;
                    endless.lock().unwrap().insert(reg.interner().resolve(name).unwrap_or("?").to_string());
                }
            } }
        });
    });
    endless.into_inner().unwrap()
}

/// Every registered card enters, by being cast and by being put onto the
/// battlefield, on an empty board, and its triggers come to an end. One that
/// does not freezes any game it is played in.
#[test]
fn every_card_settles_after_it_enters() {
    let reg = registry();
    let endless = endless(&reg, &[true, false], |card, cast| {
        let mut s = table(&reg);
        if cast { cast_free(&mut s, &reg, card); } else {
            let id = put(&mut s, &reg, 0, Zone::Hand(0), card);
            s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        }
        s
    });
    assert!(endless.is_empty(), "never settle: {endless:?}");
}

/// The same with two on the battlefield, a second card or a token copy
/// (A1.5ew). Cheer never ends by its printed text: each copy of "target token"
/// that is itself a Cheer makes two more.
#[test]
fn every_card_settles_beside_a_second_copy() {
    let reg = registry();
    let endless = endless(&reg, &[true, false], |card, token| {
        let mut s = table(&reg);
        let first = put(&mut s, &reg, 0, Zone::Battlefield, card);
        if token {
            Effect::CopyPermanentFor { target: first, controller: 0 }.execute(&mut s);
        } else {
            let id = put(&mut s, &reg, 0, Zone::Hand(0), card);
            s.move_object_to_zone(id, Zone::Battlefield, MoveCause::AbilityResolution);
        }
        s
    });
    assert_eq!(endless, BTreeSet::from(["Cheer".to_string()]));
}
