// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5oq: what the Classes' triggered abilities of levels 2 and 3 do. The
//! levels themselves, and which abilities wait for them, are in
//! `class_levels.rs`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

const PLUS: CounterKind = CounterKind::PlusOnePlusOne;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn card(name: &str) -> CardId {
    registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"))
}

fn put(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card(name), registry().get(card(name)).unwrap().initial_characteristics().clone()));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    if zone.is_battlefield() {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

fn mine(s: &mut GameState, name: &str) -> ObjectId { put(s, name, Zone::Battlefield, 0) }

fn mana(s: &mut GameState) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 8, NULL_OBJECT_ID);
    }
}

/// `active`'s main phase, with player 0's Class at this level, forests to
/// draw, and nothing else.
fn table_of(active: PlayerId, name: &str, level: u32) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] { for _ in 0..30 { put(&mut s, "Forest", Zone::Library(p), p); } }
    s.turn.active_player = active;
    s.turn.turn_number = 3 + active as u32;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    let class = mine(&mut s, name);
    s.objects.get_mut(class).unwrap().add_counters(CounterKind::Level, level);
    mana(&mut s);
    (s, class)
}

fn table(name: &str, level: u32) -> (GameState, ObjectId) { table_of(0, name, level) }

/// Pass, or answer what is asked: yes or no as told, else the first answer.
fn next(s: GameState, yes: bool) -> GameState {
    let legal = legal_actions(&s, registry());
    let told = |a: &&Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes);
    let action = legal.iter().find(told).or_else(|| legal.iter().find(|a| a.is_pass()))
        .or_else(|| legal.iter().find(|a| !matches!(a, Action::Concede))).expect("something to do").clone();
    step(s, action, registry()).0
}

fn until(mut s: GameState, yes: bool, there: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..600 {
        if there(&s) { return s; }
        s = next(s, yes);
    }
    panic!("never got there");
}

fn quiet(s: &GameState) -> bool { s.stack_is_empty() && s.pending_choice.is_none() }

/// Cast this from player 0's hand, and let everything resolve.
fn cast(mut s: GameState, name: &str) -> GameState {
    let id = put(&mut s, name, Zone::Hand(0), 0);
    mana(&mut s);
    let action = legal_actions(&s, registry()).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).unwrap_or_else(|| panic!("can't cast {name}"));
    until(step(s, action, registry()).0, true, quiet)
}

/// Let what was done to the state be seen: a spell that touches nothing.
fn seen(s: GameState) -> GameState { cast(s, "Divination") }

/// The active player attacks with these; the state as it reaches the main
/// phase after combat, and how many abilities of the Class went on the stack
/// as attackers were declared.
fn attack(mut s: GameState, class: ObjectId, with: &[ObjectId], yes: bool) -> (GameState, usize) {
    let (mut abilities, mut declared) = (BTreeSet::new(), false);
    for _ in 0..600 {
        if s.turn.phase == Phase::PostCombatMain { return (s, abilities.len()); }
        let you = s.turn.active_player;
        if !declared && legal_actions(&s, registry()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            let attackers = with.iter().map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1 - you) }).collect();
            s = step(s, Action::DeclareAttackers { attackers }, registry()).0;
            declared = true;
        } else {
            s = next(s, yes);
        }
        if s.turn.step == Step::DeclareAttackers {
            abilities.extend(s.stack.iter().filter(|e| e.is_triggered() && e.source == class).map(|e| e.id));
        }
    }
    panic!("combat never ended");
}

/// Gain the next level, and let only that resolve.
fn level_up(mut s: GameState, class: ObjectId) -> GameState {
    mana(&mut s);
    let up = legal_actions(&s, registry()).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == class)).expect("the next level");
    let level = s.objects.get(class).unwrap().class_level();
    until(step(s, up, registry()).0, true, |s| s.objects.get(class).unwrap().class_level() > level)
}

fn counters(s: &GameState, id: ObjectId) -> u32 { s.objects.get(id).map_or(0, |o| o.count_counters(PLUS)) }

fn there(s: &GameState, name: &str) -> Vec<ObjectId> {
    let name = registry().get(card(name)).unwrap().name;
    s.objects.iter().filter(|o| o.zone.is_battlefield() && o.characteristics.name == name).map(|o| o.id).collect()
}

