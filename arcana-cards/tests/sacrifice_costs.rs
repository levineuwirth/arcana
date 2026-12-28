// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5md: "Sacrifice a creature: …" sacrifices a permanent its controller
//! chooses, and an effect that speaks of the sacrificed permanent reads that
//! one as it last existed on the battlefield (CR 602.2b, 601.2h, 608.2h).
//!
//! `sacrifice_costs.tsv` lists every such cost on a registered card, read from
//! the printed text: the card, the place of the ability among its activated
//! abilities, and the words after "sacrifice". An ability registered once for
//! each color it can make has a row for each. The first test asks the words
//! and the registered cost about the same set of permanents. The others play
//! one card of each shape.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::{Action, AdditionalCostPayment};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationCost, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    seeded_subtype, subtype_card_types, ColorSet, CounterKind, ManaColor, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("sacrifice_costs.tsv");

/// Their cost can be charged, but their effect isn't written, so the ability is
/// left out: nobody pays for nothing. The generator's `NO_EFFECT` lists them too.
const NO_EFFECT: [&str; 15] = [
    "Audacious Reshapers", "Cartel Aristocrat", "Cleaver Skaab", "Dark Supplicant", "Dark-Dweller Oracle",
    "Koma and Toski, Compleated", "Maraleaf Rider", "Pygmy Giant", "Sloppity Bilepiper", "The Ever-Changing 'Dane",
    "The Karst, Enchanted", "Thelonite Druid", "Thoughtpicker Witch", "Undercity Informer", "Warehouse Thief",
];

fn registry() -> &'static CardRegistry {
    static REGISTRY: OnceLock<CardRegistry> = OnceLock::new();
    REGISTRY.get_or_init(arcana_cards::build_catalog)
}

/// The rows of the list: card, place, printed words.
fn rows() -> impl Iterator<Item = (&'static str, usize, &'static str)> {
    LIST.lines().filter(|l| !l.starts_with('#')).map(|l| {
        let mut f = l.split('\t');
        (f.next().unwrap(), f.next().unwrap().parse().unwrap(), f.next().unwrap())
    })
}

// --- the words -------------------------------------------------------------

/// A permanent as the words see it.
#[derive(Clone, Debug, Default)]
struct Thing {
    types: u16,
    colors: ColorSet,
    subtypes: Vec<&'static str>,
    supertypes: u8,
    token: bool,
    defender: bool,
    suspected: bool,
    /// The counter on it.
    counter: Option<&'static str>,
    name: &'static str,
}

/// "another creature or artifact", taken apart.
#[derive(Debug)]
struct Words {
    count: usize,
    another: bool,
    /// "this creature and …", "… and this artifact".
    this_too: bool,
    /// The words of each alternative.
    any: Vec<Vec<&'static str>>,
    with: Option<&'static str>,
    named: Option<&'static str>,
}

const TYPES: [(&str, u16); 5] = [
    ("creature", TypeLine::CREATURE), ("artifact", TypeLine::ARTIFACT), ("land", TypeLine::LAND),
    ("enchantment", TypeLine::ENCHANTMENT), ("planeswalker", TypeLine::PLANESWALKER),
];
const COLORS: [(&str, ColorSet); 5] = [
    ("white", ColorSet::white()), ("blue", ColorSet::blue()), ("black", ColorSet::black()),
    ("red", ColorSet::red()), ("green", ColorSet::green()),
];

