// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5or: "whenever you attack" triggers once, however many creatures attack
//! and whichever they are (CR 508.3d), and what it targets is an attacker
//! where the card says so.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::stack::{StackEntry, StackEntryKind};
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, PlayerId};
use arcana_core::zones::Zone;

const PLUS: CounterKind = CounterKind::PlusOnePlusOne;

/// The cards, and the level a Class needs.
const CARDS: [(&str, u32); 66] = [
    // These triggered once for each attacker.
    ("Alora, Cheerful Mastermind", 0), ("Alora, Cheerful Thief", 0), ("Alora, Merry Thief", 0),
    ("Alora, Rogue Companion", 0), ("Araña, Heart of the Spider", 0), ("Battlesong Berserker", 0),
    ("Boggart Prankster", 0), ("Bonny Pall, Clearcutter", 0), ("Chocobo Knights", 0),
    ("Clavileño, First of the Blessed", 0), ("Cool but Rude", 1), ("Doors of Durin", 0), ("Family's Favor", 0),
    ("Far Fortune, End Boss", 0), ("Fire Navy Trebuchet", 0), ("Ghalta and Mavren", 0), ("Grim Javelineer", 0),
    ("Gut, True Soul Zealot", 0), ("Hazardroot Herbalist", 0), ("Hunter's Talent", 2), ("Invisible Woman", 0),
    ("Kamiz, Obscura Oculus", 0), ("Krydle of Baldur's Gate", 0), ("Leader's Talent", 1),
    ("Madame Web, Clairvoyant", 0), ("Marshal of the Lost", 0), ("Moira Brown, Guide Author", 0),
    ("Most Valuable Slayer", 0), ("Mr. Orfeo, the Boulder", 0), ("Rampaging Geoderm", 0),
    ("Rev, Tithe Extractor", 0), ("Riddle Gate Gargoyle", 0), ("Rilsa Rael, Kingpin", 0),
    ("Seasoned Dungeoneer", 0), ("Tegan Jovanka", 0), ("The Tenth Doctor", 0), ("Urdnan, Dromoka Warrior", 0),
    ("Warren Warleader", 0),
    // These only as they attacked themselves.
    ("Adeline, Resplendent Cathar", 0), ("Alora, Cheerful Assassin", 0), ("Alora, Cheerful Scout", 0),
    ("Alora, Cheerful Swashbuckler", 0), ("Apothecary White", 0), ("Banon, the Returners' Leader", 0),
    ("Guide of Souls", 0), ("Labyrinth Adversary", 0), ("Optimus Prime, Hero", 0), ("Salvation Colossus", 0),
    ("Temmet, Naktamun's Will", 0), ("Vv'viza, Orbital Overseer", 0),
    // This once a turn.
    ("Raffine, Scheming Seer", 0),
    // And these had the condition written out.
    ("Boosted Sloop", 0), ("Gossip's Talent", 2), ("Haunted Hellride", 0), ("Item Shopkeep", 0),
    ("Kiora of Salt and Sand", 0), ("Misty Mountains Raider", 0), ("Obsessive Pursuit", 0), ("Paladin Class", 3),
    ("Ranger Class", 2), ("The Chief Warg", 0), ("Hologram Janeway", 0), ("La'An Noonien-Singh, Security", 0),
    ("Tactical Officer", 0), ("Una Chin-Riley, Number One", 0), ("Worf, Honor-Bound Warrior", 0),
];

/// "Whenever you attack while creatures you control have total power 8 or
/// greater".
const IN_FORCE: [&str; 5] = [
    "Hologram Janeway", "La'An Noonien-Singh, Security", "Tactical Officer", "Una Chin-Riley, Number One",
    "Worf, Honor-Bound Warrior",
];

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

fn on_board(s: &mut GameState, name: &str, player: PlayerId) -> ObjectId { put(s, name, Zone::Battlefield, player) }

/// `active`'s main phase, and player 0's card with what it asks for.
fn table(active: PlayerId, name: &str, level: u32) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] { for _ in 0..30 { put(&mut s, "Forest", Zone::Library(p), p); } }
    s.turn.active_player = active;
    s.turn.turn_number = 3 + active as u32;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    // Enough for two attacks of any size here.
    s.player_mut(1 - active).life = 200;
    let it = on_board(&mut s, name, 0);
    let o = s.objects.get_mut(it).unwrap();
    o.add_counters(CounterKind::Level, level);
    // Optimus Prime prints the ability on its back.
    if name == "Optimus Prime, Hero" { o.visible_face = 1; }
    if name == "Kiora of Salt and Sand" { s.loyalty_activated_this_turn.insert(it); }
    (s, it)
}

/// A Goblin Warrior, a Vampire and a Wizard, each a target for some card:
/// with a +1/+1 counter, and all but the Wizard, whose power stays under 3,
/// equipped. Their total power is 13.
fn party(s: &mut GameState, player: PlayerId) -> [ObjectId; 3] {
    ["Goblin Piker", "Barony Vampire", "Fugitive Wizard"].map(|name| {
        let it = on_board(s, name, player);
        s.objects.get_mut(it).unwrap().add_counters(PLUS, 1);
        if name != "Fugitive Wizard" {
            let axe = on_board(s, "Bonesplitter", player);
            Effect::Attach { equipment_or_aura: axe, target: it }.execute(s);
        }
        it
    })
}