fn hit(s: &mut GameState, amount: u32) { Effect::LoseLife { player: 0, amount }.execute(s); }

/// CR 508.3d: "whenever you attack" triggers once, however many creatures
/// attack, and not as an opponent does.
#[test]
fn whenever_you_attack_is_once_a_combat() {
    for (name, level) in [("Ranger Class", 2), ("Paladin Class", 3), ("Gossip's Talent", 2)] {
        for active in [0, 1] {
            for attackers in [1, 3] {
                let (mut s, class) = table_of(active, name, level);
                let with: Vec<_> = (0..attackers).map(|_| put(&mut s, "Grizzly Bears", Zone::Battlefield, active)).collect();
                let (_, abilities) = attack(s, class, &with, false);
                assert_eq!(abilities, (active == 0) as usize, "{name}, {attackers} attackers of player {active}");
            }
        }
    }
}

#[test]
fn ranger_class_strengthens_an_attacker() {
    let (mut s, class) = table("Ranger Class", 2);
    let home = mine(&mut s, "Grizzly Bears");
    let with = [0, 1].map(|_| mine(&mut s, "Grizzly Bears"));
    let (s, _) = attack(s, class, &with, false);
    assert_eq!((counters(&s, home), with.map(|id| counters(&s, id)).iter().sum::<u32>()), (0, 1));
    assert_eq!(s.player(1).life, 20 - 5);
}

/// +1/+1 for each other attacker, not for the creature that stayed home, and
/// only this turn.
#[test]
fn paladin_class_counts_the_other_attackers() {
    let (mut s, class) = table("Paladin Class", 3);
    mine(&mut s, "Grizzly Bears");
    let with = [0, 1, 2].map(|_| mine(&mut s, "Grizzly Bears"));
    let (s, _) = attack(s, class, &with, false);
    // Two for two, and a 4/4 with double strike.
    assert_eq!(s.player(1).life, 20 - 2 - 2 - 4 - 4);
    let s = until(s, false, |s| s.turn.turn_number == 4);
    assert!(with.iter().all(|&id| script::power_of(&s, id) == 2 && !s.has_keyword(id, &KeywordAbility::DoubleStrike)));
}

#[test]
fn gossips_talent_slips_a_small_attacker_past() {
    let (mut s, _) = table("Gossip's Talent", 2);
    let (small, large) = (mine(&mut s, "Grizzly Bears"), mine(&mut s, "Craw Wurm"));
    put(&mut s, "Elite Vanguard", Zone::Battlefield, 1);
    let mut blocked = BTreeSet::new();
    let mut declared = false;
    for _ in 0..60 {
        let legal = legal_actions(&s, registry());
        if !declared && legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            let attackers = [small, large].map(|attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).to_vec();
            s = step(s, Action::DeclareAttackers { attackers }, registry()).0;
            declared = true;
            continue;
        }
        for a in &legal { if let Action::DeclareBlockers { blockers } = a { blocked.extend(blockers.iter().map(|b| b.blocking)); } }
        if s.turn.phase == Phase::PostCombatMain { break }
        s = next(s, false);
    }
    assert_eq!(blocked, BTreeSet::from([large]));
    // With no attacker of power 3 or less it has no target.
    let (mut s, class) = table("Gossip's Talent", 2);
    let wurm = mine(&mut s, "Craw Wurm");
    assert_eq!(attack(s, class, &[wurm], false).1, 0);
}

/// The creature comes back as a new object, untapped, under its owner's
/// control; or it stays, if you say no.
#[test]
fn gossips_talent_blinks_a_creature_that_dealt_damage() {
    for owner in [0, 1] {
        for yes in [true, false] {
            let (mut s, class) = table("Gossip's Talent", 3);
            let bears = put(&mut s, "Grizzly Bears", Zone::Battlefield, owner);
            if owner == 1 { Effect::ChangeControl { target: bears, new_controller: 0 }.execute(&mut s); }
            s.objects.get_mut(bears).unwrap().status.summoning_sick = false;
            let (s, _) = attack(s, class, &[bears], yes);
            assert_eq!(s.player(1).life, 18);
            let now = there(&s, "Grizzly Bears");
            assert_eq!(now.len(), 1);
            let o = s.objects.get(now[0]).unwrap();
            assert_eq!((o.id != bears, o.status.tapped, o.controller), (yes, !yes, if yes { owner } else { 0 }), "owner {owner}, said yes: {yes}");
        }
    }
    // Damage outside combat is not combat damage.
    let (mut s, _) = table("Gossip's Talent", 3);
    let bears = mine(&mut s, "Grizzly Bears");
    Effect::DealDamage { target: DamageTarget::Player(1), amount: 2, source: bears }.execute(&mut s);
    assert_eq!(there(&seen(s), "Grizzly Bears"), [bears]);
}

