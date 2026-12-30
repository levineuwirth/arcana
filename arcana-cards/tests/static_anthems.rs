// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Other Elves you control get +1/+1", "creatures you control have trample":
//! printed statics that change a group.
//!
//! `static_anthems.tsv` has a row for each such sentence: the card, the
//! sentence as printed, and the creature types it names (several with `|`
//! between them, none if it names none). What the sentence means is read here
//! from its words, not from the card's file: who is left out by "other",
//! whose permanents it reaches, whether it asks for a creature, the color,
//! the counter, and what it gives. So a card fails if its filter says less or
//! more than the card does.
//!
//! Each card goes on a board where both players have a creature that fits
//! every sentence of the card and is no more, one that is also everything the
//! sentence does not rule out, and for each word of the sentence one that
//! fails it by that word alone. Every permanent there must have the power,
//! toughness and keywords the sentences give it, and nothing more: when the
//! card enters, for a token that comes later, with a second copy, under the
//! other player, without its abilities, and when it has left.
//!
//! The tests after the table play the abilities of these cards that were
//! repaired with the sentence.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SmallString, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("static_anthems.tsv");

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn sym(word: &str) -> SmallString {
    reg().interner().lookup(word).unwrap_or_else(|| panic!("no card names {word}"))
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// The main phase of `me`. Each player has three cards to draw.
fn game(me: PlayerId) -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    s
}

fn battlefield(s: &GameState) -> Vec<ObjectId> {
    s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect()
}

/// `name` enters the battlefield under `player`, by the engine's own route.
fn enter(s: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let before = battlefield(s);
    let card = put(s, player, Zone::Graveyard(player), name);
    Effect::ReturnFromGraveyardToBattlefield { target: card }.execute(s);
    let new: Vec<ObjectId> = battlefield(s).into_iter().filter(|id| !before.contains(id)).collect();
    assert_eq!(new.len(), 1, "{name} entered");
    new[0]
}

// ---------------------------------------------------------------------------
// The sentences
// ---------------------------------------------------------------------------

const COLORS: [(&str, u8); 5] = [
    ("white", 0), ("blue", 1), ("black", 2), ("red", 3), ("green", 4),
];

fn color(i: u8) -> ColorSet {
    [ColorSet::white(), ColorSet::blue(), ColorSet::black(), ColorSet::red(), ColorSet::green()][i as usize]
}