/// A word without its plural's "s".
fn singular(word: &'static str) -> &'static str {
    if seeded_subtype(word).is_some() { return word }
    word.strip_suffix('s').filter(|w| ["permanent", "token"].contains(w)
        || TYPES.iter().any(|(ty, _)| ty == w) || seeded_subtype(w).is_some()).unwrap_or(word)
}

impl Words {
    fn read(says: &'static str) -> Self {
        let mut text = says;
        let mut this_too = false;
        for this in ["this creature and ", " and this artifact"] {
            if let Some(rest) = text.strip_prefix(this).or(text.strip_suffix(this)) { (text, this_too) = (rest, true); }
        }
        let another = text.contains("another ") || text.contains(" other ");
        let (number, rest) = text.split_once(' ').unwrap();
        let count = ["zero", "a", "two", "three", "four", "five", "six", "seven", "eight"].iter()
            .position(|n| *n == number).or(["an", "another"].contains(&number).then_some(1))
            .unwrap_or_else(|| panic!("how many is \"{says}\"?"));
        let (rest, named) = rest.split_once(" named ").map_or((rest, None), |(a, b)| (a, Some(b)));
        let (rest, with) = rest.split_once(" with ").map_or((rest, None), |(a, b)| (a, Some(b)));
        let mut any: Vec<Vec<&str>> = rest.split(" and/or ").flat_map(|r| r.split(" or ")).map(|one| {
            one.split(' ').filter(|w| !["a", "an", "another", "other"].contains(w)).map(singular).collect()
        }).collect();
        // "a red or white creature" is a red creature or a white creature.
        let last = any.last().unwrap().clone();
        let noun = last.last().unwrap();
        if last.len() > 1 && *noun == "creature" {
            for one in &mut any { if !TYPES.iter().any(|(ty, _)| one.contains(ty)) { one.push(noun); } }
        }
        Words { count, another, this_too, any, with, named }
    }

    /// Would a player who reads these words let `t` pay?
    fn fits(&self, t: &Thing) -> bool {
        let says = |word: &str| {
            if let Some((_, ty)) = TYPES.iter().find(|(ty, _)| *ty == word) { return t.types & ty != 0 }
            if let Some((_, color)) = COLORS.iter().find(|(color, _)| *color == word) { return t.colors.0 & color.0 != 0 }
            if let Some(not) = word.strip_prefix("non-") { return !t.subtypes.contains(&not) }
            match word {
                "permanent" => true,
                "nonland" => t.types & TypeLine::LAND == 0,
                "noncreature" => t.types & TypeLine::CREATURE == 0,
                "colorless" => t.colors.is_colorless(),
                "token" => t.token,
                "nontoken" => !t.token,
                "snow" => t.supertypes & SupertypeSet::SNOW != 0,
                "suspected" => t.suspected,
                "modified" => t.counter.is_some(),
                _ => {
                    assert!(seeded_subtype(word).is_some(), "what is \"{word}\"?");
                    t.subtypes.contains(&word)
                }
            }
        };
        self.any.iter().any(|one| one.iter().all(|w| says(w)))
            && self.named.is_none_or(|n| t.name == n)
            && match self.with {
                None => true,
                Some("defender") => t.defender,
                Some("a trap counter on it") => t.counter == Some("trap"),
                Some(other) => panic!("what is \"with {other}\"?"),
            }
    }

    /// Permanents that tell these words from others.
    fn table(&self) -> Vec<Thing> {
        let (creature, artifact, land) = (TypeLine::CREATURE, TypeLine::ARTIFACT, TypeLine::LAND);
        let of = |types: u16| Thing { types, name: "Plain Thing", ..Default::default() };
        let mut all: Vec<Thing> = [creature, artifact, land, TypeLine::ENCHANTMENT, TypeLine::PLANESWALKER,
            TypeLine::BATTLE, artifact | creature, land | creature, TypeLine::ENCHANTMENT | creature, artifact | land]
            .map(of).to_vec();
        for (_, colors) in COLORS {
            all.extend([creature, artifact, TypeLine::ENCHANTMENT].map(|t| Thing { colors, ..of(t) }));
        }
        for name in self.any.iter().flatten().map(|w| w.strip_prefix("non-").unwrap_or(w)).chain(["Shapeshifter"]) {
            let Some(id) = seeded_subtype(name) else { continue };
            let with = subtype_card_types(id);
            let kinds = if with & creature != 0 { vec![creature, TypeLine::KINDRED | artifact] }
                else { vec![with, with | creature] };
            // The creature types of "Eldrazi Scion" together and apart.
            all.extend(kinds.iter().map(|k| Thing { subtypes: vec![name], ..of(*k) }));
            let both = self.any.iter().find(|one| one.contains(&name)).cloned().unwrap_or(vec![name]);
            let both: Vec<_> = both.into_iter().filter(|w| seeded_subtype(w).is_some()).collect();
            all.push(Thing { subtypes: both, ..of(kinds[0]) });
        }
        if let Some(name) = self.named { all.extend([creature, artifact].map(|t| Thing { name, ..of(t) })); }
        all.extend([
            Thing { supertypes: SupertypeSet::SNOW, ..of(land) },
            Thing { defender: true, ..of(creature) },
            Thing { suspected: true, ..of(creature) },
            Thing { counter: Some("trap"), ..of(land) },
            Thing { counter: Some("trap"), ..of(creature) },
        ]);
        let tokens: Vec<_> = all.iter().cloned().map(|t| Thing { token: true, ..t }).collect();
        all.extend(tokens);
        all
    }
}

fn put(s: &mut GameState, t: &Thing, r: &CardRegistry) -> ObjectId {
    let id = s.allocate_object_id();
    let mut subtypes = SubtypeSet::default();
    for name in &t.subtypes { subtypes.insert(seeded_subtype(name).unwrap()); }
    let creature = t.types & TypeLine::CREATURE != 0;
    let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, Characteristics {
        name: r.interner().lookup(t.name).unwrap_or_default(),
        types: TypeLine(t.types), colors: t.colors, subtypes, supertypes: SupertypeSet(t.supertypes),
        power: creature.then_some(PtValue::Fixed(2)), toughness: creature.then_some(PtValue::Fixed(2)),
        keywords: if t.defender { vec![KeywordAbility::Defender] } else { vec![] },
        ..Default::default()
    });
    o.is_token = t.token;
    o.status.suspected = t.suspected;
    if let Some(name) = t.counter { o.add_counters(CounterKind::Named(r.interner().lookup(name).unwrap()), 1); }
    s.objects.insert(o);
    id
}

/// What is wrong with `cost` for a source whose text says to sacrifice `says`.
fn wrong(r: &CardRegistry, card: &str, cost: &ActivationCost, says: &'static str) -> Vec<String> {
    let words = Words::read(says);
    let mut found = Vec::new();
    if cost.sacrifice != words.this_too { found.push(format!("sacrifices itself: {}", cost.sacrifice)); }
    let Some(filter) = &cost.sacrifice_other else {
        found.push("nothing chosen is sacrificed".into());
        return found;
    };
    let count = cost.sacrifice_other_count.max(1) as usize;
    if count != words.count { found.push(format!("{count} are sacrificed")); }
    if filter.exclude_source != words.another { found.push(format!("another: {}", filter.exclude_source)); }
    let mut s = GameState::new(2, 0);
    let source = add(&mut s, r, card, Zone::Battlefield);
    for t in words.table() {
        let id = put(&mut s, &t, r);
        let takes = filter.matches_with_source(s.objects.get(id).unwrap(), &s, source, 0);
        if takes != words.fits(&t) { found.push(format!("takes {}: {t:?}", if takes { "a" } else { "no" })); }
    }
    found.truncate(4);
    found
}