#[test]
fn cleric_class_grows_a_creature_for_life() {
    let (mut s, _) = table("Cleric Class", 2);
    let bears = mine(&mut s, "Grizzly Bears");
    let theirs = put(&mut s, "Grizzly Bears", Zone::Battlefield, 1);
    Effect::GainLife { player: 1, amount: 3 }.execute(&mut s);
    let mut s = seen(s);
    assert_eq!(counters(&s, bears), 0);
    Effect::GainLife { player: 0, amount: 3 }.execute(&mut s);
    let s = seen(s);
    assert_eq!((counters(&s, bears), counters(&s, theirs)), (1, 0));
}

/// In your end step only, and an artifact of yours.
#[test]
fn artificer_class_copies_an_artifact() {
    let (mut s, _) = table("Artificer Class", 3);
    mine(&mut s, "Bonesplitter");
    put(&mut s, "Craw Wurm", Zone::Battlefield, 0);
    put(&mut s, "Sol Ring", Zone::Battlefield, 1);
    let s = until(s, false, |s| s.turn.turn_number == 4);
    let after_mine = there(&s, "Bonesplitter");
    let s = until(s, false, |s| s.turn.turn_number == 5);
    assert_eq!((after_mine.len(), there(&s, "Bonesplitter").len()), (2, 2));
    assert_eq!(after_mine.iter().filter(|&&id| s.objects.get(id).unwrap().is_token).count(), 1);
    assert_eq!((there(&s, "Craw Wurm").len(), there(&s, "Sol Ring").len()), (1, 1));
}

/// The spell deals the damage, not the Class, and it counts itself.
#[test]
fn sorcerer_class_makes_the_spell_deal_damage() {
    for name in ["Sorcerer Class", "A-Sorcerer Class"] {
        let (mut s, _) = table(name, 3);
        for (spell, life) in [("Divination", 19), ("Isamaru, Hound of Konda", 19), ("Unsummon", 17)] {
            s = cast(s, spell);
            assert_eq!(s.player(1).life, life, "{name}, after {spell}");
            if spell == "Isamaru, Hound of Konda" { continue }
            let cause = s.event_log.iter().rev().find_map(|e| match e {
                GameEvent::DamageDealt { source, .. } => Some(*source), _ => None }).unwrap();
            assert_eq!(s.object_or_lki(cause).map(|o| o.card_id), Some(card(spell)), "{name}");
        }
    }
}

#[test]
fn druid_class_brings_a_land_to_life() {
    for name in ["Druid Class", "A-Druid Class"] {
        let (mut s, class) = table(name, 2);
        for _ in 0..3 {
            let land = mine(&mut s, "Forest");
            // An older effect gives way to the ability: both set power and
            // toughness in layer 7b, and the later one decides.
            Effect::SetBasePT { target: land, power: 1, toughness: 1, duration: Duration::Permanent }.execute(&mut s);
        }
        let mut s = until(level_up(s, class), true, quiet);
        let alive = script::ids_matching(&s, &ObjectFilter::creature().with_types(TypeLine::LAND.into()), 0);
        assert_eq!(alive.len(), 1, "{name}");
        let land = alive[0];
        let size = |s: &GameState| (script::power_of(s, land), script::toughness_of(s, land));
        assert!(s.has_keyword(land, &KeywordAbility::Haste), "{name}");
        assert_eq!(size(&s), (3, 3), "{name}");
        put(&mut s, "Forest", Zone::Battlefield, 1);
        mine(&mut s, "Forest");
        assert_eq!(size(&s), (4, 4), "{name}");
        // A newer effect wins while it lasts, and this one has no end.
        Effect::SetBasePT { target: land, power: 0, toughness: 5, duration: Duration::EndOfTurn }.execute(&mut s);
        assert_eq!(size(&s), (0, 5), "{name}");
        let s = until(s, false, |s| s.turn.turn_number == 4);
        assert_eq!(size(&s), (4, 4), "{name}");
        // With no land, the level is gained all the same.
        let (s, class) = table(name, 2);
        assert_eq!(until(level_up(s, class), true, quiet).objects.get(class).unwrap().class_level(), 3, "{name}");
    }
}