fn keyword(word: &str) -> KeywordAbility {
    match word {
        "deathtouch" => KeywordAbility::Deathtouch,
        "double-strike" => KeywordAbility::DoubleStrike,
        "first-strike" => KeywordAbility::FirstStrike,
        "flying" => KeywordAbility::Flying,
        "haste" => KeywordAbility::Haste,
        "hexproof" => KeywordAbility::Hexproof,
        "indestructible" => KeywordAbility::Indestructible,
        "menace" => KeywordAbility::Menace,
        "trample" => KeywordAbility::Trample,
        "vigilance" => KeywordAbility::Vigilance,
        other => panic!("no such keyword here: {other}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Whose { Yours, Theirs, Anyones }

#[derive(Clone, Debug)]
struct Sentence {
    card: &'static str,
    other: bool,
    whose: Whose,
    creature: bool,
    artifact: bool,
    flying: bool,
    multicolored: bool,
    token: Option<bool>,
    color: Option<ColorSet>,
    not_color: Option<ColorSet>,
    counter: Option<CounterKind>,
    types: Vec<&'static str>,
    pt: (i32, i32),
    gives: Vec<KeywordAbility>,
}

/// Read a row. A word that means nothing here is a panic: the sentence asks
/// for something the test would not check.
fn read(row: &'static str) -> Sentence {
    let mut cells = row.split('\t');
    let (card, text) = (cells.next().unwrap(), cells.next().unwrap());
    let types: Vec<&str> = cells.next().map(|t| t.split('|').collect()).unwrap_or_default();
    let mut r = Sentence {
        card, types, other: false, whose: Whose::Anyones, creature: false, artifact: false,
        flying: false, multicolored: false, token: None, color: None, not_color: None, counter: None, pt: (0, 0), gives: Vec::new(),
    };
    let text = text.strip_suffix('.').unwrap_or_else(|| panic!("{card}: a sentence"));
    let (group, gives) = [" get ", " gets ", " has ", " have "].iter()
        .filter_map(|verb| text.split_once(verb)).min_by_key(|(group, _)| group.len())
        .unwrap_or_else(|| panic!("{card}: no verb in {text}"));
    let mut group = group.to_lowercase();
    let mut said = |phrase: &str| {
        let found = group.contains(phrase);
        if found { group = group.replacen(phrase, " ", 1); }
        found
    };
    if said("your opponents control") { r.whose = Whose::Theirs; }
    if said("you control") { r.whose = Whose::Yours; }
    if said("with a +1/+1 counter on it") { r.counter = Some(CounterKind::PlusOnePlusOne); }
    if said("with oil counters on them") { r.counter = Some(CounterKind::Named(sym("oil"))); }
    r.flying = said("with flying");
    r.multicolored = said("multicolored");
    if said("nontoken") { r.token = Some(false); }
    if said("tokens") { r.token = Some(true); }
    r.artifact = said("artifact");
    r.creature = said("creatures") || said("creature");
    r.other = said("other");
    for (word, i) in COLORS {
        if said(&format!("non{word}")) { r.not_color = Some(color(i)); }
        if said(word) { r.color = Some(color(i)); }
    }
    let named = |word: &str| r.types.iter().any(|t| {
        let t = t.to_lowercase();
        word == t || word == t.clone() + "s" || (word == "mice" && t == "mouse")
            || t.strip_suffix('y').is_some_and(|stem| word == stem.to_string() + "ies")
            || t.strip_suffix('f').is_some_and(|stem| word == stem.to_string() + "ves")
    });
    for word in group.split([' ', ',']).filter(|w| !w.is_empty()) {
        assert!(matches!(word, "each" | "and") || named(word), "{card}: what is {word:?} in {text:?}");
    }
    let gives = gives.replace(" strike", "-strike");
    for word in gives.split([' ', ',']).filter(|w| !w.is_empty()) {
        match word.split_once('/') {
            Some((p, t)) => r.pt = (p.parse().expect("power"), t.parse().expect("toughness")),
            None if matches!(word, "and" | "have") => {}
            None => r.gives.push(keyword(word)),
        }
    }
    r
}

fn sentences() -> Vec<Vec<Sentence>> {
    let mut cards: Vec<Vec<Sentence>> = Vec::new();
    for row in LIST.lines() {
        let r = read(row);
        match cards.last_mut() {
            Some(last) if last[0].card == r.card => last.push(r),
            _ => cards.push(vec![r]),
        }
    }
    cards
}

/// Does the sentence, on `source`, reach `id`? Asked of what `id` is without
/// any effect, which is all there is on these boards.
fn reaches(r: &Sentence, s: &GameState, id: ObjectId, source: ObjectId) -> bool {
    let (o, src) = (s.objects.get(id).unwrap(), s.objects.get(source).unwrap());
    let c = &o.characteristics;
    (!r.other || id != source)
        && match r.whose {
            Whose::Yours => o.controller == src.controller,
            Whose::Theirs => o.controller != src.controller,
            Whose::Anyones => true,
        }
        && (!r.creature || c.types.is_creature())
        && (!r.artifact || c.types.0 & TypeLine::ARTIFACT != 0)
        && (!r.flying || c.keywords.contains(&KeywordAbility::Flying))
        && (!r.multicolored || c.colors.0.count_ones() > 1)
        && r.token.is_none_or(|token| o.is_token == token)
        && r.color.is_none_or(|x| c.colors.0 & x.0 == x.0)
        && r.not_color.is_none_or(|x| c.colors.0 & x.0 == 0)
        && r.counter.is_none_or(|k| o.count_counters(k) > 0)
        && (r.types.is_empty() || r.types.iter().any(|t| c.subtypes.contains(sym(t))))
}

type Look = (Option<(i32, i32)>, Vec<String>);

/// Power and toughness, if it is a creature, and keywords, each once.
fn look(s: &GameState, id: ObjectId) -> Look {
    let c = s.compute_characteristics(id).expect("on the battlefield");
    let pt = c.types.is_creature().then(|| (s.computed_power(id).unwrap(), s.computed_toughness(id).unwrap()));
    (pt, words(&c.keywords))
}

fn words(keywords: &[KeywordAbility]) -> Vec<String> {
    let mut words: Vec<String> = keywords.iter().map(|k| format!("{k:?}")).collect();
    words.sort();
    words.dedup();
    words
}

/// What `id` is by its own card and counters, and what the sentences on
/// `sources` add.
fn wanted(card: &[Sentence], s: &GameState, id: ObjectId, sources: &[ObjectId]) -> Look {
    let o = s.objects.get(id).unwrap();
    let fixed = |v: &Option<PtValue>| match v { Some(PtValue::Fixed(n)) => *n, _ => 0 };
    let counters = o.count_counters(CounterKind::PlusOnePlusOne) as i32;
    let (mut p, mut t) = (fixed(&o.characteristics.power) + counters, fixed(&o.characteristics.toughness) + counters);
    let mut keywords = o.characteristics.keywords.clone();
    for &source in sources {
        for r in card.iter().filter(|r| reaches(r, s, id, source)) {
            p += r.pt.0;
            t += r.pt.1;
            keywords.extend(r.gives.iter().cloned());
        }
    }
    (o.characteristics.types.is_creature().then_some((p, t)), words(&keywords))
}

// ---------------------------------------------------------------------------
// The board
// ---------------------------------------------------------------------------

/// A 4/4 to put on the board.
#[derive(Clone, Debug)]
struct Probe {
    types: TypeLine,
    subtype: &'static str,
    colors: ColorSet,
    flying: bool,
    counter: Option<CounterKind>,
}

/// Ones that the sentence reaches: for each creature type it names one that is
/// nothing more, and last one that is everything the sentence does not rule
/// out, so that a card asking for more than it prints is seen.
fn fitting(r: &Sentence) -> Vec<Probe> {
    let named = if r.types.is_empty() { vec!["Bear"] } else { r.types.clone() };
    let mut out: Vec<Probe> = named.into_iter().map(|subtype| Probe {
        types: TypeLine(TypeLine::CREATURE | if r.artifact { TypeLine::ARTIFACT } else { 0 }),
        subtype,
        colors: r.color.unwrap_or(ColorSet::colorless()),
        flying: r.flying,
        counter: r.counter,
    }).collect();
    if r.multicolored {
        let pairs = (0..5).flat_map(|i| (0..i).map(move |j| color(i) | color(j)));
        out = pairs.map(|colors| Probe { colors, ..out[0].clone() }).collect();
    }
    let allowed = (0..5).map(color).filter(|c| r.not_color.is_none_or(|no| no.0 & c.0 == 0));
    out.push(Probe {
        types: TypeLine(TypeLine::CREATURE | TypeLine::ARTIFACT),
        colors: allowed.fold(ColorSet::colorless(), |all, c| all | c),
        flying: true,
        ..out[0].clone()
    });
    out
}

/// Ones that fail the sentence by a single word, whoever controls them (for
/// a creature type, each other one in the list), and the same permanent when
/// it is no creature.
fn failing(r: &Sentence) -> Vec<Probe> {
    let fit = fitting(r).remove(0);
    let mut out = Vec::new();
    if !r.types.is_empty() {
        let named = LIST.lines().filter_map(|row| row.split('\t').nth(2)).flat_map(|types| types.split('|'));
        let mut others: Vec<&'static str> = named.chain(["Ape"]).filter(|t| !r.types.contains(t)).collect();
        others.sort();
        others.dedup();
        out.extend(others.into_iter().map(|subtype| Probe { subtype, ..fit.clone() }));
    }
    if r.multicolored {
        out.extend((0..5).map(|i| Probe { colors: color(i), ..fit.clone() }));
        out.push(Probe { colors: ColorSet::colorless(), ..fit.clone() });
    }
    if r.artifact { out.push(Probe { types: TypeLine::CREATURE.into(), ..fit.clone() }); }
    if r.flying { out.push(Probe { flying: false, ..fit.clone() }); }
    if r.color.is_some() {
        out.push(Probe { colors: ColorSet::colorless(), ..fit.clone() });
        out.push(Probe { colors: ColorSet::blue(), ..fit.clone() });
    }
    if let Some(no) = r.not_color {
        out.push(Probe { colors: no, ..fit.clone() });
        out.push(Probe { colors: no | ColorSet::white(), ..fit.clone() });
    }
    if r.counter.is_some() {
        out.push(Probe { counter: None, ..fit.clone() });
        out.push(Probe { counter: Some(CounterKind::Charge), ..fit.clone() });
    }
    out.push(Probe { types: TypeLine::ARTIFACT.into(), ..fit });
    out
}

fn place(s: &mut GameState, player: PlayerId, probe: &Probe) -> ObjectId {
    let id = put(s, player, Zone::Battlefield, "Grizzly Bears");
    let o = s.objects.get_mut(id).unwrap();
    let c = &mut o.characteristics;
    c.types = probe.types;
    c.subtypes = SubtypeSet::default();
    c.subtypes.0.insert(sym(probe.subtype));
    c.colors = probe.colors;
    c.keywords = if probe.flying { vec![KeywordAbility::Flying] } else { Vec::new() };
    let four = probe.types.is_creature().then_some(PtValue::Fixed(4));
    (c.power, c.toughness) = (four.clone(), four);
    if let Some(kind) = probe.counter {
        Effect::AddCounters { target: id, kind, count: 1 }.execute(s);
    }
    id
}

/// The same creature as a token, made by the engine.
fn token(s: &mut GameState, player: PlayerId, probe: &Probe) -> ObjectId {
    let before = battlefield(s);
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(sym(probe.subtype));
    Effect::CreateToken {
        controller: player,
        token: TokenDefinition {
            name: sym(probe.subtype),
            colors: probe.colors,
            types: probe.types,
            subtypes,
            power: Some(PtValue::Fixed(4)),
            toughness: Some(PtValue::Fixed(4)),
            keywords: if probe.flying { vec![KeywordAbility::Flying] } else { Vec::new() },
            abilities: vec![],
        },
    }.execute(s);
    let id = battlefield(s).into_iter().find(|id| !before.contains(id)).expect("a token");
    assert!(s.objects.get(id).unwrap().is_token);
    if let Some(kind) = probe.counter {
        Effect::AddCounters { target: id, kind, count: 1 }.execute(s);
    }
    id
}

#[test]
fn the_list_is_whole() {
    let cards = sentences();
    assert_eq!((LIST.lines().count(), cards.len()), (86, 81));
    let mut names: Vec<&str> = cards.iter().map(|c| c[0].card).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), cards.len(), "the rows of a card stand together");
    for r in cards.iter().flatten() {
        assert!(r.pt != (0, 0) || !r.gives.is_empty(), "{}: {r:?} gives nothing", r.card);
    }
}

#[test]
fn a_group_gets_what_the_sentence_says_while_the_card_is_there() {
    let (mut wrong, mut still) = (Vec::new(), Vec::new());
    for card in sentences() {
        let name = card[0].card;
        for me in 0..2 {
            let mut check = |s: &GameState, sources: &[ObjectId], when: &str| {
                for id in battlefield(s) {
                    let (got, want) = (look(s, id), wanted(&card, s, id, sources));
                    if got != want {
                        let o = s.objects.get(id).unwrap();
                        let what = if sources.contains(&id) { "the card itself".into() } else {
                            format!("{:?} of player {}", card.iter().map(|r| sources.iter()
                                .any(|src| reaches(r, s, id, *src))).collect::<Vec<_>>(), o.controller)
                        };
                        wrong.push(format!("{name}, seat {me}, {when}: {what} is {got:?}, printed {want:?}"));
                    }
                }
            };
            let mut s = game(me);
            for r in &card {
                for probe in fitting(r).iter().chain(&failing(r)) {
                    for player in 0..2 { place(&mut s, player, probe); }
                }
            }
            check(&s, &[], "before it enters");

            let source = enter(&mut s, me, name);
            check(&s, &[source], "with the card there");
            for r in &card {
                for player in 0..2 {
                    for probe in fitting(r).iter().chain(&failing(r)) { token(&mut s, player, probe); }
                }
            }
            check(&s, &[source], "with tokens that came later");
            // The board says something of each sentence: it reaches somebody
            // else, and not everybody.
            for r in &card {
                let others = battlefield(&s).into_iter().filter(|id| *id != source);
                let (yes, no): (Vec<_>, Vec<_>) = others.partition(|id| reaches(r, &s, *id, source));
                assert!(!yes.is_empty() && !no.is_empty(), "{name}: the board tests nothing");
            }

            let second = enter(&mut s, me, name);
            check(&s, &[source, second], "with a second copy");
            Effect::ExilePermanent { target: second }.execute(&mut s);
            check(&s, &[source], "without the second copy");

            Effect::ChangeControl { target: source, new_controller: 1 - me }.execute(&mut s);
            check(&s, &[source], "under the other player");
            Effect::ChangeControl { target: source, new_controller: me }.execute(&mut s);

            let mut mute = s.clone();
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::lose_all_abilities(source, source, Duration::EndOfTurn),
            }.execute(&mut mute);
            for id in battlefield(&mute).into_iter().filter(|id| *id != source) {
                if look(&mute, id) != wanted(&card, &mute, id, &[]) {
                    still.push(format!("{name}, seat {me}: without its abilities it still gives them"));
                }
            }

            Effect::ExilePermanent { target: source }.execute(&mut s);
            check(&s, &[], "after it left");
        }
    }
    wrong.extend(still);
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

// ---------------------------------------------------------------------------
// Repaired with the sentence
// ---------------------------------------------------------------------------

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Players pass until the stack is empty or somebody is asked something.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..20 {
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

fn answer(s: GameState, yes: bool) -> GameState {
    act(s, "yes or no", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes))
}

/// The active player casts `name` with one mana of `color`, and what triggers
/// on it is aimed at `at`. Everything resolves, up to a question.
fn cast_at(mut s: GameState, name: &str, color: ManaColor, at: ObjectId) -> GameState {
    let me = s.turn.active_player;
    let spell = put(&mut s, me, Zone::Hand(me), name);
    s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
    s = act(s, name, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
    if s.pending_choice.is_some() || legal_actions(&s, reg()).iter().all(|a| !a.is_pass()) {
        s = act(s, "a target for the trigger", |a| format!("{a:?}").contains(&format!("{:?}", TargetChoice::Object(at))));
    }
    resolve(s)
}

#[test]
fn deathbringer_liege_taps_and_destroys_if_its_controller_likes() {
    let tapped = |s: &GameState, id| s.objects.get(id).unwrap().is_tapped();
    let start = || {
        let mut s = game(0);
        enter(&mut s, 0, "Deathbringer Liege");
        let theirs = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        (s, theirs)
    };
    // White: "you may tap target creature".
    for yes in [true, false] {
        let (s, theirs) = start();
        let s = resolve(answer(cast_at(s, "Savannah Lions", ManaColor::White, theirs), yes));
        assert_eq!(tapped(&s, theirs), yes);
    }
    // Black: "you may destroy target creature if it's tapped". It can be aimed
    // at an untapped one, and nothing is asked if that is still untapped.
    for (tap, yes) in [(true, true), (true, false), (false, false)] {
        let (mut s, theirs) = start();
        if tap { Effect::Tap { target: theirs }.execute(&mut s); }
        s = cast_at(s, "Carnophage", ManaColor::Black, theirs);
        assert_eq!(s.pending_choice.is_some(), tap, "asked only of a tapped creature");
        if tap { s = resolve(answer(s, yes)); }
        assert_eq!(battlefield(&s).contains(&theirs), !yes, "tapped {tap}, answer {yes}");
    }
}

#[test]
fn creakwood_liege_makes_a_worm_if_its_controller_likes() {
    for yes in [true, false] {
        let mut s = game(1);
        enter(&mut s, 0, "Creakwood Liege");
        for _ in 0..40 {
            if s.pending_choice.is_some() { break; }
            // Nobody has anything to attack or block with, or to discard.
            let pass = legal_actions(&s, reg()).iter().any(|a| a.is_pass());
            s = if pass { act(s, "a pass", |a| a.is_pass()) } else { act(s, "anything", |_| true) };
        }
        assert_eq!((s.turn.active_player, s.turn.step), (0, Step::Upkeep));
        let s = resolve(answer(s, yes));
        let worms: Vec<_> = battlefield(&s).into_iter()
            .filter(|id| s.objects.get(*id).unwrap().characteristics.name == sym("Worm"))
            .map(|id| look(&s, id).0.unwrap()).collect();
        // It is black and it is green.
        assert_eq!(worms, if yes { vec![(3, 3)] } else { vec![] });
    }
}

/// `source` uses its only activated ability, aimed at `at`.
fn activate(s: GameState, source: ObjectId, at: &[TargetChoice]) -> GameState {
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source: source_id, targets, .. }
        if *source_id == source && targets.targets == at)))
}