#[test]
fn every_chosen_sacrifice_is_charged_as_printed() {
    let r = registry();
    let mut bad = Vec::new();
    let mut read = 0;
    for (card, place, says) in rows() {
        let def = r.get(r.card_id_by_name(card).unwrap_or_else(|| panic!("unregistered: {card}"))).unwrap();
        let Some(ability) = def.activated_abilities.get(place) else {
            bad.push(format!("{card}/{place} \"{says}\": no such ability"));
            continue;
        };
        read += 1;
        let found = wrong(r, card, &ability.cost, says);
        if !found.is_empty() { bad.push(format!("{card}/{place} \"{says}\": {}", found.join("; "))); }
    }
    assert!(bad.is_empty(), "{} of {} costs are wrong:\n{}", bad.len(), read, bad.join("\n"));
}

/// A card added after the list was made is read from its own ability text.
#[test]
fn a_card_not_in_the_list_charges_what_its_ability_says() {
    let r = registry();
    let listed: BTreeSet<_> = rows().map(|(card, place, _)| (card, place)).collect();
    let mut bad = Vec::new();
    for (_, def) in r.iter() {
        let card = r.interner().resolve(def.name).unwrap();
        for (place, a) in def.activated_abilities.iter().enumerate() {
            let Some((cost, _)) = a.text.split_once(':') else { continue };
            let Some((_, says)) = cost.split_once("acrifice ") else { continue };
            let says = says.split(", ").next().unwrap();
            let chosen = ["a ", "an ", "another ", "two ", "three ", "four ", "five ", "six ", "X ", "any ", "up to "]
                .iter().any(|n| says.starts_with(n));
            if chosen && !listed.contains(&(card, place)) { bad.push(format!("{card}/{place}: {cost}")); }
        }
    }
    assert!(bad.is_empty(), "add to sacrifice_costs.tsv:\n{}", bad.join("\n"));
}

// --- played ----------------------------------------------------------------

/// Player 0's main phase: mana of every kind, a library for each player, and
/// a 6/6 for the opponent.
fn table() -> GameState {
    let r = registry();
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..8 {
            let id = add(&mut s, r, "Runeclaw Bear", Zone::Library(p));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    let id = put(&mut s, &Thing { types: TypeLine::CREATURE, ..Default::default() }, r);
    let big = s.objects.get_mut(id).unwrap();
    big.controller = 1;
    big.owner = 1;
    big.characteristics.toughness = Some(PtValue::Fixed(6));
    for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green, ManaColor::Colorless] {
        s.player_mut(0).mana_pool.add_mana(c, 3, NULL_OBJECT_ID);
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let owner = match zone { Zone::Library(p) | Zone::Graveyard(p) | Zone::Hand(p) => p, _ => 0 };
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, r.get(card).unwrap().initial_characteristics().clone()));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn put_all(s: &mut GameState, names: &[&str]) -> Vec<ObjectId> {
    names.iter().map(|n| add(s, registry(), n, Zone::Battlefield)).collect()
}

/// The ways to pay for ability `place` of `source`: what is sacrificed, and
/// the first activation that does it.
fn ways(s: &GameState, source: ObjectId, place: usize) -> Vec<(BTreeSet<ObjectId>, Action)> {
    let mut found: Vec<(BTreeSet<ObjectId>, Action)> = Vec::new();
    for a in legal_actions(s, registry()) {
        let Action::ActivateAbility { source: of, ability_index, additional_costs, .. } = &a else { continue };
        if (*of, *ability_index) != (source, place) { continue }
        let paid: BTreeSet<_> = additional_costs.iter()
            .filter_map(|c| match c { AdditionalCostPayment::Sacrifice(id) => Some(*id), _ => None }).collect();
        if found.iter().all(|(p, _)| *p != paid) { found.push((paid, a)); }
    }
    found
}

/// The place of the ability in the list that sacrifices `says`.
fn place(card: &str, says: &str) -> usize {
    rows().find(|(c, _, w)| *c == card && *w == says).unwrap_or_else(|| panic!("{card} has no \"{says}\"")).1
}

/// Do `a`, then pass until the stack is empty.
fn resolve(s: GameState, a: Action) -> GameState {
    let r = registry();
    let mut s = step(s, a, r).0;
    for _ in 0..40 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s }
        let legal = legal_actions(&s, r);
        let a = legal.iter().find(|a| a.is_pass()).unwrap_or(&legal[0]).clone();
        s = step(s, a, r).0;
    }
    panic!("the ability never resolved")
}

/// Activate the ability of `source` by sacrificing `paid`, and resolve it.
/// With a target to choose, the opponent.
fn pay(s: &GameState, source: ObjectId, place: usize, paid: &[ObjectId]) -> GameState {
    pay_at(s, source, place, paid, None)
}

/// [`pay`], targeting `at`.
fn pay_at(s: &GameState, source: ObjectId, place: usize, paid: &[ObjectId], at: Option<ObjectId>) -> GameState {
    let r = registry();
    let paid: BTreeSet<_> = paid.iter().copied().collect();
    let ways: Vec<_> = legal_actions(s, r).into_iter().filter(|a| {
        let Action::ActivateAbility { source: of, ability_index, additional_costs, .. } = a else { return false };
        (*of, *ability_index) == (source, place) && additional_costs.iter()
            .filter_map(|c| match c { AdditionalCostPayment::Sacrifice(id) => Some(*id), _ => None })
            .collect::<BTreeSet<_>>() == paid
    }).collect();
    let aimed = |a: &&Action| matches!(a, Action::ActivateAbility { targets, .. } if match (&targets.targets[..], at) {
        ([TargetChoice::Player(1) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))], None) => true,
        ([TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))], Some(at)) => *id == at,
        _ => false,
    });
    let a = ways.iter().find(aimed).or(ways.first().filter(|_| at.is_none())).expect("it can be paid with those").clone();
    resolve(s.clone(), a)
}