#[test]
fn caretakers_talent_copies_a_token() {
    for tokens in [false, true] {
        let (mut s, class) = table("Caretaker's Talent", 1);
        mine(&mut s, "Grizzly Bears");
        if tokens { s = cast(s, "Raise the Alarm"); }
        let before = s.objects.iter().filter(|o| o.is_token && o.zone.is_battlefield()).count();
        let s = until(level_up(s, class), true, quiet);
        let now: Vec<_> = s.objects.iter().filter(|o| o.is_token && o.zone.is_battlefield()).collect();
        assert_eq!((before, now.len()), if tokens { (2, 3) } else { (0, 0) });
        assert!(now.iter().all(|o| o.controller == 0 && script::power_of(&s, o.id) == 1));
        assert_eq!((there(&s, "Grizzly Bears").len(), s.objects.get(class).unwrap().class_level()), (1, 2));
    }
}

/// Wherever the creature goes, if it had a counter; not an opponent's, and
/// not what is no creature.
#[test]
fn leaders_talent_gains_life_for_one_with_a_counter() {
    type Leave = fn(ObjectId) -> Effect;
    let ways: [Leave; 3] = [
        |target| Effect::ReturnToHand { target },
        |target| Effect::DestroyPermanent { target },
        |target| Effect::ExilePermanent { target },
    ];
    for leave in ways {
        for (name, owner, count, gained) in [
            ("Grizzly Bears", 0, 1, 2), ("Grizzly Bears", 0, 0, 0), ("Grizzly Bears", 1, 1, 0), ("Bonesplitter", 0, 1, 0),
        ] {
            let (mut s, _) = table("Leader's Talent", 2);
            let it = put(&mut s, name, Zone::Battlefield, owner);
            s.objects.get_mut(it).unwrap().add_counters(PLUS, count);
            leave(it).execute(&mut s);
            assert_eq!(seen(s).player(0).life, 20 + gained, "{name} of player {owner}, {count} counters");
        }
    }
}

/// Two cards, a land among them, and only this turn.
#[test]
fn bard_class_exiles_two_to_play() {
    let (mut s, _) = table("Bard Class", 3);
    let bolt = put(&mut s, "Lightning Bolt", Zone::Library(0), 0);
    let library = &mut s.player_mut(0).library_top_to_bottom;
    library.retain(|&id| id != bolt);
    library.insert(1, bolt);
    let s = cast(s, "Grizzly Bears");
    let exiled = |s: &GameState| s.objects.iter().filter(|o| o.zone == Zone::Exile).map(|o| o.id).collect::<Vec<_>>();
    assert!(exiled(&s).is_empty());
    let mut s = cast(s, "Isamaru, Hound of Konda");
    assert_eq!(exiled(&s).len(), 2);
    let playable = |s: &GameState| legal_actions(s, registry()).iter().filter_map(|a| match a {
        Action::CastSpell { object_id, .. } | Action::PlayLand { object_id, .. } if exiled(s).contains(object_id) => Some(*object_id),
        _ => None,
    }).collect::<BTreeSet<_>>().len();
    mana(&mut s);
    assert_eq!(playable(&s), 2);
    let mut s = until(s, false, |s| s.turn.turn_number == 5 && s.turn.phase == Phase::PreCombatMain && quiet(s));
    mana(&mut s);
    assert_eq!((exiled(&s).len(), playable(&s)), (2, 0));
}