#[test]
fn faerie_noble_pumps_the_others_only() {
    let mut s = game(0);
    let noble = enter(&mut s, 0, "Faerie Noble");
    let faerie = Probe {
        types: TypeLine::CREATURE.into(), subtype: "Faerie", colors: ColorSet::blue(), flying: false, counter: None,
    };
    let (mine, theirs) = (place(&mut s, 0, &faerie), place(&mut s, 1, &faerie));
    s.objects.get_mut(noble).unwrap().status.summoning_sick = false;
    let s = activate(s, noble, &[]);
    assert_eq!([noble, mine, theirs].map(|id| look(&s, id).0.unwrap()), [(1, 2), (5, 5), (4, 4)]);
}

#[test]
fn captivating_vampire_makes_what_it_takes_a_vampire() {
    let mut s = game(0);
    let lord = enter(&mut s, 0, "Captivating Vampire");
    let vampire = Probe {
        types: TypeLine::CREATURE.into(), subtype: "Vampire", colors: ColorSet::black(), flying: false, counter: None,
    };
    for _ in 0..4 { place(&mut s, 0, &vampire); }
    let bears = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let mut s = activate(s, lord, &[TargetChoice::Object(bears)]);
    assert_eq!(s.objects.get(bears).unwrap().controller, 0);
    let types = s.compute_characteristics(bears).unwrap().subtypes;
    assert!(types.contains(sym("Vampire")) && types.contains(sym("Bear")), "in addition to its other types");
    assert_eq!(look(&s, bears).0, Some((3, 3)), "it is one of the other Vampires");
    // Neither ends with the lord.
    Effect::ExilePermanent { target: lord }.execute(&mut s);
    assert_eq!(s.objects.get(bears).unwrap().controller, 0);
    assert!(s.has_subtype_now(bears, sym("Vampire")));
    assert_eq!(look(&s, bears).0, Some((2, 2)));
}