fn there(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) }

/// What may pay, for one card of each shape. The first of `beside` is numbered
/// 1; 0 is the card itself.
#[test]
fn each_shape_is_offered_exactly_what_it_names() {
    let r = registry();
    let shapes: &[(&str, &str, &[&str], &[&[usize]])] = &[
        ("Viscera Seer", "a creature", &["Grizzly Bears", "Forest"], &[&[0], &[1]]),
        ("Warren Soultrader", "another creature", &["Grizzly Bears", "Forest"], &[&[1]]),
        ("Dockside Chef", "an artifact or creature", &["Sol Ring", "Forest", "Ornithopter"], &[&[0], &[1], &[3]]),
        ("Hashep Oasis", "a Desert", &["Desert", "Forest"], &[&[0], &[1]]),
        ("Facevaulter", "a Goblin", &["Goblin Piker", "Grizzly Bears"], &[&[0], &[1]]),
        ("Orc General", "another Orc or Goblin", &["Goblin Piker", "Grizzly Bears", "Orcish Artillery"], &[&[1], &[3]]),
        ("Keldon Arsonist", "two lands", &["Forest", "Swamp", "Desert", "Sol Ring"], &[&[1, 2], &[1, 3], &[2, 3]]),
        ("Priest of Forgotten Gods", "two other creatures", &["Grizzly Bears", "Goblin Piker", "Forest"], &[&[1, 2]]),
        ("Hardened Tactician", "a token", &["Grizzly Bears", "Sol Ring", "(Treasure)"], &[&[3]]),
        ("Freyalise Supplicant", "a red or white creature", &["Goblin Piker", "Savannah Lions", "Grizzly Bears"], &[&[1], &[2]]),
        ("Soldevi Adnate", "a black or artifact creature", &["Ornithopter", "Grizzly Bears", "Sol Ring"], &[&[0], &[1]]),
        ("Magmaw", "a nonland permanent", &["Sol Ring", "Forest", "Glorious Anthem"], &[&[0], &[1], &[3]]),
        ("Spark Reaper", "a creature or planeswalker", &["Sol Ring", "Grizzly Bears"], &[&[0], &[2]]),
        ("Skullport Merchant", "another creature or a Treasure", &["Sol Ring", "Grizzly Bears", "(Treasure)"], &[&[2], &[3]]),
        ("Magus of the Order", "this creature and another green creature", &["Grizzly Bears", "Goblin Piker"], &[&[0, 1]]),
        ("Sandstone Deadfall", "two lands and this artifact", &["Forest", "Swamp", "Sol Ring"], &[&[0, 1, 2]]),
        ("Shadowborn Apostle", "six creatures named Shadowborn Apostle", &["Shadowborn Apostle", "Shadowborn Apostle",
            "Shadowborn Apostle", "Shadowborn Apostle", "Shadowborn Apostle", "Grizzly Bears"], &[&[0, 1, 2, 3, 4, 5]]),
        ("Deathless Behemoth", "two Eldrazi Scions", &["Grizzly Bears", "Deathless Behemoth"], &[]),
    ];
    let mut bad = Vec::new();
    for (card, says, beside, expected) in shapes {
        let zone = if *card == "Deathless Behemoth" { Zone::Graveyard(0) } else { Zone::Battlefield };
        let mut s = table();
        let mut ids = vec![add(&mut s, r, card, zone)];
        for name in *beside {
            if *name == "(Treasure)" {
                let before: Vec<_> = s.objects.iter().map(|o| o.id).collect();
                Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Treasure, count: 1 }.execute(&mut s);
                ids.push(s.objects.iter().map(|o| o.id).find(|id| !before.contains(id)).unwrap());
            } else {
                ids.push(add(&mut s, r, name, Zone::Battlefield));
            }
        }
        let offered: BTreeSet<Vec<usize>> = ways(&s, ids[0], place(card, says)).into_iter()
            .map(|(paid, _)| ids.iter().enumerate().filter(|(_, id)| paid.contains(id)).map(|(i, _)| i).collect()).collect();
        let expected: BTreeSet<Vec<usize>> = expected.iter().map(|e| e.to_vec()).collect();
        if offered != expected { bad.push(format!("{card} \"{says}\": offered {offered:?}, not {expected:?}")); }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// What was chosen leaves, what was not stays, and the ability resolves.
#[test]
fn the_chosen_permanent_is_the_one_that_goes() {
    let r = registry();
    let mut s = table();
    let ids = put_all(&mut s, &["Warren Soultrader", "Grizzly Bears", "Goblin Piker"]);
    let life = s.player(0).life;
    let after = pay(&s, ids[0], 0, &[ids[2]]);
    assert_eq!(ids.iter().map(|id| there(&after, *id)).collect::<Vec<_>>(), [true, true, false]);
    assert_eq!(after.player(0).life, life - 1);
    assert_eq!(script::count_matching(&after, &script::subtype_filter(r, "Treasure"), 0), 1);

    // Two lands, and the target land goes as well.
    let mut s = table();
    let ids = put_all(&mut s, &["Keldon Arsonist", "Forest", "Swamp"]);
    let theirs = add(&mut s, r, "Forest", Zone::Battlefield);
    s.objects.get_mut(theirs).unwrap().controller = 1;
    let after = pay_at(&s, ids[0], 0, &ids[1..], Some(theirs));
    assert!(there(&after, ids[0]) && !there(&after, ids[1]) && !there(&after, ids[2]) && !there(&after, theirs));

    // The Magus and the other creature are both gone, and a creature arrives.
    let mut s = table();
    let ids = put_all(&mut s, &["Magus of the Order", "Grizzly Bears"]);
    let after = pay(&s, ids[0], 0, &ids);
    assert!(!there(&after, ids[0]) && !there(&after, ids[1]));
    assert_eq!(script::count_matching(&after, &arcana_core::targets::ObjectFilter::creature()
        .controlled_by(arcana_core::targets::ControllerConstraint::You), 0), 1);
}

/// The sacrificed creature's power, toughness and mana value are its own, with
/// a counter and a pump as they stood, and not the source's or the target's.
#[test]
fn an_amount_is_read_from_the_sacrificed_permanent() {
    // A 3/3 Hill Giant with a +1/+1 counter and +3/+0: half of seven is three.
    let mut s = table();
    let ids = put_all(&mut s, &["Freyalise Supplicant", "Hill Giant", "Goblin Piker"]);
    s.objects.get_mut(ids[1]).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    s.add_continuous_effect(ContinuousEffect::pump(ids[1], ids[1], 3, 0, Duration::EndOfTurn));
    let life = s.player(1).life;
    assert_eq!(pay(&s, ids[0], 0, &[ids[1]]).player(1).life, life - 3);
    assert_eq!(pay(&s, ids[0], 0, &[ids[2]]).player(1).life, life - 1, "Goblin Piker is a 2/1");

    // The same Giant's toughness is four. Paid with itself, the 1/1 reads one.
    let mut s = table();
    let ids = put_all(&mut s, &["Disciple of Griselbrand", "Hill Giant"]);
    s.objects.get_mut(ids[1]).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    let life = s.player(0).life;
    assert_eq!(pay(&s, ids[0], 0, &[ids[1]]).player(0).life, life + 4);
    assert_eq!(pay(&s, ids[0], 0, &[ids[0]]).player(0).life, life + 1);

    // Glorious Anthem costs {1}{W}{W}.
    let mut s = table();
    let ids = put_all(&mut s, &["Faith Healer", "Glorious Anthem"]);
    let life = s.player(0).life;
    assert_eq!(pay(&s, ids[0], 0, &[ids[1]]).player(0).life, life + 3);

    // A mana ability reads it as well: Scathe Zombies costs {2}{B}.
    let mut s = table();
    let ids = put_all(&mut s, &["Soldevi Adnate", "Scathe Zombies"]);
    let mana = s.player(0).mana_pool.total();
    let after = pay(&s, ids[0], 0, &[ids[1]]);
    assert_eq!(after.player(0).mana_pool.total(), mana + 3);
}

/// What an ability did, from just before it was activated until it resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Did {
    life: i32,
    theirs: i32,
    /// Cards in hand.
    cards: i32,
    /// +1/+1 counters on the source, and its power and toughness with them.
    counters: i32,
    pt: (i32, i32),
    /// Mana, of a mana ability.
    mana: i32,
    tokens: i32,
}