/// The first time each turn: one loss or two at once, then no more until the
/// next turn. Life lost before the Class had the ability counts too.
#[test]
fn intermediate_chirography_waits_for_the_first_loss() {
    for losses in [vec![2], vec![2, 2], vec![2, 3]] {
        let (mut s, _) = table("Intermediate Chirography", 2);
        let bears = mine(&mut s, "Grizzly Bears");
        Effect::LoseLife { player: 1, amount: 1 }.execute(&mut s);
        s = seen(s);
        assert_eq!(counters(&s, bears), 0);
        for &n in &losses { hit(&mut s, n); }
        let mut s = seen(s);
        assert_eq!(counters(&s, bears), 1, "{losses:?}");
        hit(&mut s, 1);
        let s = seen(s);
        assert_eq!(counters(&s, bears), 1, "{losses:?}, and again");
        let mut s = until(s, false, |s| s.turn.turn_number == 4 && s.turn.phase == Phase::PreCombatMain);
        hit(&mut s, 1);
        let s = until(next(s, false), false, quiet);
        assert_eq!(counters(&s, bears), 2, "{losses:?}, and next turn");
    }
    for before in [false, true] {
        let (mut s, class) = table("Intermediate Chirography", 1);
        let bears = mine(&mut s, "Grizzly Bears");
        if before { hit(&mut s, 1); s = seen(s); }
        let mut s = until(level_up(s, class), true, quiet);
        hit(&mut s, 1);
        assert_eq!(counters(&seen(s), bears), !before as u32, "life lost before level 2: {before}");
    }
}

/// "When this Class becomes level N" is an ability of its own: the level is
/// gained, and it goes on the stack.
#[test]
fn becoming_a_level_is_a_trigger() {
    for (name, from) in [
        ("A-Wizard Class", 1), ("Artificer Class", 1), ("Does Machines", 1), ("Warlock Class", 1), ("Cool but Rude", 2),
        ("Caretaker's Talent", 1), ("Druid Class", 2), ("A-Druid Class", 2),
    ] {
        let (mut s, class) = table(name, from);
        s = cast(s, "Raise the Alarm");
        mine(&mut s, "Forest");
        put(&mut s, "Bonesplitter", Zone::Library(0), 0);
        let (cards, spent, life) = (s.zone_count(Zone::Hand(0)), s.zone_count(Zone::Graveyard(0)), s.player(1).life);
        let s = level_up(s, class);
        assert_eq!(s.zone_count(Zone::Hand(0)), cards, "{name}: nothing happens yet");
        let s = until(s, true, |s| s.stack.iter().any(|e| e.is_triggered() && e.source == class));
        assert_eq!(s.stack.len(), 1, "{name}");
        let s = until(s, true, quiet);
        let hand = |n: usize| s.zone_count(Zone::Hand(0)) == cards + n;
        match name {
            "A-Wizard Class" => assert!(hand(2)),
            "Artificer Class" => assert!(hand(1) && s.objects.iter().any(|o| o.zone == Zone::Hand(0) && o.card_id == card("Bonesplitter"))),
            "Warlock Class" => assert!(hand(1) && s.zone_count(Zone::Graveyard(0)) == spent + 2),
            // The card found is the one discarded, and that costs an opponent 2.
            "Cool but Rude" => assert!(hand(0) && s.zone_count(Zone::Graveyard(0)) == spent + 1 && s.player(1).life == life - 2),
            _ => assert!(hand(0), "{name}"),
        }
    }
}

/// Its targets are chosen for the ability, so the level is safe if they go.
#[test]
fn does_machines_keeps_its_level_without_its_targets() {
    for removed in 0..=2 {
        let (mut s, class) = table("Does Machines", 1);
        let artifacts = [0, 1].map(|_| put(&mut s, "Bonesplitter", Zone::Graveyard(0), 0));
        put(&mut s, "Grizzly Bears", Zone::Graveyard(0), 0);
        // Once it is on the stack it asks for its targets: take the most.
        let mut s = level_up(s, class);
        while s.pending_choice.is_some() || !s.stack.iter().any(|e| e.is_triggered() && e.source == class) {
            let legal = legal_actions(&s, registry());
            let most = legal.iter().filter(|a| !matches!(a, Action::Concede)).max_by_key(|a| match a {
                Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
                    1 + selection.targets.iter().filter(|t| matches!(t, TargetChoice::Object(id) if artifacts.contains(id))).count(),
                _ => 0,
            }).unwrap().clone();
            s = step(s, most, registry()).0;
        }
        for &id in &artifacts[..removed] { Effect::ExileFromGraveyard { target: id }.execute(&mut s); }
        let s = until(s, true, quiet);
        assert_eq!(s.objects.get(class).unwrap().class_level(), 2);
        assert_eq!((s.zone_count(Zone::Hand(0)), s.zone_count(Zone::Graveyard(0))), (2 - removed, 1), "{removed} removed");
    }
}
