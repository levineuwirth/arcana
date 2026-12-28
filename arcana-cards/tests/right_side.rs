// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Whose permanents a card counts, changes or targets (A1.5kq).
//!
//! "Creatures target player controls" are that player's and nobody else's,
//! and a count of "Goblins you control" leaves the other Goblins out. Every
//! card here once asked for the wrong side or for no side at all. Each plays
//! on a table of three, where "an opponent" and "that player" are different
//! people and the acting player is not always player 0.

use std::collections::BTreeSet;

use arcana_core::combat::DefendingEntity;
use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, AlternateFace, CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

const SEATS: [PlayerId; 3] = [0, 1, 2];
/// Enough for every threshold here ("if you control six or more lands").
const MANY: usize = 6;

/// Which of the card's abilities is run.
#[derive(Clone, Copy, Debug)]
enum Run { Spell, Act(usize), Trig(usize), If(usize) }
use Run::{Act, If, Spell, Trig};

/// Whose permanents the ability is about.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Whose {
    /// "You control".
    You,
    /// "Target player controls", "defending player controls".
    That,
    /// "Each player … they control": what happens to a player depends on
    /// that player's alone.
    Each,
    /// The same, said of each opponent.
    EachOpponent,
    /// No side named: everyone's.
    Everyone,
}
use Whose::{Each, EachOpponent, Everyone, That, You};