/// What an effect makes the creature that is sacrificed.
#[derive(Clone, Copy, Debug)]
enum Made { Plain, A(&'static str), Type(u16), Color(ColorSet), Legendary, Suspected }

/// Air Elemental, {3}{U}{U}, is a 6/7 this turn. What it is worth to each card
/// is its power, its toughness or its mana value, 6, 7 or 5, as printed.
#[test]
fn every_effect_reads_the_permanent_that_paid() {
    use Made::*;
    let r = registry();
    let (creature, artifact) = (Did::default(), Type(TypeLine::ARTIFACT));
    let cases: &[(&str, &str, Made, Did)] = &[
        // Its power.
        ("Airdrop Condor", "a Goblin creature", A("Goblin"), Did { theirs: -6, ..creature }),
        ("Bloodshot Cyclops", "a creature", Plain, Did { theirs: -6, ..creature }),
        ("Barrage Tyrant", "another colorless creature", Color(ColorSet::colorless()), Did { theirs: -6, ..creature }),
        ("Freyalise Supplicant", "a red or white creature", Color(ColorSet::red()), Did { theirs: -3, ..creature }),
        ("Vish Kal, Blood Arbiter", "a creature", Plain, Did { counters: 6, pt: (6, 6), ..creature }),
        ("Blood-Chin Fanatic", "another Warrior creature", A("Warrior"), Did { theirs: -6, life: 6, ..creature }),
        ("Jarad, Golgari Lich Lord", "another creature", Plain, Did { theirs: -6, ..creature }),
        ("Shadowheart, Dark Justiciar", "another creature", Plain, Did { cards: 6, ..creature }),
        ("Tom, Bert, and William", "another creature", Plain, Did { cards: 5, ..creature }),
        ("Wick, the Whorled Mind", "a Snail", A("Snail"), Did { theirs: -6, cards: 6, ..creature }),
        ("Atogatog", "an Atog creature", A("Atog"), Did { pt: (6, 6), ..creature }),
        ("Dina, Soul Steeper", "another creature", Plain, Did { pt: (6, 0), ..creature }),
        ("Furgul, Quag Nurturer", "a creature", Plain, Did { mana: 6, ..creature }),
        ("Ghoulcaller Gisa", "another creature", Plain, Did { tokens: 6, ..creature }),
        // Its toughness.
        ("Ayli, Eternal Pilgrim", "another creature", Plain, Did { life: 7, ..creature }),
        ("Miren, the Moaning Well", "a creature", Plain, Did { life: 7, ..creature }),
        ("Disciple of Griselbrand", "a creature", Plain, Did { life: 7, ..creature }),
        ("Bushmeat Poacher", "another creature", Plain, Did { life: 7, cards: 1, ..creature }),
        ("Scourge of Skola Vale", "another creature", Plain, Did { counters: 7, pt: (7, 7), ..creature }),
        ("Korozda Guildmage", "a nontoken creature", Plain, Did { tokens: 7, ..creature }),
        // Its mana value.
        ("Imskir Iron-Eater", "an artifact", artifact, Did { theirs: -5, ..creature }),
        ("Faith Healer", "an enchantment", Type(TypeLine::ENCHANTMENT), Did { life: 5, ..creature }),
        ("Ayara, Widow of the Realm", "another creature or artifact", Plain, Did { theirs: -5, life: 5, ..creature }),
        ("Demon of Fate's Design", "another enchantment", Type(TypeLine::ENCHANTMENT), Did { pt: (5, 0), ..creature }),
        ("Soldevi Adnate", "a black or artifact creature", artifact, Did { mana: 5, ..creature }),
        ("Illuminor Szeras", "another creature", Plain, Did { mana: 5, ..creature }),
        ("Priest of Yawgmoth", "an artifact", artifact, Did { mana: 5, ..creature }),
        ("Red Priest of Yawgmoth", "an artifact", artifact, Did { mana: 5, ..creature }),
        ("Slobad, Iron Goblin", "an artifact", artifact, Did { mana: 5, ..creature }),
        // What it was.
        ("Shilgengar, Sire of Famine", "another creature", Plain, Did { tokens: 1, ..creature }),
        ("Shilgengar, Sire of Famine", "another creature", A("Angel"), Did { tokens: 7, ..creature }),
        ("Thallid Omnivore", "another creature", Plain, Did { pt: (2, 2), ..creature }),
        ("Thallid Omnivore", "another creature", A("Saproling"), Did { pt: (2, 2), life: 2, ..creature }),
        ("Falkenrath Aristocrat", "a creature", Plain, creature),
        ("Falkenrath Aristocrat", "a creature", A("Human"), Did { counters: 1, pt: (1, 1), ..creature }),
        ("Boneyard Desecrator", "another creature", Plain, Did { counters: 1, pt: (1, 1), ..creature }),
        ("Boneyard Desecrator", "another creature", A("Pirate"), Did { counters: 1, pt: (1, 1), tokens: 1, ..creature }),
        ("Gríma Wormtongue", "another creature", Plain, Did { theirs: -1, ..creature }),
        ("Gríma Wormtongue", "another creature", Legendary, Did { theirs: -1, tokens: 1, ..creature }),
        ("Agency Coroner", "another creature", Plain, Did { cards: 1, ..creature }),
        ("Agency Coroner", "another creature", Suspected, Did { cards: 2, ..creature }),
    ];
    let mut bad = Vec::new();
    for (card, says, made, expected) in cases {
        let mut s = table();
        let ids = put_all(&mut s, &[card, "Air Elemental"]);
        let (source, paid) = (ids[0], ids[1]);
        // Scourge of Skola Vale is a 0/0 that enters with two +1/+1 counters.
        if s.computed_toughness(source) == Some(0) {
            s.objects.get_mut(source).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
        }
        s.add_continuous_effect(ContinuousEffect::pump(paid, paid, 2, 3, Duration::EndOfTurn));
        match *made {
            Plain => {}
            A(name) => {
                let mut subtypes = SubtypeSet::default();
                subtypes.insert(seeded_subtype(name).unwrap());
                s.add_continuous_effect(ContinuousEffect::add_subtypes(paid, paid, subtypes, Duration::EndOfTurn));
            }
            Type(ty) => { s.add_continuous_effect(ContinuousEffect::add_type(paid, paid, TypeLine(ty), Duration::EndOfTurn)); }
            Color(c) => { s.add_continuous_effect(ContinuousEffect::set_color(paid, paid, c, Duration::EndOfTurn)); }
            Legendary => s.objects.get_mut(paid).unwrap().characteristics.supertypes = SupertypeSet(SupertypeSet::LEGENDARY),
            Suspected => s.objects.get_mut(paid).unwrap().status.suspected = true,
        }
        let at = place(card, says);
        let makes_mana = r.get(r.card_id_by_name(card).unwrap()).unwrap().activated_abilities[at].is_mana_ability;
        let read = |s: &GameState| {
            let pt = (s.computed_power(source).unwrap_or(0), s.computed_toughness(source).unwrap_or(0));
            [s.player(0).life, s.player(1).life, s.objects.count_in_zone(Zone::Hand(0)) as i32,
                s.objects.get(source).map_or(0, |o| o.count_counters(CounterKind::PlusOnePlusOne)) as i32, pt.0, pt.1,
                if makes_mana { s.player(0).mana_pool.total() as i32 } else { 0 },
                s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count() as i32]
        };
        let before = read(&s);
        if ways(&s, source, at).iter().all(|(w, _)| *w != BTreeSet::from([paid])) {
            bad.push(format!("{card}: the Elemental can't pay for \"{says}\""));
            continue;
        }
        let after = read(&pay(&s, source, at, &[paid]));
        let [life, theirs, cards, counters, power, toughness, mana, tokens] = std::array::from_fn(|i| after[i] - before[i]);
        let did = Did { life, theirs, cards, counters, pt: (power, toughness), mana, tokens };
        if did != *expected { bad.push(format!("{card}, {made:?}: {did:?}\n    not {expected:?}")); }
    }
    assert!(bad.is_empty(), "{} of {}:\n{}", bad.len(), cases.len(), bad.join("\n"));
}

/// "+X/+X, where X is the sacrificed creature's power": a power below zero
/// makes X zero (CR 107.1b), and the creature that gets it doesn't shrink.
#[test]
fn a_power_below_zero_counts_as_zero() {
    for (card, says) in [("Atogatog", "an Atog creature"), ("Dina, Soul Steeper", "another creature")] {
        let mut s = table();
        let ids = put_all(&mut s, &[card, "Grizzly Bears"]);
        let (source, paid) = (ids[0], ids[1]);
        let mut atog = SubtypeSet::default();
        atog.insert(seeded_subtype("Atog").unwrap());
        s.add_continuous_effect(ContinuousEffect::add_subtypes(paid, paid, atog, Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::pump(paid, paid, -5, 0, Duration::EndOfTurn));
        assert_eq!(s.computed_power(paid), Some(-3));
        let size = |s: &GameState| (s.computed_power(source), s.computed_toughness(source));
        let after = pay(&s, source, place(card, says), &[paid]);
        assert!(after.objects.get(paid).is_none(), "{card}: the Bears paid");
        assert_eq!(size(&after), size(&s), "{card}");
    }
}

/// "A creature card with mana value equal to 1 plus the sacrificed creature's
/// mana value", and "each creature with the same mana value".
#[test]
fn a_mana_value_finds_its_match() {
    let r = registry();
    // Five and one is six, the Wurmcoil Engine's; two and one is not.
    for (card, says) in [("Prime Speaker Vannifar", "another creature"), ("Oswald Fiddlebender", "an artifact"),
        ("Repurposing Bay", "another artifact")] {
        for (paid, found) in [("Air Elemental", true), ("Goblin Piker", false)] {
            let mut s = table();
            let ids = put_all(&mut s, &[card, paid]);
            s.add_continuous_effect(ContinuousEffect::add_type(ids[1], ids[1], TypeLine::ARTIFACT.into(), Duration::EndOfTurn));
            let wurm = add(&mut s, r, "Wurmcoil Engine", Zone::Library(0));
            s.player_mut(0).library_top_to_bottom.push(wurm);
            let after = pay(&s, ids[0], place(card, says), &[ids[1]]);
            let wurm = r.card_id_by_name("Wurmcoil Engine").unwrap();
            assert_eq!(after.objects.iter().any(|o| o.card_id == wurm && o.zone.is_battlefield()), found, "{card}, {paid}");
        }
    }
    // Sanguine Praetor and the other Elemental, both players'.
    let mut s = table();
    let ids = put_all(&mut s, &["Sanguine Praetor", "Air Elemental", "Air Elemental", "Goblin Piker"]);
    let after = pay(&s, ids[0], 0, &[ids[1]]);
    assert_eq!(ids.iter().map(|id| there(&after, *id)).collect::<Vec<_>>(), [true, false, false, true]);
}

/// "If the sacrificed creature was a Human", "was red": asked of that creature
/// as it was, with a type or a color an effect gave it.
#[test]
fn a_condition_is_asked_of_the_sacrificed_permanent() {
    let counters = |s: &GameState, id| s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne);
    let mut s = table();
    let ids = put_all(&mut s, &["Falkenrath Torturer", "Elite Vanguard", "Grizzly Bears"]);
    assert_eq!(counters(&pay(&s, ids[0], 0, &[ids[1]]), ids[0]), 1, "a Human Soldier");
    assert_eq!(counters(&pay(&s, ids[0], 0, &[ids[2]]), ids[0]), 0, "a Bear");
    let mut human = SubtypeSet::default();
    human.insert(seeded_subtype("Human").unwrap());
    s.add_continuous_effect(ContinuousEffect::add_subtypes(ids[2], ids[2], human, Duration::EndOfTurn));
    assert_eq!(counters(&pay(&s, ids[0], 0, &[ids[2]]), ids[0]), 1, "a Bear that is a Human this turn");

    let mut s = table();
    let ids = put_all(&mut s, &["Lyzolda, the Blood Witch", "Goblin Piker", "Scathe Zombies", "Grizzly Bears"]);
    let hand = |s: &GameState| s.objects.count_in_zone(Zone::Hand(0));
    let (life, cards) = (s.player(1).life, hand(&s));
    let did = |paid: ObjectId| {
        let after = pay(&s, ids[0], 0, &[paid]);
        (life - after.player(1).life, hand(&after) - cards)
    };
    assert_eq!([did(ids[1]), did(ids[2]), did(ids[3])], [(2, 0), (0, 1), (0, 0)], "red, black, green");
    assert_eq!(did(ids[0]), (2, 1), "Lyzolda is both");
}

/// Costs that turn on something other than the characteristics.
#[test]
fn a_counter_or_a_designation_decides_what_can_pay() {
    let r = registry();
    let mut s = table();
    let ids = put_all(&mut s, &["Trap Digger", "Forest", "Swamp"]);
    let at = place("Trap Digger", "a land with a trap counter on it");
    assert!(ways(&s, ids[0], at).is_empty());
    s.objects.get_mut(ids[2]).unwrap().add_counters(CounterKind::Named(r.interner().lookup("trap").unwrap()), 1);
    // It targets an attacking creature, so the cost is asked directly.
    let cost = &r.get(r.card_id_by_name("Trap Digger").unwrap()).unwrap().activated_abilities[at].cost;
    let takes = |id| cost.sacrifice_other.as_ref().unwrap().matches_with_source(s.objects.get(id).unwrap(), &s, ids[0], 0);
    assert_eq!((takes(ids[1]), takes(ids[2])), (false, true));

    let mut s = table();
    let ids = put_all(&mut s, &["Rune-Brand Juggler", "Grizzly Bears", "Goblin Piker"]);
    assert!(ways(&s, ids[0], 0).is_empty());
    s.objects.get_mut(ids[2]).unwrap().status.suspected = true;
    let paid: Vec<_> = ways(&s, ids[0], 0).into_iter().map(|w| w.0).collect();
    assert_eq!(paid, [BTreeSet::from([ids[2]])]);
}

/// Two abilities whose effect was left out along with the cost.
#[test]
fn a_paid_ability_does_what_it_says() {
    let names = |s: &GameState, zone| {
        let mut n: Vec<_> = s.objects_in_zone(zone)
            .map(|o| registry().interner().resolve(o.characteristics.name).unwrap()).collect();
        n.sort_unstable();
        n
    };
    let mut s = table();
    let ids = put_all(&mut s, &["Drowned Rusalka", "Grizzly Bears"]);
    add(&mut s, registry(), "Forest", Zone::Hand(0));
    let s = pay(&s, ids[0], 0, &[ids[1]]);
    assert_eq!(names(&s, Zone::Graveyard(0)), ["Forest", "Grizzly Bears"]);
    assert_eq!(names(&s, Zone::Hand(0)), ["Runeclaw Bear"]);

    let mut s = table();
    let ids = put_all(&mut s, &["Krark-Clan Ogre", "Ornithopter", "Grizzly Bears"]);
    let theirs = s.objects.iter().find(|o| o.controller == 1 && o.zone.is_battlefield()).unwrap().id;
    assert!(!s.cant_block(theirs));
    let s = pay_at(&s, ids[0], 0, &[ids[1]], Some(theirs));
    assert!(s.cant_block(theirs) && !s.cant_block(ids[2]));
}

/// Necrosavant is in the graveyard, during its owner's upkeep.
#[test]
fn a_cost_paid_from_the_graveyard_takes_a_permanent() {
    let r = registry();
    let mut s = table();
    let savant = add(&mut s, r, "Necrosavant", Zone::Graveyard(0));
    let bear = add(&mut s, r, "Grizzly Bears", Zone::Battlefield);
    assert!(ways(&s, savant, 0).is_empty(), "not in the main phase");
    s.turn.phase = Phase::Beginning;
    s.turn.step = Step::Upkeep;
    let after = pay(&s, savant, 0, &[bear]);
    assert!(!there(&after, bear));
    let card = r.card_id_by_name("Necrosavant").unwrap();
    assert!(after.objects.iter().any(|o| o.card_id == card && o.zone.is_battlefield()), "it came back");
}

/// An Aura gives the ability to the creature it is on, whose controller pays.
#[test]
fn a_granted_cost_is_charged_as_printed() {
    let r = registry();
    for (aura, says, beside, expected) in [
        ("Lunarch Mantle", "a permanent", ["Forest", "Goblin Piker", "Sol Ring"], 5),
        ("Fallen Ideal", "a creature", ["Forest", "Goblin Piker", "Sol Ring"], 2),
        ("Consecrated by Blood", "two other creatures", ["Goblin Piker", "Ornithopter", "Sol Ring"], 1),
    ] {
        let mut s = table();
        let host = add(&mut s, r, "Grizzly Bears", Zone::Battlefield);
        put_all(&mut s, &beside);
        let card = add(&mut s, r, aura, Zone::Hand(0));
        let cast = legal_actions(&s, r).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.iter().any(|t| matches!(t,
                TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) if *id == host))));
        let s = resolve(s, cast.unwrap_or_else(|| panic!("{aura} can be cast on the Bear")));
        let paid: BTreeSet<_> = legal_actions(&s, r).into_iter().filter_map(|a| match a {
            Action::ActivateAbility { source, additional_costs, .. } if source == host =>
                Some(additional_costs.iter().filter_map(|c| match c {
                    AdditionalCostPayment::Sacrifice(id) => Some(*id), _ => None }).collect::<BTreeSet<_>>()),
            _ => None,
        }).filter(|paid| !paid.is_empty()).collect();
        assert_eq!(paid.len(), expected, "{aura}, \"{says}\": {paid:?}");
        assert_eq!(paid.iter().any(|p| p.contains(&host)), !says.contains("other"), "{aura}: with its own host");
    }
}