/// A creature of `subtype` with nothing else to say.
fn plain(subtype: &'static str) -> Probe {
    Probe { types: TypeLine::CREATURE.into(), subtype, colors: ColorSet::colorless(), flying: false, counter: None }
}

/// `attackers` of player 0 attack player 1, who does not block, and combat
/// goes on until somebody is asked something or it is over.
fn attack(mut s: GameState, attackers: &[ObjectId]) -> GameState {
    let mut declared = false;
    for _ in 0..60 {
        if s.pending_choice.is_some() || s.turn.phase == Phase::PostCombatMain { return s; }
        let legal = legal_actions(&s, reg());
        s = if legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) && !declared {
            declared = true;
            let attackers = attackers.iter().map(|&attacker| AttackerDeclaration {
                attacker, defending: DefendingEntity::Player(1),
            }).collect();
            step(s, Action::DeclareAttackers { attackers }, reg()).0
        } else if legal.iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) {
            step(s, Action::DeclareBlockers { blockers: vec![] }, reg()).0
        } else {
            act(s, "a pass", |a| a.is_pass())
        };
    }
    panic!("combat never ended");
}

#[test]
fn seshiro_draws_if_its_controller_likes() {
    for yes in [true, false] {
        let mut s = game(0);
        enter(&mut s, 0, "Seshiro the Anointed");
        let snake = place(&mut s, 0, &plain("Snake"));
        let hand = |s: &GameState| s.objects.objects_in_zone(Zone::Hand(0)).count();
        let s = attack(s, &[snake]);
        assert!(s.pending_choice.is_some(), "asked");
        let before = hand(&s);
        let s = resolve(answer(s, yes));
        assert_eq!(hand(&s) - before, yes as usize);
    }
}