/// Pass, or answer what is asked: no, else the first answer.
fn next(s: GameState) -> GameState {
    let legal = legal_actions(&s, registry());
    let no = |a: &&Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: false }, .. });
    let action = legal.iter().find(no).or_else(|| legal.iter().find(|a| a.is_pass()))
        .or_else(|| legal.iter().find(|a| !matches!(a, Action::Concede))).expect("something to do").clone();
    step(s, action, registry()).0
}

fn until(mut s: GameState, there: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..600 {
        if there(&s) { return s; }
        s = next(s);
    }
    panic!("never got there");
}

/// The active player attacks with these: the state right after.
fn declare(s: GameState, with: &[ObjectId]) -> GameState {
    let s = until(s, |s| legal_actions(s, registry()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
    let defending = DefendingEntity::Player(1 - s.turn.active_player);
    let attackers = with.iter().map(|&attacker| AttackerDeclaration { attacker, defending: defending.clone() }).collect();
    step(s, Action::DeclareAttackers { attackers }, registry()).0
}

fn ability(s: &GameState, source: ObjectId) -> Option<&StackEntry> {
    s.stack.iter().find(|e| e.is_triggered() && e.source == source)
}

/// Attack with these, and count how often the ability of `source` that comes
/// first goes on the stack before blocks: what it does may set off another
/// (Temmet's draw). The state is that of the end of this combat.
fn attack(s: GameState, source: ObjectId, with: &[ObjectId]) -> (GameState, usize) {
    let mut s = declare(s, with);
    let (mut first, mut seen) = (None, BTreeSet::new());
    for _ in 0..600 {
        if s.turn.step == Step::EndCombat { return (s, seen.len()); }
        for e in s.stack.iter().filter(|e| e.source == source && s.turn.step == Step::DeclareAttackers) {
            let StackEntryKind::TriggeredAbility { trigger_id, .. } = &e.kind else { continue };
            if first.get_or_insert(*trigger_id) == trigger_id { seen.insert(e.id); }
        }
        s = next(s);
    }
    panic!("combat never ended");
}

/// Three creatures attack and the card stays home: one ability. An opponent
/// attacks: none.
#[test]
fn it_triggers_once_whoever_attacks() {
    for (name, level) in CARDS {
        for active in [0, 1] {
            let (mut s, it) = table(active, name, level);
            let with = party(&mut s, active);
            assert_eq!(attack(s, it, &with).1, (active == 0) as usize, "{name}, player {active} attacks");
        }
    }
}

/// And once again in the next combat of the same turn.
#[test]
fn it_triggers_in_each_combat() {
    for (name, level) in CARDS {
        let (mut s, it) = table(0, name, level);
        let with = party(&mut s, 0);
        let turn = s.turn.turn_number;
        Effect::AdditionalCombatPhase.execute(&mut s);
        let (mut s, first) = attack(s, it, &with);
        for id in with { s.objects.get_mut(id).unwrap().status.tapped = false; }
        let (s, second) = attack(s, it, &with);
        assert_eq!((first, second, s.turn.turn_number), (1, 1, turn), "{name}");
    }
}

/// "Target attacking creature" is no creature that stayed home, whoever
/// controls it, and the narrower ones are as narrow as printed.
#[test]
fn only_an_attacker_is_a_target() {
    const GOBLIN: usize = 0;
    const VAMPIRE: usize = 1;
    const WIZARD: usize = 2;
    let all = &[GOBLIN, VAMPIRE, WIZARD][..];
    for (name, level, legal) in [
        ("Alora, Cheerful Assassin", 0, all), ("Alora, Cheerful Mastermind", 0, all), ("Alora, Cheerful Scout", 0, all),
        ("Alora, Cheerful Swashbuckler", 0, all), ("Alora, Cheerful Thief", 0, all), ("Alora, Merry Thief", 0, all),
        ("Araña, Heart of the Spider", 0, all), ("Boggart Prankster", 0, &[GOBLIN]),
        ("Clavileño, First of the Blessed", 0, &[VAMPIRE]), ("Family's Favor", 0, all), ("Grim Javelineer", 0, all),
        ("Hunter's Talent", 2, all), ("Kamiz, Obscura Oculus", 0, all), ("Leader's Talent", 1, all),
        ("Most Valuable Slayer", 0, all), ("Rampaging Geoderm", 0, all), ("Rilsa Rael, Kingpin", 0, all),
        // A Goblin Piker is a Warrior.
        ("Seasoned Dungeoneer", 0, &[GOBLIN, WIZARD]),
    ] {
        let (mut s, it) = table(0, name, level);
        let with = party(&mut s, 0);
        party(&mut s, 0);
        party(&mut s, 1);
        let s = until(declare(s, &with), |s| ability(s, it).is_some());
        let clause = &ability(&s, it).unwrap().target_requirements[0];
        let targets: Vec<_> = s.objects.iter().map(|o| o.id)
            .filter(|&id| clause.matches_choice(&TargetChoice::Object(id), &s, it, 0)).collect();
        assert_eq!(targets, legal.iter().map(|&i| with[i]).collect::<Vec<_>>(), "{name}");
    }
}

/// Clavileño's "isn't a Demon": a Vampire that already is one can't be chosen.
#[test]
fn clavileno_passes_over_a_demon() {
    let (mut s, it) = table(0, "Clavileño, First of the Blessed", 0);
    let with = party(&mut s, 0);
    let demon = registry().interner().lookup("Demon").unwrap();
    s.objects.get_mut(with[1]).unwrap().characteristics.subtypes.0.insert(demon);
    assert_eq!(attack(s, it, &with).1, 0);
}

/// Adeline makes her token though she stays home, and a token that enters
/// attacking was not declared as an attacker.
#[test]
fn adeline_answers_any_attack() {
    for attackers in [1, 2] {
        let (mut s, adeline) = table(0, "Adeline, Resplendent Cathar", 0);
        let with: Vec<_> = (0..attackers).map(|_| on_board(&mut s, "Fugitive Wizard", 0)).collect();
        let (s, abilities) = attack(s, adeline, &with);
        let tokens = s.objects.iter().filter(|o| o.is_token && o.zone.is_battlefield()).count();
        assert_eq!((abilities, tokens, s.player(1).life), (1, 1, 200 - attackers - 1));
    }
}

/// "While": asked as you attack, of the creatures that stay home too, and not
/// again as the ability resolves.
#[test]
fn while_is_asked_only_as_you_attack() {
    for name in IN_FORCE {
        for total in [7, 8] {
            let (mut s, it) = table(0, name, 0);
            let vanguard = on_board(&mut s, "Elite Vanguard", 0);
            let home = on_board(&mut s, "Ornithopter", 0);
            let theirs = on_board(&mut s, "Grizzly Bears", 1);
            let more = total - 2 - script::power_of(&s, it);
            s.objects.get_mut(home).unwrap().add_counters(PLUS, more as u32);
            let s = declare(s, &[vanguard]);
            if total == 7 {
                assert_eq!(attack_count(s, it), 0, "{name} with 7");
                continue;
            }
            // Aim at the opponent's creature where that is legal.
            let mut s = until(s, |s| ability(s, it).is_some());
            if s.pending_choice.is_some() {
                let aim = |a: &&Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
                    if selection.targets.contains(&TargetChoice::Object(theirs)));
                let legal = legal_actions(&s, registry());
                if let Some(action) = legal.iter().find(aim) { s = step(s, action.clone(), registry()).0; }
            }
            let mut s = until(s, |s| s.pending_choice.is_none());
            Effect::DestroyPermanent { target: home }.execute(&mut s);
            let mut s = until(s, |s| ability(s, it).is_none());
            let counters = |s: &GameState, id| s.objects.get(id).unwrap().count_counters(PLUS);
            match name {
                "Hologram Janeway" => assert_eq!(counters(&s, theirs), 1),
                "Tactical Officer" => assert_eq!(counters(&s, it), 1),
                "Una Chin-Riley, Number One" => assert!(s.has_keyword(vanguard, &KeywordAbility::FirstStrike)),
                "Worf, Honor-Bound Warrior" => assert_eq!(script::power_of(&s, it), 2),
                _ => while s.turn.phase == Phase::Combat {
                    assert!(!legal_actions(&s, registry()).iter().any(|a| matches!(a,
                        Action::DeclareBlockers { blockers } if blockers.iter().any(|b| b.blocker == theirs))), "{name}");
                    s = next(s);
                },
            }
        }
    }
}

/// The abilities of `source` seen from here to the end of combat.
fn attack_count(mut s: GameState, source: ObjectId) -> usize {
    let mut seen = BTreeSet::new();
    while s.turn.phase == Phase::Combat {
        seen.extend(ability(&s, source).map(|e| e.id));
        s = next(s);
    }
    seen.len()
}

/// The Chief Warg asks for one creature with power 4 or greater, also only as
/// you attack: the life is lost with the Warg gone.
#[test]
fn the_chief_warg_wants_a_strong_creature() {
    for (counters, abilities) in [(0, 0), (1, 1)] {
        let (mut s, warg) = table(0, "The Chief Warg", 0);
        let vanguard = on_board(&mut s, "Elite Vanguard", 0);
        let theirs = on_board(&mut s, "Craw Wurm", 1);
        assert_eq!(script::power_of(&s, theirs), 6);
        s.objects.get_mut(warg).unwrap().add_counters(PLUS, counters);
        let s = declare(s, &[vanguard]);
        assert_eq!(attack_count(s.clone(), warg), abilities, "power {}", 3 + counters);
        if abilities == 0 { continue }
        let mut s = until(s, |s| ability(s, warg).is_some());
        Effect::DestroyPermanent { target: warg }.execute(&mut s);
        let s = until(s, |s| ability(s, warg).is_none());
        assert_eq!(s.player(0).life, 19);
    }
}