/// Card, ability, whose, and the permanents it is about.
type Row = (&'static str, Run, Whose, &'static [&'static str]);

const FOREST: &[&str] = &["Forest"];
const ISLAND: &[&str] = &["Island"];
const SWAMP: &[&str] = &["Swamp"];
const MOUNTAIN: &[&str] = &["Mountain"];
const NONBASIC: &[&str] = &["Wasteland"];
const BEAR: &[&str] = &["Grizzly Bears"];
const TAPPED_BEAR: &[&str] = &["tapped", "Grizzly Bears"];
const BIG: &[&str] = &["Craw Wurm"];
const ARTIFACT: &[&str] = &["Sol Ring"];
const EQUIPMENT: &[&str] = &["Bonesplitter"];
const FAERIE: &[&str] = &["Cloud Sprite"];
const VAMPIRE: &[&str] = &["Vampire Nighthawk"];
const GOBLIN: &[&str] = &["Goblin Piker"];
const MERFOLK: &[&str] = &["Merfolk of the Pearl Trident"];
const ELF: &[&str] = &["Llanowar Elves"];

#[rustfmt::skip]
const LOOKUPS: &[Row] = &[
    // The named player's.
    ("River's Rebuke", Spell, That, BEAR), ("Sudden Disappearance", Spell, That, BEAR),
    ("Rain of Daggers", Spell, That, BEAR), ("Aggravate", Spell, That, BEAR),
    ("Radiating Lightning", Spell, That, BEAR), ("Chandra's Flame Wave", Spell, That, BEAR),
    ("Ember Gale", Spell, That, &["Savannah Lions", "Merfolk of the Pearl Trident"]),
    ("Public Execution", Spell, That, BEAR), ("Gulf Squid", Trig(0), That, FOREST),
    ("Jangling Automaton", Trig(0), That, TAPPED_BEAR), ("Borrowing 100,000 Arrows", Spell, That, TAPPED_BEAR),
    ("Anathemancer", Trig(0), That, NONBASIC), ("Generous Plunderer", Trig(1), That, ARTIFACT),
    ("Terra Ravager", Trig(0), That, FOREST), ("The Motherlode, Excavator", Trig(0), That, NONBASIC),
    ("The Fall of Kroog", Spell, That, BEAR), ("Scroll of Isildur", Trig(2), That, TAPPED_BEAR),
    ("Siege Dragon", Trig(1), That, BEAR), ("Siege Dragon", Trig(1), That, &["Wall of Wood"]),
    ("Tempest Caller", Trig(0), That, BEAR), ("Overwhelming Forces", Spell, That, BEAR),
    ("Theft of Dreams", Spell, That, TAPPED_BEAR), ("Kiora Bests the Sea God", Trig(1), That, BEAR),
    ("Flame Wave", Spell, That, BEAR), ("Curious Herd", Spell, That, ARTIFACT),
    // Each player's own.
    ("Incite Rebellion", Spell, Each, BEAR), ("Sunspine Lynx", Trig(0), Each, NONBASIC),
    ("Pox", Spell, Each, BEAR), ("Pox", Spell, Each, FOREST), ("Pox Plague", Spell, Each, ARTIFACT),
    ("Stern Judge", Act(0), Each, SWAMP), ("Shatter the Sky", Spell, Each, BIG),
    ("Typhoon", Spell, EachOpponent, ISLAND), ("Thornbow Archer", Trig(0), EachOpponent, ELF),
    // Yours.
    ("Surge of Thoughtweft", Spell, You, &["Goldmeadow Harrier"]), ("Harpoon Sniper", Act(0), You, MERFOLK),
    ("Noggle Hedge-Mage", If(0), You, ISLAND), ("Noggle Hedge-Mage", If(1), You, MOUNTAIN),
    ("Krenko, Mob Boss", Act(0), You, GOBLIN), ("Fathom Fleet Boarder", Trig(0), You, &["Talas Merchant"]),
    ("Takenuma Bleeder", Trig(0), You, &["Grinning Demon"]), ("Takenuma Bleeder", Trig(1), You, &["Grinning Demon"]),
    ("Spitting Earth", Spell, You, MOUNTAIN), ("Blood-Chin Rager", Trig(0), You, &["Mardu Hordechief"]),
    ("Hope Against Hope", Trig(0), You, BEAR), ("Sigil of the Nayan Gods", Trig(0), You, BEAR),
    ("All That Glitters", Trig(0), You, ARTIFACT), ("Radha, Heart of Keld", Act(0), You, FOREST),
    ("Ajani, Wise Counselor", Act(0), You, BEAR), ("Sanctum Weaver", Act(0), You, &["Mass Hysteria"]),
    ("Urza's Tower", Act(0), You, &["Urza's Mine", "Urza's Power Plant"]), ("Might of Alara", Spell, You, FOREST),
    ("Baru, Fist of Krosa", Act(0), You, FOREST), ("Vedalken Certarch", Act(0), You, ARTIFACT),
    ("Eternal Flame", Spell, You, MOUNTAIN), ("Armed Response", Spell, You, EQUIPMENT),
    ("Dazzling Denial", Spell, You, &["Storm Crow"]), ("Brambleguard Veteran", Trig(0), You, &["Raccoon Rallier"]),
    ("Tomb of Urami", Act(1), You, FOREST), ("A-Saheeli, Filigree Master", Act(0), You, ARTIFACT),
    ("A-Saheeli, Filigree Master", Act(2), You, &["Ornithopter"]), ("Saheeli, Filigree Master", Act(2), You, &["Ornithopter"]),
    ("Myrel, Shield of Argive", Trig(0), You, &["Glory Seeker"]), ("Genemorph Imago", Trig(0), You, FOREST),
    ("Scourge of Fleets", Trig(0), You, ISLAND), ("Voldaren Ambusher", Trig(0), You, VAMPIRE),
    ("Koth of the Hammer", Act(1), You, MOUNTAIN), ("Slavering Nulls", Trig(0), You, SWAMP),
    ("Go-Shintai of Boundless Vigor", Trig(0), You, &["Sanctum of Stone Fangs"]), ("Peppersmoke", Spell, You, FAERIE),
    ("Sage's Dousing", Spell, You, &["Fugitive Wizard"]), ("Judgment Bolt", Spell, You, EQUIPMENT),
    ("Edgar, King of Figaro", Trig(0), You, ARTIFACT), ("Soulhunter Rakshasa", Trig(0), You, SWAMP),
    ("Baloth Packhunter", Trig(0), You, &["Baloth Packhunter"]), ("Mirkwood Channeler", Trig(0), You, FOREST),
    ("Eastfarthing Farmer", Trig(0), You, &["Gingerbrute"]), ("Voja, Jaws of the Conclave", Trig(0), You, ELF),
    ("Voja, Jaws of the Conclave", Trig(0), You, &["Tundra Wolves"]), ("Spell Stutter", Spell, You, FAERIE),
    ("Goblin General", Trig(0), You, GOBLIN), ("Rofellos, Llanowar Emissary", Act(0), You, FOREST),
    ("Ishkanah, Grafwidow", Act(0), You, &["Giant Spider"]), ("Magus of the Coffers", Act(0), You, SWAMP),
    ("Malakir Bloodwitch", Trig(0), You, VAMPIRE), ("Summon: Good King Mog XII", Trig(3), You, &["Stiltzkin, Moogle Merchant"]),
    ("Nessian Game Warden", Trig(0), You, FOREST), ("Marrow-Gnawer", Act(0), You, &["Typhoid Rats"]),
    ("Xenagos, the Reveler", Act(0), You, BEAR), ("Lasyd Prowler", Trig(0), You, FOREST),
    ("Calamitous Cave-In", Spell, You, &["Echoing Deeps"]), ("Invasion of Lorwyn", Trig(0), You, FOREST),
    ("Nahiri, Heir of the Ancients", Act(2), You, EQUIPMENT), ("Kaito, Bane of Nightmares", Act(0), You, &["Ninja of the Deep Hours"]),
    // Yours, asked while the effect happens.
    ("Loyal Inventor", Trig(0), You, &["Royal Assassin"]), ("Aquitect's Will", Spell, You, MERFOLK),
    ("Ravenous Demon", Trig(0), You, &["Elite Vanguard"]), ("Mayael's Aria", Trig(0), You, BIG),
    ("Mayael's Aria", Trig(0), You, &["Worldspine Wurm"]), ("Thunderous Orator", Trig(0), You, &["Wind Drake"]),
    ("Shepherd of the Clouds", Trig(0), You, &["Gloryheath Lynx"]), ("The First Iroan Games", Trig(2), You, BIG),
    ("Ob Nixilis, the Adversary", Act(0), You, &["Forge Devil"]),
    // Everyone's.
    ("Orc General", Act(0), Everyone, &["Mardu Roughrider"]), ("Phyrexian Driver", Trig(0), Everyone, &["Bog Smugglers"]),
];

struct Table { s: GameState, source: ObjectId, fodder: Vec<ObjectId>, neutral: Vec<ObjectId> }

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("no card named {name}"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

/// `you` with the card, `have[p]` of the permanents it is about on each
/// side, and the same bystanders for all. Permanents a side does not have
/// are in exile, so that every object has the same id on every table.
fn table(reg: &CardRegistry, (card, run, _, fodder): Row, you: PlayerId, have: [bool; 3]) -> Table {
    let mut s = GameState::new(3, 0);
    s.turn.active_player = you;
    let (tapped, names) = if fodder[0] == "tapped" { (true, &fodder[1..]) } else { (false, fodder) };
    let mut neutral = Vec::new();
    for p in SEATS {
        s.players[p as usize].mana_pool.add_mana(ManaColor::Colorless, 5, NULL_OBJECT_ID);
        for name in ["Hill Giant", "Jace Beleren", "Plains"] { neutral.push(put(&mut s, reg, p, Zone::Battlefield, name)) }
        neutral.push(put(&mut s, reg, p, Zone::Graveyard(p), "Grizzly Bears"));
        for n in 0..12 {
            let card = put(&mut s, reg, p, Zone::Library(p), if n % 2 == 0 { "Sol Ring" } else { "Hill Giant" });
            s.players[p as usize].library_top_to_bottom.push(card);
            neutral.push(card);
            if n < 6 { neutral.push(put(&mut s, reg, p, Zone::Hand(p), "Giant Growth")) }
        }
    }
    // Something to counter, and a land that is no one's basic.
    let growth = put(&mut s, reg, (you + 1) % 3, Zone::Stack, "Giant Growth");
    let chars = s.objects.get(growth).unwrap().characteristics.clone();
    let card_id = s.objects.get(growth).unwrap().card_id;
    s.stack.push(StackEntry::new_spell(growth, (you + 1) % 3, card_id, chars, TargetSelection::new(), vec![], None));
    let source = put(&mut s, reg, you, if matches!(run, Spell) { Zone::Stack } else { Zone::Battlefield }, card);
    (s.currently_resolving, s.currently_resolving_controller) = (Some(source), Some(you));
    // An Aura is on your bystander.
    if reg.get_by_str(card).unwrap().base_characteristics.types.is_enchantment() {
        s.objects.get_mut(source).unwrap().attached_to = Some(neutral[neutral.len() / 3 * you as usize]);
    }
    let mut ids = Vec::new();
    for p in SEATS {
        for n in 0..MANY {
            let zone = if have[p as usize] { Zone::Battlefield } else { Zone::Exile };
            let id = put(&mut s, reg, p, zone, names[n % names.len()]);
            s.objects.get_mut(id).unwrap().status.tapped = tapped;
            ids.push(id);
        }
    }
    neutral.extend([growth, source]);
    Table { s, source, fodder: ids, neutral }
}

/// Everything the ability's first legal targets can be, `at`'s first.
fn choose(reqs: &[TargetRequirement], t: &Table, you: PlayerId, at: Option<PlayerId>) -> Option<TargetSelection> {
    let mut chosen = TargetSelection::new();
    for r in reqs {
        let seats: Vec<_> = at.map_or(SEATS.to_vec(), |p| vec![p]);
        let mut options: Vec<_> = seats.iter().map(|&p| TargetChoice::Player(p)).collect();
        for &p in &seats {
            options.extend(t.neutral.iter().filter(|&&id| t.s.objects.get(id).unwrap().controller == p)
                .map(|&id| TargetChoice::Object(id)));
        }
        // The Fall of Kroog wants a land, Mirkwood Channeler an Elf: any
        // permanent the card itself is about will do too.
        options.extend(t.fodder.iter().map(|&id| TargetChoice::Object(id)));
        let found = options.into_iter().find(|c| r.matches_choice(c, &t.s, t.source, you));
        match found {
            Some(c) => chosen.targets.push(c),
            None if at.is_some() && chosen.targets.is_empty() => return None,
            None => {}
        }
    }
    Some(chosen)
}

/// Carry out `e`. A choice it leaves open is written down and not made, and
/// so is a sacrifice, against the player who is told to make it.
fn carry_out(e: Effect, s: &mut GameState, asked: &mut [String; 3]) {
    match e {
        Effect::Sequence(es) => for e in es { carry_out(e, s, asked) },
        Effect::Sacrifice { player, count, .. } => asked[player as usize] += &format!("sacrifice {count} "),
        e => {
            e.execute(s);
            let then = s.pending_choice_follow_up.take();
            if let Some(c) = s.pending_choice.take() { asked[c.choosing_player as usize] += &format!("{:?} {then:?} ", c.kind) }
        }
    }
}

/// Run it and carry out what it says; returns the answer of a condition, and
/// what each player is asked. `None` when it cannot be aimed at `at`.
fn play(reg: &CardRegistry, row: Row, you: PlayerId, at: Option<PlayerId>, t: &mut Table) -> Option<(bool, [String; 3])> {
    let def = reg.get_by_str(row.0).unwrap();
    let foe = at.unwrap_or((you + 1) % 3);
    let effects: Vec<Effect> = match row.1 {
        Spell => {
            let a = def.spell_ability.as_ref().expect("a spell");
            let targets = choose(&a.target_requirements, t, you, at)?;
            let o = t.s.objects.get(t.source).unwrap();
            let entry = StackEntry::new_spell(t.source, you, o.card_id, o.characteristics.clone(), targets, vec![], Some(2));
            (a.effect)(&t.s, &entry, reg)
        }
        Act(i) => {
            let a = &def.activated_abilities[i];
            let ctx = ActivationContext {
                source: t.source, controller: you, ability_index: i, x_value: Some(2), sacrificed: vec![], exiled: vec![],
                targets: choose(&a.target_requirements, t, you, at)?, card_id: t.s.objects.get(t.source).unwrap().card_id,
            };
            (a.effect)(&t.s, &ctx, reg)
        }
        Trig(i) => {
            let a = &def.triggered_abilities[i];
            let trigger_event = if row.0 == "Slavering Nulls" {
                GameEvent::DamageDealt { source: t.source, target: DamageTarget::Player(foe), amount: 2, is_combat: true }
            } else {
                GameEvent::CreatureAttacks { attacker: t.source, defending: DefendingEntity::Player(foe) }
            };
            let targets = if a.target_requirements.is_empty() && at == Some(you) { return None }
                else { choose(&a.target_requirements, t, you, at)? };
            let trig = PendingTrigger {
                source: t.source, trigger_id: a.id, controller: you, trigger_event, targets,
                effect_override: None, intervening_if: None, affected: None,
            };
            (a.effect)(&t.s, &trig, reg)
        }
        If(i) => {
            let f = def.triggered_abilities[i].intervening_if.expect("an intervening if");
            return Some((f(&t.s, t.source, you, reg), Default::default()));
        }
    };
    let mut asked = Default::default();
    for e in effects { carry_out(e, &mut t.s, &mut asked) }
    Some((false, asked))
}

/// How an object looks now, however it got that way.
fn look(s: &GameState, id: ObjectId) -> String {
    let Some(o) = s.objects.get(id) else { return "gone".into() };
    let chars = (o.zone == Zone::Battlefield).then(|| s.compute_characteristics(id));
    format!("{o:?} {chars:?}")
}

/// The table after the ability, as far as `about` goes: a player and what
/// they have, or everybody. The permanents the card is about are left out,
/// and `changed` says which sides' of those are not as they were.
#[derive(PartialEq, Debug)]
struct After { rest: String, changed: BTreeSet<PlayerId>, untouched: BTreeSet<PlayerId> }

fn after(reg: &CardRegistry, row: Row, you: PlayerId, at: Option<PlayerId>, about: Option<PlayerId>, have: [bool; 3]) -> Option<After> {
    let mut t = table(reg, row, you, have);
    let was: Vec<String> = t.fodder.iter().map(|&id| look(&t.s, id)).collect();
    let whose: Vec<PlayerId> = t.neutral.iter().map(|&id| t.s.objects.get(id).unwrap().owner).collect();
    let (answer, asked) = play(reg, row, you, at, &mut t)?;
    let mut rest = format!("{answer} ");
    for p in SEATS.into_iter().filter(|&p| about.is_none_or(|q| p == q)) {
        let who = &t.s.players[p as usize];
        rest += &format!("{} life, {:?}, {} energy, asked {}\n", who.life, who.mana_pool, who.energy, asked[p as usize]);
        for zone in [Zone::Hand(p), Zone::Library(p), Zone::Graveyard(p), Zone::Exile, Zone::Battlefield] {
            let new: Vec<_> = t.s.objects.objects_in_zone(zone)
                .filter(|o| o.owner == p && !t.fodder.contains(&o.id)).map(|o| o.id).collect();
            rest += &format!("{zone:?} {}\n", new.len());
            for id in new { if t.s.objects.get(id).unwrap().is_token { rest += &look(&t.s, id) } }
        }
        for (&id, _) in t.neutral.iter().zip(&whose).filter(|(_, &q)| q == p) { rest += &look(&t.s, id) }
    }
    let (mut changed, mut untouched) = (BTreeSet::new(), BTreeSet::new());
    for p in SEATS {
        for n in 0..MANY {
            let k = p as usize * MANY + n;
            if look(&t.s, t.fodder[k]) == was[k] { untouched.insert(p); } else { changed.insert(p); }
        }
    }
    Some(After { rest, changed, untouched })
}

/// What is wrong with a card, or nothing: more of the other sides' changes
/// nothing, theirs are left alone, and more of the right side's matters.
fn wrong(reg: &CardRegistry, row: Row, you: PlayerId, at: Option<PlayerId>, side: PlayerId, about: Option<PlayerId>) -> Option<Vec<&'static str>> {
    let only = |p| SEATS.map(|q| q == p);
    let run = |have| after(reg, row, you, at, about, have);
    let (none, right, others, all) = (run([false; 3])?, run(only(side))?, run(only(side).map(|b| !b))?, run([true; 3])?);
    let mut found = Vec::new();
    if none.rest != others.rest { found.push("counts others' when the right side has none") }
    if right.rest != all.rest { found.push("counts others' too") }
    if about.is_none() && [&others, &all].iter().any(|a| a.changed.iter().any(|&p| p != side)) { found.push("changes others'") }
    if others.rest == all.rest && !all.changed.contains(&side) { found.push("does not see the right side's") }
    Some(found)
}

#[test]
fn a_card_acts_on_the_side_it_names() {
    let reg = arcana_cards::build_catalog();
    let (mut bad, mut at_yourself) = (BTreeSet::new(), BTreeSet::new());
    for &row in LOOKUPS {
        for you in [0, 1] {
            let mut say = |what: Option<Vec<&'static str>>| for w in what.into_iter().flatten() {
                bad.insert(format!("{} {:?}: {w}", row.0, row.1));
            };
            match row.2 {
                You => say(wrong(&reg, row, you, None, you, None)),
                That => for p in SEATS {
                    let what = wrong(&reg, row, you, Some(p), p, None);
                    assert!(p == you || what.is_some(), "{} aims at an opponent", row.0);
                    if p == you && what.is_some() { at_yourself.insert(row.0); }
                    say(what);
                },
                Each | EachOpponent => for p in SEATS {
                    if p != you || row.2 == Each { say(wrong(&reg, row, you, None, p, Some(p))) }
                },
                Everyone => {
                    let a = after(&reg, row, you, None, None, [true; 3]).unwrap();
                    if a.changed.len() < 3 || !a.untouched.is_empty() { say(Some(vec!["leaves some out"])) }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} on the wrong side:\n{}", bad.len(), bad.into_iter().collect::<Vec<_>>().join("\n"));
    // "Target player" may be you, and then it is your own that change.
    assert_eq!(at_yourself.into_iter().collect::<Vec<_>>(), [
        "Aggravate", "Anathemancer", "Chandra's Flame Wave", "Ember Gale", "Flame Wave", "Gulf Squid",
        "Radiating Lightning", "River's Rebuke", "Sudden Disappearance",
    ]);
}

/// "For each opponent who controls fewer creatures than you": each is
/// compared with you alone, not all of them together.
#[test]
fn each_opponent_is_compared_with_you_alone() {
    let reg = arcana_cards::build_catalog();
    let drawn = |name, i: usize, you: PlayerId, bears: [usize; 3]| {
        let mut t = table(&reg, (name, Trig(i), You, BEAR), you, [false; 3]);
        for p in SEATS { for k in 0..bears[p as usize] {
            t.s.objects.set_zone(t.fodder[p as usize * MANY + k], Zone::Battlefield);
        } }
        let hand = |s: &GameState| s.objects.objects_in_zone(Zone::Hand(you)).count();
        let had = hand(&t.s);
        play(&reg, (name, Trig(i), You, BEAR), you, None, &mut t).unwrap();
        hand(&t.s) - had
    };
    let mut bad = Vec::new();
    for (name, i, each) in [("Voice of Many", 0, 1), ("Birth of the Imperium", 2, 2)] {
        let own = usize::from(name == "Voice of Many"); // a creature itself
        let cards = [drawn(name, i, 0, [3 - own, 2, 2]), drawn(name, i, 1, [2, 3 - own, 5]), drawn(name, i, 0, [3 - own, 3, 4])];
        if cards != [2 * each, each, 0] { bad.push(format!("{name} draws {cards:?}")) }
    }
    // "If an opponent controls more lands than you."
    let more = |you: PlayerId, lands: [usize; 3]| {
        let row = ("Knight of the White Orchid", If(0), You, FOREST);
        let mut t = table(&reg, row, you, [false; 3]);
        for p in SEATS { for k in 0..lands[p as usize] {
            t.s.objects.set_zone(t.fodder[p as usize * MANY + k], Zone::Battlefield);
        } }
        play(&reg, row, you, None, &mut t).unwrap().0
    };
    let more = [more(0, [2, 3, 0]), more(1, [3, 2, 0]), more(0, [3, 2, 2]), more(1, [2, 2, 2])];
    if more != [true, true, false, false] { bad.push(format!("Knight of the White Orchid says {more:?}")) }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Every target requirement the registry holds for a card.
fn requirements(def: &CardDefinition) -> Vec<&TargetRequirement> {
    fn spell(a: &SpellAbilityDef) -> impl Iterator<Item = &TargetRequirement> {
        a.target_requirements.iter().chain(a.modal.iter().flat_map(|m| &m.clauses).flat_map(|c| &c.target_requirements))
    }
    let back = def.alternate_face.as_ref().and_then(|f| match f {
        AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f)
            | AlternateFace::Transform(f) => f.spell_ability.as_ref(),
    });
    def.spell_ability.iter().chain(back).flat_map(spell)
        .chain(def.activated_abilities.iter().flat_map(|a| &a.target_requirements))
        .chain(def.triggered_abilities.iter().flat_map(|a| &a.target_requirements))
        .collect()
}

/// "Another creature" is anyone's, "an enchantment you control" yours.
#[test]
fn a_trigger_watches_the_side_it_names() {
    let reg = arcana_cards::build_catalog();
    let mut bad = Vec::new();
    for (name, whose, what) in [
        ("Soul's Attendant", Everyone, "Grizzly Bears"), ("Essence Warden", Everyone, "Grizzly Bears"),
        ("Slinza, the Spiked Stampede", Everyone, "Craw Wurm"), ("Knight of Doves", You, "Mass Hysteria"),
    ] {
        let TriggerCondition::ZoneChange { filter, .. } =
            &reg.get_by_str(name).unwrap().triggered_abilities[0].trigger_condition else { panic!("{name}") };
        for you in [0, 1] {
            let mut s = GameState::new(3, 0);
            let source = put(&mut s, &reg, you, Zone::Battlefield, name);
            let seen = SEATS.map(|p| {
                let id = put(&mut s, &reg, p, Zone::Battlefield, what);
                filter.matches_with_source(s.objects.get(id).unwrap(), &s, source, you)
            });
            if seen != SEATS.map(|p| whose == Everyone || p == you) { bad.push(format!("{name}, player {you}: {seen:?}")) }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

const ANYONES: &[&str] = &["Combustion Man", "Deranged Outcast", "Flamestick Courier", "Quirion Druid"];
const OWN: &[&str] = &[
    "Barbarian Guides", "Battlesong Berserker", "Cheeky House-Mouse", "Earthbending Lesson", "Enduring Bondwarden",
    "Mob Lookout", "Pollen-Shield Hare", "Rage-Scarred Berserker", "Reputable Merchant", "Shrouded Shepherd",
    "Whirlwing Stormbrood", "Wilson, Subtle Bear",
    // "Enchant creature you control", and an artifact or a land.
    "Aquitect's Defenses", "Aspect of Lamprey", "Avatar Destiny", "Bloodfire Infusion", "Brilliant Wings",
    "Caribou Range", "Cartouche of Ambition", "Cartouche of Knowledge", "Cartouche of Solidarity",
    "Cartouche of Zeal", "Chains of Custody", "Coalition Flag", "Crackling Emergence", "Cradle of Safety",
    "Craving of Yeenoghu", "Dizzying Gaze", "Dying Wish", "Earthlore", "Etali's Favor", "Faith Unbroken",
    "Fire Whip", "Flamespeaker's Will", "Hardlight Containment", "Hot Springs", "Inferno Fist", "Iroas's Blessing",
    "Lost in Memories", "Mortal Obstinacy", "Murder Investigation", "Nature's Chosen", "Necrogen Communion",
    "Pain for All", "Planeswalkerificate", "Saving Grace", "Setessan Training", "Shardmage's Rescue",
    "Sheltered by Ghosts", "Starlit Mantle", "Supernatural Rescue", "Tempest Technique", "Veteran's Voice",
];
const OPPONENTS: &[&str] = &[
    "Ancient Hellkite", "Chandra's Incinerator", "Coveted Peacock", "Davriel's Withering", "Davriel, Soul Broker",
    "Dawning Purist", "Deus of Calamity", "Elite Scaleguard", "Elminster's Simulacrum", "Fear of Burning Alive",
    "Feline Sovereign", "Goblin Racketeer", "Greatsword of Tyr", "Grenzo, Havoc Raiser", "Grimgrin, Corpse-Born", "Huntmaster of the Fells",
    "Joven and Chandler", "Kogla, the Titan Ape", "Leatherhead, Swamp Stalker", "Mage-Ring Responder",
    "Mistblade Shinobi", "Moradin's Disciples", "Mordant Dragon", "Rust Scarab", "Schema Thief", "Skirk Commando",
    "Snapping Thragg", "Soltari Visionary", "Somnophore", "The Tarrasque", "Trygon Predator",
    "Wakka, Devoted Guardian", "Warkite Marauder",
    "Betrayal", "Honest Work", "Nurgle's Rot",
];
/// Those with another ability that has a target too, and whose that is.
const ANOTHER: &[(&str, &str)] = &[
    ("Faith Unbroken", "opponents'"), ("Hardlight Containment", "opponents'"), ("Greatsword of Tyr", "own"),
    ("Fire Whip", "all"), ("Inferno Fist", "all"), ("Joven and Chandler", "all"), ("Mortal Obstinacy", "all"),
    // "When this Aura enters, target creature can't block this turn."
    ("Cartouche of Zeal", "all"),
    // "When you cast this spell, tap up to two target creatures you don't control."
    ("Supernatural Rescue", "opponents'"),
];

/// A target is only what the ability names (CR 115.1), and an Aura spell
/// targets what it can enchant (CR 303.4a).
#[test]
fn a_target_is_on_the_side_the_card_names() {
    let reg = arcana_cards::build_catalog();
    let mut bad = Vec::new();
    for (names, whose) in [(ANYONES, "all"), (OWN, "own"), (OPPONENTS, "opponents'")] {
        for (name, you) in names.iter().flat_map(|n| [(n, 0), (n, 1)]) {
            let mut s = GameState::new(3, 0);
            let board: Vec<_> = SEATS.into_iter().flat_map(|p| {
                ["Grizzly Bears", "Sol Ring", "Mass Hysteria", "Forest", "Jace Beleren"].map(|n| (p, n))
            }).map(|(p, n)| (p, put(&mut s, &reg, p, Zone::Battlefield, n))).collect();
            // Flamestick Courier wants a Goblin, whoever's.
            let of = if *name == "Flamestick Courier" { "Goblin Piker" } else { "Grizzly Bears" };
            let board: Vec<_> = board.into_iter().chain(SEATS.map(|p| (p, put(&mut s, &reg, p, Zone::Battlefield, of)))).collect();
            let source = put(&mut s, &reg, you, Zone::Battlefield, name);
            // What each requirement offers, those that offer no permanent left out.
            let offered: Vec<BTreeSet<PlayerId>> = requirements(reg.get_by_str(name).unwrap()).into_iter()
                .map(|r| board.iter().filter(|(_, id)| r.matches_choice(&TargetChoice::Object(*id), &s, source, you))
                    .map(|&(p, _)| p).collect())
                .filter(|o: &BTreeSet<_>| !o.is_empty()).collect();
            let side = |whose| SEATS.into_iter()
                .filter(|&p| whose == "all" || (p == you) == (whose == "own")).collect::<BTreeSet<_>>();
            let want = side(whose);
            let other = ANOTHER.iter().find(|(n, _)| n == name).map(|&(_, whose)| side(whose));
            if !offered.contains(&want) || offered.iter().any(|o| *o != want && Some(o) != other.as_ref()) {
                bad.push(format!("{name}, player {you}: {offered:?}, not {want:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} on the wrong side:\n{}", bad.len(), bad.join("\n"));
}