#[test]
fn ogre_slumlord_makes_a_rat_if_its_controller_likes() {
    for yes in [true, false] {
        let mut s = game(0);
        enter(&mut s, 0, "Ogre Slumlord");
        let bears = place(&mut s, 1, &plain("Bear"));
        Effect::DestroyPermanent { target: bears }.execute(&mut s);
        let s = resolve(act(s, "a pass", |a| a.is_pass()));
        let s = resolve(answer(s, yes));
        let rats: Vec<_> = battlefield(&s).into_iter()
            .filter(|id| s.objects.get(*id).unwrap().is_token).map(|id| look(&s, id)).collect();
        assert_eq!(rats, if yes { vec![(Some((1, 1)), vec!["Deathtouch".to_string()])] } else { vec![] });
    }
}

#[test]
fn dropkick_bomber_costs_the_goblin_as_it_deals_damage() {
    let mut s = game(0);
    let bomber = enter(&mut s, 0, "Dropkick Bomber");
    let (goblin, other) = (place(&mut s, 0, &plain("Goblin")), place(&mut s, 0, &plain("Goblin")));
    s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::Red, NULL_OBJECT_ID));
    let s = activate(s, bomber, &[TargetChoice::Object(goblin)]);
    assert_eq!(look(&s, goblin), (Some((5, 5)), vec!["Flying".to_string()]));
    let s = attack(s, &[goblin, other]);
    assert_eq!(s.player(1).life, 10);
    let left = battlefield(&s);
    assert_eq!((s.turn.phase, left.contains(&goblin), left.contains(&other)), (Phase::PostCombatMain, false, true),
        "gone before the end step");
}

