// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Enters with N counters" is part of how a permanent enters, so the
//! counters are there before state-based actions look at it and nothing goes
//! on the stack (CR 614.1c; A1.5ih). These cards added theirs with an enters
//! trigger: a 0/0 among them died before the trigger resolved.
//!
//! What a card says about how it enters holds on every route onto the
//! battlefield, not only when it is cast (CR 614.12; A1.5il).

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::{CardRegistry, EntersWithSpec};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

/// Every card moved from an enters trigger to `EntersWithSpec::Counters`:
/// its name, the kind of counter and how many.
const CARDS: [(&str, &str, u32); 120] = [
    ("A-Hagra Constrictor", "+1/+1", 2),
    ("Adaptive Shimmerer", "+1/+1", 3),
    ("Anthroplasm", "+1/+1", 2),
    ("Arwen, Mortal Queen", "indestructible", 1),
    ("Axiom Engraver", "oil", 2),
    ("Baloth Prime", "stun", 6),
    ("Belligerent Hatchling", "-1/-1", 4),
    ("Big Mother Mouser", "+1/+1", 2),
    ("Biting-Palm Ninja", "menace", 1),
    ("Bladed Ambassador", "oil", 1),
    ("Bloatfly Swarm", "+1/+1", 5),
    ("Bloodied Ghost", "-1/-1", 1),
    ("Bristlebane Battler", "-1/-1", 5),
    ("Captain America, Super-Soldier", "shield", 1),
    ("Carnifex Demon", "-1/-1", 2),
    ("Chainbreaker", "-1/-1", 2),
    ("Chaotic Goo", "+1/+1", 3),
    ("Clockwork Avian", "p1p0", 4),
    ("Clockwork Beetle", "+1/+1", 2),
    ("Clockwork Condor", "+1/+1", 3),
    ("Clockwork Dragon", "+1/+1", 6),
    ("Clockwork Steed", "+1/+0", 4),
    ("Clockwork Swarm", "+1/+0", 4),
    ("Clockwork Vorrac", "+1/+1", 4),
    ("Conductor of Cacophony", "+1/+1", 2),
    ("Crovax the Cursed", "+1/+1", 4),
    ("Daghatar the Adamant", "+1/+1", 4),
    ("Denry Klin, Editor in Chief", "+1/+1", 1),
    ("Disciplined Duelist", "shield", 1),
    ("District Mascot", "+1/+1", 1),
    ("Dockworker Drone", "+1/+1", 1),
    ("Encumbered Reejerey", "-1/-1", 3),
    ("Evolving Adaptive", "oil", 1),
    ("Faithful Watchdog", "+1/+1", 3),
    ("Falco Spara, Pactweaver", "shield", 1),
    ("Fertilid", "+1/+1", 2),
    ("Floodchaser", "+1/+1", 6),
    ("Ghave, Guru of Spores", "+1/+1", 5),
    ("Gitaxian Raptor", "oil", 3),
    ("Glen Elendra Guardian", "-1/-1", 1),
    ("Grakmaw, Skyclave Ravager", "+1/+1", 3),
    ("Grim Poppet", "-1/-1", 3),
    ("Hagra Constrictor", "+1/+1", 2),
    ("Heroes' Bane", "+1/+1", 4),
    ("Hexavus", "+1/+1", 6),
    ("Host of the Hereafter", "+1/+1", 2),
    ("Hovel Hurler", "-1/-1", 2),
    ("Icatian Javelineers", "javelin", 1),
    ("Iron Apprentice", "+1/+1", 1),
    ("Kalonian Hydra", "+1/+1", 4),
    ("Kappa Tech-Wrecker", "deathtouch", 1),
    ("Karstoderm", "+1/+1", 5),
    ("Leatherhead, Swamp Stalker", "hexproof", 1),
    ("Leech Bonder", "-1/-1", 2),
    ("Lily Bowen, Raging Grandma", "+1/+1", 2),
    ("Magnanimous Magistrate", "reprieve", 5),
    ("Migloz, Maze Crusher", "oil", 5),
    ("Mindless Automaton", "+1/+1", 2),
    ("Mindwarper", "+1/+1", 3),
    ("Monoskelion", "+1/+1", 1),
    ("Mossborn Hydra", "+1/+1", 1),
    ("Necrosquito", "oil", 2),
    ("Noosegraf Mob", "+1/+1", 5),
    ("Patrolling Peacemaker", "+1/+1", 2),
    ("Pentavus", "+1/+1", 5),
    ("Phantom Flock", "+1/+1", 3),
    ("Phantom Nantuko", "+1/+1", 2),
    ("Phantom Nishoba", "+1/+1", 7),
    ("Phantom Nomad", "+1/+1", 2),
    ("Phantom Tiger", "+1/+1", 2),
    ("Phantom Wurm", "+1/+1", 4),
    ("Phyrexian Seedling", "+1/+1", 1),
    ("Predation Steward", "oil", 2),
    ("Rasputin Dreamweaver", "dream", 7),
    ("Reaping Willow", "-1/-1", 2),
    ("Reluctant Dounguard", "-1/-1", 2),
    ("Reyhan, Last of the Abzan", "+1/+1", 3),
    ("Rhox Pummeler", "shield", 1),
    ("Rigo, Streetwise Mentor", "shield", 1),
    ("Roc Hatchling", "shell", 4),
    ("Salt Road Quartermasters", "+1/+1", 2),
    ("Sanctuary Warden", "shield", 2),
    ("Savage Firecat", "+1/+1", 7),
    ("Scourge of Skola Vale", "+1/+1", 2),
    ("Seer of the Bright Side", "cage", 2),
    ("Sekki, Seasons' Guide", "+1/+1", 8),
    ("Selfless Police Captain", "+1/+1", 1),
    ("Shinewend", "+1/+1", 1),
    ("Sisterhood of Karn", "+1/+1", 1),
    ("Skeleton Scavengers", "+1/+1", 1),
    ("Slurrk, All-Ingesting", "+1/+1", 5),
    ("Spike Drone", "+1/+1", 1),
    ("Spike Feeder", "+1/+1", 2),
    ("Spike Hatcher", "+1/+1", 6),
    ("Spike Rogue", "+1/+1", 2),
    ("Spike Soldier", "+1/+1", 3),
    ("Spike Tiller", "+1/+1", 3),
    ("Spike Weaver", "+1/+1", 3),
    ("Spiteful Squad", "+1/+1", 2),
    ("Spitting Hydra", "+1/+1", 4),
    ("Stingmoggie", "+1/+1", 2),
    ("Sturdy Hatchling", "-1/-1", 4),
    ("Swarm Shambler", "+1/+1", 1),
    ("Swarm of Bloodflies", "+1/+1", 2),
    ("Swooping Protector", "shield", 1),
    ("The Duke, Rebel Sentry", "+1/+1", 1),
    ("Thopter Squadron", "+1/+1", 3),
    ("Triskelavus", "+1/+1", 3),
    ("Triskelion", "+1/+1", 3),
    ("Underdark Beholder", "eyestalk", 10),
    ("Ursine Fylgja", "healing", 4),
    ("Vebulid", "+1/+1", 1),
    ("Voracious Hatchling", "-1/-1", 4),
    ("Vuzzle Spaceship", "+1/+1", 6),
    ("Wickerbough Elder", "-1/-1", 1),
    ("Wingshield Agent", "shield", 1),
    ("Woolly Razorback", "ice", 3),
    ("Workhorse", "+1/+1", 4),
    ("Xenosquirrels", "+1/+1", 2),
    ("Yorvo, Lord of Garenbrig", "+1/+1", 4),
];

