// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5or: "whenever you attack" triggers once, however many creatures attack
//! and whichever they are (CR 508.3d), and what it targets is an attacker
//! where the card says so. So do "whenever you attack with three or more
//! creatures" and "whenever one or more Rats you control attack"; "attack a
//! player" is once for each player attacked (CR 508.3e). What some of them do
//! then is below (A1.5oz).

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::stack::{StackEntry, StackEntryKind};
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, PlayerId, PtValue, SupertypeSet, TypeLine};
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
    count_to_the_end(declare(s, with), source)
}

/// [`attack`], from the declaration on.
fn count_to_the_end(mut s: GameState, source: ObjectId) -> (GameState, usize) {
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

// "With three or more", "one or more Rats", "attack a player" (the second part).

/// What makes one of these creatures one that the card asks for.
#[derive(Clone, Copy, Debug)]
enum Kind { Any, Is(&'static str), IsNot(&'static str), Artifact, Counter, Flying, Legendary, Strong, Weak, Token }
use Kind::*;

/// A Grizzly Bears that is one of `kind`, or else is not. Legendary ones have
/// a name each.
fn bears(s: &mut GameState, player: PlayerId, kind: Kind, is_one: bool) -> ObjectId {
    let names = ["Bird", "Lizard", "Goblin", "Orc", "Rat", "Knight", "Faerie", "Zombie"];
    let name = names[s.objects.iter().filter(|o| o.characteristics.supertypes.0 & SupertypeSet::LEGENDARY != 0).count() % 8];
    let id = on_board(s, "Grizzly Bears", player);
    let o = s.objects.get_mut(id).unwrap();
    let mut becomes = |word: &str| {
        o.characteristics.subtypes.0.insert(registry().interner().lookup(word).unwrap());
    };
    match (kind, is_one) {
        (Is(word), true) | (IsNot(word), false) => becomes(word),
        (Artifact, true) => o.characteristics.types.0 |= TypeLine::ARTIFACT,
        (Counter, true) => o.add_counters(PLUS, 1),
        (Flying, true) => o.characteristics.keywords.push(KeywordAbility::Flying),
        (Legendary, true) => {
            o.characteristics.supertypes.0 |= SupertypeSet::LEGENDARY;
            o.characteristics.name = registry().interner().lookup(name).unwrap();
        }
        (Strong, true) => o.add_counters(PLUS, 2),
        (Weak, true) => o.characteristics.power = Some(PtValue::Fixed(1)),
        (Token, true) => o.is_token = true,
        (Any, false) => unreachable!("every creature is one"),
        _ => {}
    }
    id
}

/// "Whenever you attack with N or more creatures".
const ENOUGH: [(&str, usize); 7] = [
    ("Armasaur Guide", 3), ("Craig Boone, Novac Guard", 2), ("Escarpment Fortress", 2),
    ("Gallia of the Endless Dance", 3), ("Military Intelligence", 2), ("Overwhelming Instinct", 3),
    ("Seasoned Consultant", 3),
];

/// "Whenever you attack with one or more [kind]", or "whenever one or more
/// [kind] you control attack".
const SOME: [(&str, Kind); 28] = [
    ("Hermes, Overseer of Elpis", Is("Bird")), ("Hired Claw", Is("Lizard")),
    ("Interceptor, Shadow's Hound", Legendary), ("Jolene, Plundering Pugilist", Strong),
    ("Kratos, Stoic Father", Is("God")), ("Metropolis Angel", Counter), ("Mordor Trebuchet", Is("Goblin")),
    ("Mordor Trebuchet", Is("Orc")), ("Persistent Marshstalker", Is("Rat")),
    ("Sidar Jabari of Zhalfir", Is("Knight")), ("Talion's Messenger", Is("Faerie")),
    ("Varina, Lich Queen", Is("Zombie")), ("Witch-king, Sky Scourge", Is("Wraith")),
    ("Alibou, Ancient Witness", Artifact), ("Aloy, Savior of Meridian", Artifact),
    ("Choco, Seeker of Paradise", Is("Bird")), ("Chong and Lily, Nomads", Is("Bard")),
    ("General Kreat, the Boltbringer", Is("Goblin")), ("Soaring Thought-Thief", Is("Rogue")),
    ("Teo, Spirited Glider", Flying), ("The Earth King", Strong), ("The Ur-Dragon", Is("Dragon")),
    ("Vulpine Harvester", Is("Phyrexian")), ("Zurzoth, Chaos Rider", Is("Devil")),
    ("Anim Pakal, Thousandth Moon", IsNot("Gnome")), ("Lulu, Curious Hollyphant", Flying),
    ("Lulu, Inspiring Hollyphant", Flying), ("Lulu, Vengeful Hollyphant", Flying),
];

/// "Whenever one or more [kind] you control attack a player".
const EACH_PLAYER: [(&str, Kind); 6] = [
    ("Attuma, Atlantean Warlord", Is("Merfolk")), ("Gornog, the Red Reaper", Is("Warrior")),
    ("Meriadoc Brandybuck", Is("Halfling")), ("Neyali, Suns' Vanguard", Token),
    ("Rigo, Streetwise Mentor", Weak), ("Soaring Lightbringer", Any),
];

/// `active`'s main phase among `players`, with player 0's card where it
/// triggers from, and seven cards in their graveyard, two of them artifacts.
fn table_of(players: u8, active: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut s = GameState::new(players as _, 7);
    for p in 0..players as PlayerId {
        for _ in 0..30 { put(&mut s, "Forest", Zone::Library(p), p); }
        s.player_mut(p).life = 200;
    }
    s.turn.active_player = active;
    s.turn.turn_number = 7 + active as u32;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    for card in ["Bonesplitter", "Bonesplitter", "Forest", "Forest", "Forest", "Forest", "Forest"] { put(&mut s, card, Zone::Graveyard(0), 0); }
    let from_the_graveyard = ["Interceptor, Shadow's Hound", "Persistent Marshstalker"].contains(&name);
    let it = put(&mut s, name, if from_the_graveyard { Zone::Graveyard(0) } else { Zone::Battlefield }, 0);
    if name == "Party Dude" { s.objects.get_mut(it).unwrap().add_counters(CounterKind::Level, 3); }
    (s, it)
}

/// A planeswalker of `player`'s to attack.
fn walker(s: &mut GameState, player: PlayerId) -> DefendingEntity {
    let id = on_board(s, "Ajani Goldmane", player);
    s.objects.get_mut(id).unwrap().add_counters(CounterKind::Loyalty, 100);
    DefendingEntity::Planeswalker(id)
}

/// Each of these attacks that one: the state right after.
fn declare_at(s: GameState, with: &[(ObjectId, DefendingEntity)]) -> GameState {
    let s = until(s, |s| legal_actions(s, registry()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
    let attackers = with.iter().map(|(attacker, whom)| AttackerDeclaration { attacker: *attacker, defending: whom.clone() }).collect();
    step(s, Action::DeclareAttackers { attackers }, registry()).0
}

/// Attack like this, and count the abilities of `source` as [`attack`] does.
fn attack_at(s: GameState, source: ObjectId, with: &[(ObjectId, DefendingEntity)]) -> usize {
    count_to_the_end(declare_at(s, with), source).1
}

/// Attack in two combats of one turn, each time with creatures made for it,
/// and count the abilities of `source` in each.
fn in_two_combats(mut s: GameState, source: ObjectId, party: impl Fn(&mut GameState) -> Vec<ObjectId>) -> [usize; 2] {
    Effect::AdditionalCombatPhase.execute(&mut s);
    let turn = s.turn.turn_number;
    let counts = [0; 2].map(|_| {
        let with = party(&mut s);
        let (after, count) = attack(s.clone(), source, &with);
        s = after;
        count
    });
    assert_eq!(s.turn.turn_number, turn, "two combats of one turn");
    counts
}

/// Fewer than printed: nothing. That many or more: once, in each combat.
#[test]
fn three_or_more_are_counted() {
    for (name, enough) in ENOUGH {
        for attackers in enough - 1..=enough + 1 {
            let (s, it) = table_of(2, 0, name);
            let counts = in_two_combats(s, it, |s| (0..attackers).map(|_| bears(s, 0, Any, true)).collect());
            assert_eq!(counts, [(attackers >= enough) as usize; 2], "{name} with {attackers}");
        }
        let (mut s, it) = table_of(2, 1, name);
        let with = [0; 4].map(|_| bears(&mut s, 1, Any, true));
        assert_eq!(attack(s, it, &with).1, 0, "{name}: an opponent attacks");
    }
}

/// Two of the kind and one other attack: once, in each combat. The other one
/// alone, or an opponent's: nothing.
#[test]
fn some_of_a_kind_trigger_it_once() {
    for (name, kind) in SOME {
        for (active, ones, expected) in [(0, 2, 1), (0, 1, 1), (0, 0, 0), (1, 2, 0)] {
            let (s, it) = table_of(2, active, name);
            let counts = in_two_combats(s, it, |s| (0..=ones).map(|i| bears(s, active, kind, i > 0)).collect());
            assert_eq!(counts, [expected; 2], "{name}: {ones} {kind:?} of player {active}");
        }
    }
    // Mavren Fein: nontoken Vampires.
    for (vampires, token, expected) in [(2, false, 1), (1, true, 0), (0, false, 0)] {
        let (mut s, it) = table_of(2, 0, "Mavren Fein, Dusk Apostle");
        let mut with = vec![bears(&mut s, 0, Any, true)];
        with.extend((0..vampires).map(|_| bears(&mut s, 0, Is("Vampire"), true)));
        for &id in &with[1..] { s.objects.get_mut(id).unwrap().is_token = token; }
        assert_eq!(attack(s, it, &with).1, expected, "Mavren Fein: {vampires}, token {token}");
    }
}

/// Three players: two of the kind attack one of them and a third attacks the
/// other, so it triggers for each. Rigo asks for planeswalkers too.
#[test]
fn attack_a_player_is_once_for_each_player() {
    let (one, two) = (DefendingEntity::Player(1), DefendingEntity::Player(2));
    // Gornog targets a creature of the player who was attacked.
    let table_of = |players, active, name| {
        let (mut s, it) = table_of(players, active, name);
        for p in 1..players { on_board(&mut s, "Ornithopter", p); }
        (s, it)
    };
    for (name, kind) in EACH_PLAYER {
        let (mut s, it) = table_of(3, 0, name);
        let with = [0; 3].map(|_| bears(&mut s, 0, kind, true));
        let walker = walker(&mut s, 1);
        let on = |whom: [&DefendingEntity; 3]| {
            let with: Vec<_> = with.iter().copied().zip(whom.map(|w| w.clone())).collect();
            attack_at(s.clone(), it, &with)
        };
        let rigo = (name == "Rigo, Streetwise Mentor") as usize;
        assert_eq!(on([&one, &one, &one]), 1, "{name}: one player");
        assert_eq!(on([&one, &one, &two]), 2, "{name}: two players");
        assert_eq!(on([&walker, &walker, &walker]), rigo, "{name}: a planeswalker");
        assert_eq!(on([&one, &walker, &two]), 2 + rigo, "{name}: two players and a planeswalker");

        // Again in the next combat, and not for others or for an opponent's.
        let (s, it) = table_of(2, 0, name);
        assert_eq!(in_two_combats(s, it, |s| vec![bears(s, 0, kind, true), bears(s, 0, kind, true)]), [1, 1], "{name}: two combats");
        let (mut s, it) = table_of(2, 1, name);
        let theirs = bears(&mut s, 1, kind, true);
        assert_eq!(attack(s, it, &[theirs]).1, 0, "{name}: an opponent attacks");
        if matches!(kind, Any) { continue }
        let (mut s, it) = table_of(2, 0, name);
        let other = bears(&mut s, 0, kind, false);
        assert_eq!(attack(s, it, &[other]).1, 0, "{name}: another creature");
    }
}

/// Who attacks whom, for the cards that ask. Each row is an attack of one
/// player's two creatures, and which of the cards it sets off once.
#[test]
fn who_attacks_whom() {
    let cards = ["Duelist's Heritage", "Avatar Roku, Firebender", "Ancestor Dragon", "Party Dude", "Reveille Squad",
        "Ever-Watching Threshold", "Lulu, Stern Guardian", "Mangara, the Diplomat", "Zurzoth, Chaos Rider"];
    // Attacker, the player attacked, and how many go for their planeswalker.
    for (attacker, whom, at_walker, expected) in [
        (0, 1, 0, [1, 1, 1, 1, 0, 0, 0, 0, 1]),
        (0, 1, 1, [1, 1, 1, 1, 0, 0, 0, 0, 1]),
        (0, 1, 2, [1, 1, 1, 0, 0, 0, 0, 0, 0]),
        (1, 0, 0, [1, 1, 0, 0, 1, 1, 1, 1, 0]),
        (1, 0, 1, [1, 1, 0, 0, 1, 1, 1, 1, 0]),
        (1, 0, 2, [1, 1, 0, 0, 0, 1, 0, 1, 0]),
        (1, 2, 0, [1, 1, 0, 1, 0, 0, 0, 0, 0]),
    ] {
        for (name, expected) in cards.into_iter().zip(expected) {
            let (mut s, it) = table_of(3, attacker, name);
            let with = [0; 2].map(|_| bears(&mut s, attacker, Is("Devil"), true));
            let walker = walker(&mut s, whom);
            let with: Vec<_> = with.into_iter().enumerate()
                .map(|(i, id)| (id, if i < at_walker { walker.clone() } else { DefendingEntity::Player(whom) })).collect();
            assert_eq!(attack_at(s, it, &with), expected, "{name}: {attacker} attacks {whom}, {at_walker} at the planeswalker");
        }
    }
    // One is not enough for Mangara, and Reveille Squad has to be untapped.
    let (mut s, it) = table_of(2, 1, "Mangara, the Diplomat");
    let lone = bears(&mut s, 1, Any, true);
    assert_eq!(attack(s, it, &[lone]).1, 0);
    let (mut s, it) = table_of(2, 1, "Reveille Squad");
    let lone = bears(&mut s, 1, Any, true);
    s.objects.get_mut(it).unwrap().status.tapped = true;
    assert_eq!(attack(s, it, &[lone]).1, 0);
}

/// "Target attacking creature", and Lulu's "target creature attacking you".
#[test]
fn these_target_attackers_too() {
    for name in ["Duelist's Heritage", "Party Dude", "Lulu, Stern Guardian"] {
        let active = (name == "Lulu, Stern Guardian") as PlayerId;
        let (mut s, it) = table_of(2, active, name);
        let with = [0; 3].map(|_| bears(&mut s, active, Any, true));
        for p in [0, 1] { bears(&mut s, p, Any, true); }
        let walker = walker(&mut s, 1 - active);
        let player = DefendingEntity::Player(1 - active);
        let s = declare_at(s, &[(with[0], player.clone()), (with[1], player), (with[2], walker)]);
        let s = until(s, |s| ability(s, it).is_some());
        let clause = &ability(&s, it).unwrap().target_requirements[0];
        let targets: Vec<_> = s.objects.iter().map(|o| o.id)
            .filter(|&id| clause.matches_choice(&TargetChoice::Object(id), &s, it, 0)).collect();
        assert_eq!(targets, with[..if active == 1 { 2 } else { 3 }], "{name}");
    }
}

/// "That many" are the creatures you attacked with, also one that is gone,
/// and no other.
#[test]
fn that_many_are_the_ones_that_attacked() {
    for (name, kind) in [("Varina, Lich Queen", Is("Zombie")), ("The Ur-Dragon", Is("Dragon")), ("Lulu, Inspiring Hollyphant", Flying)] {
        for one_dies in [false, true] {
            let (mut s, it) = table_of(2, 0, name);
            let with = [true, true, true, false].map(|is_one| bears(&mut s, 0, kind, is_one));
            bears(&mut s, 0, kind, true);
            // The card is one of the kind itself: Lulu asks for others.
            let s = declare(s, &[&with[..], &[it]].concat());
            let mut s = until(s, |s| ability(s, it).is_some());
            if one_dies { Effect::DestroyPermanent { target: with[0] }.execute(&mut s); }
            let (library, hand) = (s.zone_count(Zone::Library(0)), s.zone_count(Zone::Hand(0)));
            let s = until(s, |s| ability(s, it).is_none() && s.pending_choice.is_none());
            let drawn = library - s.zone_count(Zone::Library(0));
            let tokens = s.objects.iter().filter(|o| o.is_token && o.zone.is_battlefield()).count();
            let expected = match name {
                "Varina, Lich Queen" => (4, 0, 204, 0),
                "The Ur-Dragon" => (4, 3, 200, 0),
                _ => (0, 0, 200, 3),
            };
            assert_eq!((drawn, s.zone_count(Zone::Hand(0)) - hand, s.player(0).life, tokens), expected, "{name}, one dies: {one_dies}");
        }
    }
}

/// Gallia: yes trades a random card for two, no leaves things alone, and with
/// an empty hand nothing is asked. Escarpment Fortress just draws.
#[test]
fn the_two_that_were_missing() {
    for (cards, yes, hand, graveyard) in [(2, true, 3, 8), (2, false, 2, 7), (0, true, 0, 7)] {
        let (mut s, gallia) = table_of(2, 0, "Gallia of the Endless Dance");
        for _ in 0..cards { put(&mut s, "Forest", Zone::Hand(0), 0); }
        let with = [0; 3].map(|_| bears(&mut s, 0, Any, true));
        let s = until(declare(s, &with), |s| ability(s, gallia).is_some());
        let mut s = until(s, |s| ability(s, gallia).is_none() || s.pending_choice.is_some());
        assert_eq!(s.pending_choice.is_some(), cards > 0);
        if cards > 0 {
            let answer = |a: &&Action| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes);
            let action = legal_actions(&s, registry()).iter().find(answer).expect("asked").clone();
            s = step(s, action, registry()).0;
        }
        assert_eq!((s.zone_count(Zone::Hand(0)), s.zone_count(Zone::Graveyard(0))), (hand, graveyard), "{cards} cards, {yes}");
    }
    let (mut s, fortress) = table_of(2, 0, "Escarpment Fortress");
    let with = [0; 2].map(|_| bears(&mut s, 0, Any, true));
    assert_eq!(attack(s, fortress, &with).0.zone_count(Zone::Hand(0)), 1);
}

/// "With Merry and another legendary creature": both of them, as they attack.
#[test]
fn merry_needs_a_companion() {
    for (merry_attacks, legend, bear, expected) in
        [(true, true, false, 1), (true, false, true, 0), (false, true, true, 0), (true, false, false, 0)] {
        let (mut s, merry) = table_of(2, 0, "Merry, Esquire of Rohan");
        let companion = bears(&mut s, 0, Legendary, true);
        let other = bears(&mut s, 0, Any, true);
        let with: Vec<_> = [(merry_attacks, merry), (legend, companion), (bear, other)].into_iter()
            .filter(|(attacks, _)| *attacks).map(|(_, id)| id).collect();
        let s = declare(s, &with);
        assert_eq!(count_to_the_end(s.clone(), merry).1, expected, "Merry {merry_attacks}, legend {legend}, bear {bear}");
        if expected == 1 {
            // The other one has done its part by then.
            let mut s = until(s, |s| ability(s, merry).is_some());
            Effect::DestroyPermanent { target: companion }.execute(&mut s);
            assert_eq!(until(s, |s| ability(s, merry).is_none()).zone_count(Zone::Hand(0)), 1);
        }
    }
}

/// Ainok Strike Leader: with it, with your commander, or with both, once.
#[test]
fn ainok_strike_leader_or_your_commander() {
    for (leader, commander, bear, expected) in
        [(true, false, false, 1), (false, true, true, 1), (true, true, false, 1), (false, false, true, 0)] {
        let (mut s, it) = table_of(2, 0, "Ainok Strike Leader");
        let boss = bears(&mut s, 0, Any, true);
        s.objects.get_mut(boss).unwrap().is_commander = true;
        let other = bears(&mut s, 0, Any, true);
        let with: Vec<_> = [(leader, it), (commander, boss), (bear, other)].into_iter()
            .filter(|(attacks, _)| *attacks).map(|(_, id)| id).collect();
        assert_eq!(attack(s, it, &with).1, expected, "leader {leader}, commander {commander}, bear {bear}");
    }
}

// What the ability does, for the ones that did nothing at first (A1.5oz).

/// Player 0's turn, `with` attack, and the ability of `source` is on the stack.
fn triggered(s: GameState, source: ObjectId, with: &[ObjectId]) -> GameState {
    until(declare(s, with), |s| ability(s, source).is_some())
}

/// The ability of `source` has resolved, with what it asked answered.
fn resolved(s: GameState, source: ObjectId) -> GameState {
    until(s, |s| ability(s, source).is_none() && s.pending_choice.is_none())
}

fn drawn(s: &GameState) -> usize { 30 - s.zone_count(Zone::Library(0)) }

fn named(s: &GameState, name: &str) -> Vec<ObjectId> {
    let name = registry().interner().lookup(name);
    s.objects.iter().filter(|o| Some(o.characteristics.name) == name).map(|o| o.id).collect()
}

/// Two of the attackers at you or your planeswalker, or an opponent's second
/// spell in a turn: Mangara draws a card.
#[test]
fn mangara_draws() {
    for (you, your_walker, another, expected) in [(2, 0, 0, 1), (1, 1, 0, 1), (3, 0, 1, 1), (1, 0, 2, 0)] {
        let (mut s, it) = table_of(3, 1, "Mangara, the Diplomat");
        let walker = walker(&mut s, 0);
        let whom = [(you, DefendingEntity::Player(0)), (your_walker, walker), (another, DefendingEntity::Player(2))];
        let with: Vec<_> = whom.iter().flat_map(|(n, whom)| vec![whom.clone(); *n])
            .map(|whom| (bears(&mut s, 1, Any, true), whom)).collect();
        let s = count_to_the_end(declare_at(s, &with), it).0;
        assert_eq!(drawn(&s), expected, "{you} at you, {your_walker} at your planeswalker, {another} at another");
    }
    for (caster, expected) in [(1, [0, 1, 1]), (0, [0, 0, 0])] {
        let (mut s, _) = table_of(2, caster, "Mangara, the Diplomat");
        let spells = [0; 3].map(|_| put(&mut s, "Ornithopter", Zone::Hand(caster), caster));
        let after = spells.map(|spell| {
            let cast = legal_actions(&s, registry()).into_iter()
                .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).expect("castable");
            s = until(step(s.clone(), cast, registry()).0, |s| s.stack_is_empty());
            drawn(&s)
        });
        assert_eq!(after, expected, "player {caster} casts");
    }
}

/// Aloy discovers the greatest power among the artifact creatures that
/// attacked: 4, not 2, nor 6 of another creature or 8 of one at home.
#[test]
fn aloy_discovers_the_greatest_power() {
    for one_dies in [false, true] {
        let (mut s, aloy) = table_of(2, 0, "Aloy, Savior of Meridian");
        let top = ["Forest", "Craw Wurm", "Serra Angel", "Hill Giant", "Grizzly Bears"];
        for card in top { put(&mut s, card, Zone::Library(0), 0); }
        s.player_mut(0).library_top_to_bottom.rotate_right(top.len());
        let [small, big, plain, home] = [(true, 0), (true, 2), (false, 4), (true, 6)].map(|(artifact, more)| {
            let id = bears(&mut s, 0, Artifact, artifact);
            s.objects.get_mut(id).unwrap().add_counters(PLUS, more);
            id
        });
        assert_eq!(s.computed_power(home), Some(8));
        let mut s = triggered(s, aloy, &[small, big, plain]);
        if one_dies { Effect::DestroyPermanent { target: big }.execute(&mut s); }
        let s = resolved(s, aloy);
        let hand: Vec<_> = s.objects_in_zone(Zone::Hand(0)).map(|o| o.id).collect();
        assert_eq!(hand, named(&s, "Hill Giant"), "it dies: {one_dies}");
        assert_eq!(s.zone_count(Zone::Library(0)), 34, "the rest go to the bottom");
    }
}

/// Witch-king exiles cards for the total power of the Wraiths that attacked,
/// 2 and 4, and each can be played this turn.
#[test]
fn witch_king_exiles_their_total_power() {
    for one_dies in [false, true] {
        let (mut s, king) = table_of(2, 0, "Witch-king, Sky Scourge");
        let with = [(true, 0), (true, 2), (false, 0)].map(|(wraith, more)| {
            let id = bears(&mut s, 0, Is("Wraith"), wraith);
            s.objects.get_mut(id).unwrap().add_counters(PLUS, more);
            id
        });
        let mut s = triggered(s, king, &with);
        if one_dies { Effect::DestroyPermanent { target: with[1] }.execute(&mut s); }
        let s = resolved(s, king);
        assert_eq!(s.zone_count(Zone::Exile), 6, "one dies: {one_dies}");
        let s = until(s, |s| s.turn.phase == Phase::PostCombatMain && s.stack_is_empty() && s.priority_player() == 0);
        let plays: BTreeSet<_> = legal_actions(&s, registry()).into_iter().filter_map(|a| match a {
            Action::PlayLand { object_id, .. } => s.objects.get(object_id).filter(|o| o.zone == Zone::Exile).map(|o| o.id),
            _ => None,
        }).collect();
        assert_eq!(plays.len(), 6, "one dies: {one_dies}");
    }
}

/// The Lulus count the other flyers that attacked: three, not Lulu, the
/// creature without flying, or the flyer that stayed home.
#[test]
fn lulu_counts_the_other_flyers() {
    for one_dies in [false, true] {
        for (name, expected) in [("Lulu, Curious Hollyphant", (3, 2, 8, [200, 200, 200])), ("Lulu, Vengeful Hollyphant", (0, 0, 7, [203, 197, 197]))] {
            let (mut s, lulu) = table_of(3, 0, name);
            let mut with = [true, true, true, false].map(|flies| bears(&mut s, 0, Flying, flies)).to_vec();
            bears(&mut s, 0, Flying, true);
            with.push(lulu);
            let mut s = triggered(s, lulu, &with);
            // One that dies is a card in the graveyard too.
            if one_dies { Effect::ExilePermanent { target: with[0] }.execute(&mut s); }
            let s = resolved(s, lulu);
            let life = [0, 1, 2].map(|p| s.player(p).life);
            assert_eq!((drawn(&s), s.zone_count(Zone::Hand(0)), s.zone_count(Zone::Graveyard(0)), life), expected, "{name}, one leaves: {one_dies}");
        }
    }
}

/// Anim Pakal counts its counters with the one it has just got, or as many as
/// it really got; if it has died, those it had. The Gnomes are tapped and
/// attacking.
#[test]
fn anim_pakal_makes_a_gnome_for_each_counter() {
    for (beside, before, dies, counters, gnomes) in [
        (None, 0, false, 1, 1), (None, 2, false, 3, 3), (None, 2, true, 0, 2), (None, 0, true, 0, 0),
        (Some("Winding Constrictor"), 0, false, 2, 2), (Some("Winding Constrictor"), 2, true, 0, 2),
        // Two counters, so two Gnomes, and twice that many.
        (Some("Doubling Season"), 0, false, 2, 4),
    ] {
        let (mut s, pakal) = table_of(2, 0, "Anim Pakal, Thousandth Moon");
        s.objects.get_mut(pakal).unwrap().add_counters(PLUS, before);
        if let Some(card) = beside { on_board(&mut s, card, 0); }
        let with = bears(&mut s, 0, Any, true);
        let mut s = triggered(s, pakal, &[with]);
        if dies { Effect::DestroyPermanent { target: pakal }.execute(&mut s); }
        let s = resolved(s, pakal);
        let case = format!("{beside:?}, {before} before, dies: {dies}");
        assert_eq!(s.objects.get(pakal).map_or(0, |o| o.count_counters(PLUS)), counters, "{case}");
        let tokens: Vec<_> = s.objects.iter().filter(|o| o.is_token).collect();
        assert_eq!(tokens.len(), gnomes, "{case}");
        for o in tokens {
            assert!(o.status.tapped && s.combat.as_ref().unwrap().attacker(o.id).is_some(), "{case}");
            assert!(o.is_creature() && o.characteristics.types.0 & TypeLine::ARTIFACT != 0, "{case}");
            assert!(o.characteristics.subtypes.contains(registry().interner().lookup("Gnome").unwrap()), "{case}");
            assert_eq!((s.computed_power(o.id), s.computed_toughness(o.id)), (Some(1), Some(1)), "{case}");
        }
    }
}

/// "Other Satyrs you control get +1/+1", "other creatures you control get
/// +1/+0": not the card itself, nor an opponent's.
#[test]
fn others_are_not_the_card_itself() {
    for (name, own, other) in [("Gallia of the Endless Dance", (2, 2), (3, 3)), ("Escarpment Fortress", (3, 5), (3, 2))] {
        let (mut s, _) = table_of(2, 0, "Forest");
        let card = put(&mut s, name, Zone::Hand(0), 0);
        let [mine, theirs] = [0, 1].map(|p| bears(&mut s, p, Is("Satyr"), true));
        s.move_object_to_zone(card, Zone::Battlefield, MoveCause::AbilityResolution);
        let it = named(&s, name)[0];
        let s = resolved(until(s, |s| ability(s, it).is_some()), it);
        let size = |id| (s.computed_power(id).unwrap(), s.computed_toughness(id).unwrap());
        assert_eq!((size(it), size(mine), size(theirs)), (own, other, (2, 2)), "{name}");
        let haste = [mine, theirs].map(|id| s.has_keyword(id, &KeywordAbility::Haste));
        assert_eq!(haste, [name.starts_with("Gallia"), false], "{name}");
    }
}