#[test]
fn shadowfax_compares_with_the_power_it_has() {
    // A 6/6 may come with it only once Shadowfax has more than 4 power.
    for (more, offered) in [(0, false), (2, false), (3, true)] {
        let mut s = game(0);
        let horse = enter(&mut s, 0, "Shadowfax, Lord of Horses");
        let big = put(&mut s, 0, Zone::Hand(0), "Craw Wurm");
        Effect::Pump { target: horse, power: more, toughness: 0, duration: Duration::EndOfTurn, keywords: vec![] }
            .execute(&mut s);
        let s = attack(s, &[horse]);
        let there = s.pending_choice.is_some()
            && legal_actions(&s, reg()).iter().any(|a| format!("{a:?}").contains(&format!("{big:?}")));
        assert_eq!(there, offered, "Shadowfax with {} power", 4 + more);
    }
}

#[test]
fn multicolored_is_asked_of_the_colors_a_creature_has_now() {
    let mut s = game(0);
    enter(&mut s, 0, "Maze Behemoth");
    let bear = place(&mut s, 0, &plain("Bear"));
    let paint = |s: &mut GameState, colors| Effect::InstallContinuousEffect {
        effect: ContinuousEffect::set_color(bear, bear, colors, Duration::EndOfTurn),
    }.execute(s);
    paint(&mut s, ColorSet::red() | ColorSet::green());
    assert_eq!(look(&s, bear).1, ["Trample"]);
    paint(&mut s, ColorSet::red());
    assert!(look(&s, bear).1.is_empty());
}