/// Two of them are 0/0 and get +1/+1 for each oil counter on them, which no
/// card file states yet: they enter with their counters and die.
const STILL_DIE: [&str; 2] = ["Evolving Adaptive", "Necrosquito"];

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

fn card(reg: &CardRegistry, name: &str) -> CardId {
    reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is not registered"))
}

fn kind(reg: &CardRegistry, kind: &str) -> CounterKind {
    match kind {
        "+1/+1" => CounterKind::PlusOnePlusOne,
        "-1/-1" => CounterKind::MinusOneMinusOne,
        "shield" => CounterKind::Shield,
        "stun" => CounterKind::Stun,
        name => CounterKind::Named(reg.interner().lookup(name).unwrap_or_else(|| panic!("no {name} counter"))),
    }
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = card(reg, name);
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

/// Player 0's first main phase, with priority and six mana of each color.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] {
        for _ in 0..10 {
            put(&mut s, reg, p, Zone::Library(p), "Forest");
        }
    }
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 6, 0);
    }
    s.priority.give_to(0);
    s
}

/// The one action that is not a pass or a concession, else the pass.
fn act(s: GameState, reg: &CardRegistry) -> GameState {
    let acts = legal_actions(&s, reg);
    let act = acts.iter().find(|a| a.is_pass())
        .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede)))
        .expect("an action")
        .clone();
    engine::step(s, act, reg).0
}