/// Bloodfire Infusion's creature sacrifices itself, and its power as it was is
/// dealt to each creature that is left.
#[test]
fn an_aura_deals_the_power_its_creature_had() {
    let r = registry();
    for (pump, dies) in [(3, false), (4, true)] {
        let mut s = table();
        let theirs = s.objects.iter().find(|o| o.controller == 1 && o.zone.is_battlefield()).unwrap().id;
        let host = add(&mut s, r, "Grizzly Bears", Zone::Battlefield);
        let aura = add(&mut s, r, "Bloodfire Infusion", Zone::Hand(0));
        let cast = legal_actions(&s, r).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == aura));
        let mut s = resolve(s, cast.expect("the Aura can be cast"));
        s.add_continuous_effect(ContinuousEffect::pump(host, host, pump, 0, Duration::EndOfTurn));
        let a = legal_actions(&s, r).into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == host)).expect("it has the ability");
        let s = resolve(s, a);
        assert_eq!((there(&s, host), there(&s, theirs)), (false, !dies), "{} damage to a 2/6", 2 + pump);
    }
}

/// A cost the engine cannot charge is left out, not offered for less.
#[test]
fn a_cost_that_cannot_be_charged_is_not_offered() {
    let r = registry();
    for card in ["Sphinx's Herald", "Behemoth's Herald", "Demon's Herald", "Dragon's Herald", "Angel's Herald",
        "Viscerid Drone", "Baba Lysaga, Night Witch", "Emrakul's Evangel", "Sidisi, Regent of the Mire", "Scrap Welder"]
        .iter().chain(&NO_EFFECT) {
        let def = r.get(r.card_id_by_name(card).unwrap_or_else(|| panic!("unregistered: {card}"))).unwrap();
        assert!(def.activated_abilities.is_empty(), "{card}");
    }
}