/// Pass until the stack is empty and nothing is asked.
fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..40 {
        if s.stack_is_empty() && s.pending_choice.is_none() {
            return s;
        }
        s = act(s, reg);
    }
    panic!("the stack did not empty");
}

fn find<'a>(s: &'a GameState, card: CardId) -> &'a GameObject {
    s.objects.iter().find(|o| o.card_id == card).expect("the card is somewhere")
}

/// Player 0 casts `spell` from hand; the state with it on the stack.
fn cast(mut s: GameState, reg: &CardRegistry, spell: &str) -> GameState {
    let id = put(&mut s, reg, 0, Zone::Hand(0), spell);
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .unwrap_or_else(|| panic!("{spell} cannot be cast"));
    engine::step(s, cast, reg).0
}

/// Zombify returns `name` from player 0's graveyard. The state is the one in
/// which Zombify has just resolved: state-based actions have looked, and any
/// trigger of the entry is on the stack, not yet resolved.
fn raised(reg: &CardRegistry, name: &str) -> GameState {
    let mut s = table(reg);
    put(&mut s, reg, 0, Zone::Graveyard(0), name);
    let mut s = cast(s, reg, "Zombify");
    let spells = |s: &GameState| s.objects.iter().filter(|o| o.zone == Zone::Stack).count();
    assert_eq!(spells(&s), 1, "{name}: Zombify is on the stack");
    for _ in 0..4 {
        if s.objects.iter().any(|o| o.zone == Zone::Graveyard(0) && o.card_id == card(reg, "Zombify")) {
            return s;
        }
        s = act(s, reg);
    }
    panic!("{name}: Zombify did not resolve");
}

/// Each card is on the battlefield with its counters the moment it has
/// entered. With the enters trigger, it had none yet and a 0/0 was gone.
#[test]
fn each_card_has_its_counters_as_it_enters() {
    let reg = registry();
    let (mut wrong, mut record) = (Vec::new(), String::new());
    for (name, counter, count) in CARDS {
        let declared = reg.get(card(&reg, name)).unwrap().enters_with.iter().any(|spec| matches!(
            spec, EntersWithSpec::Counters { kind: k, count: n } if *k == kind(&reg, counter) && *n == count));
        if !declared {
            wrong.push(format!("{name}: does not declare {count} {counter}"));
        }
        let s = raised(&reg, name);
        let it = find(&s, card(&reg, name));
        let had = it.count_counters(kind(&reg, counter));
        if STILL_DIE.contains(&name) {
            if it.zone != Zone::Graveyard(0) {
                wrong.push(format!("{name}: {:?}; it lives now, so take it off STILL_DIE", it.zone));
            }
        } else if it.zone != Zone::Battlefield || had != count {
            wrong.push(format!("{name}: {:?} with {had} {counter}, want the battlefield with {count}", it.zone));
        }
        let s = settle(s, &reg);
        let it = find(&s, card(&reg, name));
        record += &format!(
            "{name}\t{:?}\t{}\t{}\t{}\t{}\t{}\n",
            it.zone, it.count_counters(kind(&reg, counter)), it.is_tapped(),
            s.player(0).life, s.player(1).life,
            s.objects.iter().filter(|o| o.zone == Zone::Battlefield).count(),
        );
    }
    // Where each card ends once everything has resolved, for comparing two builds.
    if let Ok(path) = std::env::var("ENTERS_WITH_RECORD") {
        std::fs::write(path, record).unwrap();
    }
    assert!(wrong.is_empty(), "{} faults over {} cards:\n{}", wrong.len(), CARDS.len(), wrong.join("\n"));
}

/// A 0/0 that enters with counters survives being cast, and there is no
/// moment to respond while it has none.
#[test]
fn a_zero_zero_is_cast_and_lives() {
    let reg = registry();
    let s = cast(table(&reg), &reg, "Noosegraf Mob");
    let s = act(act(s, &reg), &reg);
    let mob = find(&s, card(&reg, "Noosegraf Mob"));
    assert_eq!((mob.zone, mob.count_counters(CounterKind::PlusOnePlusOne)), (Zone::Battlefield, 5));
    assert!(s.stack_is_empty(), "nothing waits on the stack for its counters");
}

/// Baloth Prime "enters tapped with six stun counters": both, as it enters.
#[test]
fn baloth_prime_enters_tapped_with_its_counters() {
    let reg = registry();
    let s = cast(table(&reg), &reg, "Baloth Prime");
    let s = act(act(s, &reg), &reg);
    let baloth = find(&s, card(&reg, "Baloth Prime"));
    assert_eq!(baloth.zone, Zone::Battlefield);
    assert!(baloth.is_tapped(), "it enters tapped");
    assert_eq!(baloth.count_counters(CounterKind::Stun), 6);
}

/// What a card says about how it enters is read when an effect puts it onto
/// the battlefield, as when it is cast. Botanical Brawler, a 0/0 that
/// declared its two counters before this change, died when Zombify returned
/// it.
#[test]
fn a_returned_card_enters_as_its_text_says() {
    let reg = registry();
    let s = raised(&reg, "Botanical Brawler");
    let brawler = find(&s, card(&reg, "Botanical Brawler"));
    assert_eq!((brawler.zone, brawler.count_counters(CounterKind::PlusOnePlusOne)), (Zone::Battlefield, 2));
    let s = raised(&reg, "Purestrain Genestealer");
    let stealer = find(&s, card(&reg, "Purestrain Genestealer"));
    assert_eq!((stealer.zone, stealer.count_counters(CounterKind::PlusOnePlusOne)), (Zone::Battlefield, 2));
}

/// A land that enters tapped does so when Sakura-Tribe Scout puts it onto
/// the battlefield.
#[test]
fn a_tapped_land_put_onto_the_battlefield_enters_tapped() {
    let reg = registry();
    let mut s = table(&reg);
    let scout = put(&mut s, &reg, 0, Zone::Battlefield, "Sakura-Tribe Scout");
    put(&mut s, &reg, 0, Zone::Hand(0), "Dimir Guildgate");
    let tap = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == scout))
        .expect("the Scout's ability");
    let s = settle(engine::step(s, tap, &reg).0, &reg);
    let gate = find(&s, card(&reg, "Dimir Guildgate"));
    assert_eq!(gate.zone, Zone::Battlefield, "the Scout put the land onto the battlefield");
    assert!(gate.is_tapped(), "a Guildgate enters tapped");
}

/// X is 0 for a card that was not cast: Walking Ballista returned by Zombify
/// has no counters and dies.
#[test]
fn x_is_zero_for_a_card_that_was_not_cast() {
    let reg = registry();
    let s = raised(&reg, "Walking Ballista");
    assert_eq!(find(&s, card(&reg, "Walking Ballista")).zone, Zone::Graveyard(0));
}
