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
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SmallString, SubtypeSet, SupertypeSet, TypeLine,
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
        "exalted" => KeywordAbility::Exalted,
        "lifelink" => KeywordAbility::Lifelink,
        "prowess" => KeywordAbility::Prowess,
        "ward-{2}" => KeywordAbility::Ward(ManaCost::parse("{2}").unwrap()),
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
    legendary: bool,
    flying: bool,
    multicolored: bool,
    token: Option<bool>,
    color: Option<ColorSet>,
    not_color: Option<ColorSet>,
    counter: Option<CounterKind>,
    types: Vec<&'static str>,
    pt: (i32, i32),
    gives: Vec<KeywordAbility>,
    /// "Lose flying". That they "can't have or gain" it is not asked here: the
    /// engine can't say it, and the cards have a GAP note for it.
    takes: Vec<KeywordAbility>,
}

/// Read a row. A word that means nothing here is a panic: the sentence asks
/// for something the test would not check.
fn read(row: &'static str) -> Sentence {
    let mut cells = row.split('\t');
    let (card, text) = (cells.next().unwrap(), cells.next().unwrap());
    let types: Vec<&str> = cells.next().map(|t| t.split('|').collect()).unwrap_or_default();
    let mut r = Sentence {
        card, types, other: false, whose: Whose::Anyones, creature: false, artifact: false,
        legendary: false, flying: false, multicolored: false, token: None, color: None, not_color: None,
        counter: None, pt: (0, 0), gives: Vec::new(), takes: Vec::new(),
    };
    let text = text.strip_suffix('.').unwrap_or_else(|| panic!("{card}: a sentence"));
    let (text, lose) = match text.split_once(" lose ") {
        None => (text.to_string(), false),
        Some((group, what)) => {
            let (word, never) = what.split_once(" and can't have or gain ").expect("lose it for good");
            assert_eq!(word, never);
            (format!("{group} have {word}"), true)
        }
    };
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
    r.legendary = said("legendary");
    r.artifact = said("artifacts") || said("artifact");
    r.creature = said("creatures") || said("creature");
    r.other = said("other");
    for (word, i) in COLORS {
        if said(&format!("non{word}")) { r.not_color = Some(color(i)); }
        if said(word) { r.color = Some(color(i)); }
    }
    let named = |word: &str| r.types.iter().any(|t| {
        let t = t.to_lowercase();
        word == t || word == t.clone() + "s" || (word == "mice" && t == "mouse")
            || t.strip_suffix("us").is_some_and(|stem| word == stem.to_string() + "i")
            || t.strip_suffix('y').is_some_and(|stem| word == stem.to_string() + "ies")
            || t.strip_suffix('f').is_some_and(|stem| word == stem.to_string() + "ves")
    });
    for word in group.split([' ', ',']).filter(|w| !w.is_empty()) {
        assert!(matches!(word, "each" | "and") || named(word), "{card}: what is {word:?} in {text:?}");
    }
    let gives = gives.replace(" strike", "-strike").replace("ward ", "ward-");
    for word in gives.split([' ', ',']).filter(|w| !w.is_empty()) {
        match word.split_once('/') {
            Some((p, t)) => r.pt = (p.parse().expect("power"), t.parse().expect("toughness")),
            None if matches!(word, "and" | "have") => {}
            None => r.gives.push(keyword(word)),
        }
    }
    if lose { r.takes = std::mem::take(&mut r.gives); }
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
        && (!r.legendary || o.characteristics.supertypes.0 & SupertypeSet::LEGENDARY != 0)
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
    if o.characteristics.power == Some(PtValue::Star) {
        // Bronze Guardian, the one `*` in the list: the artifacts its
        // controller has.
        p = s.objects.objects_in_zone(Zone::Battlefield).filter(|other| other.controller == o.controller
            && other.characteristics.types.0 & TypeLine::ARTIFACT != 0).count() as i32;
    }
    let mut keywords = o.characteristics.keywords.clone();
    for &source in sources {
        for r in card.iter().filter(|r| reaches(r, s, id, source)) {
            p += r.pt.0;
            t += r.pt.1;
            keywords.extend(r.gives.iter().cloned());
            keywords.retain(|k| !r.takes.contains(k));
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
    legendary: bool,
    has: Vec<KeywordAbility>,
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
        legendary: r.legendary,
        has: if r.flying { vec![KeywordAbility::Flying] } else { r.takes.clone() },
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
        legendary: true,
        has: [KeywordAbility::Flying].into_iter().chain(r.takes.clone()).collect(),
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
    if r.flying { out.push(Probe { has: vec![], ..fit.clone() }); }
    if r.legendary { out.push(Probe { legendary: false, ..fit.clone() }); }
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
    c.supertypes = SupertypeSet(if probe.legendary { SupertypeSet::LEGENDARY } else { 0 });
    c.keywords = probe.has.clone();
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
            keywords: probe.has.clone(),
            abilities: vec![],
        },
    }.execute(s);
    let id = battlefield(s).into_iter().find(|id| !before.contains(id)).expect("a token");
    let o = s.objects.get_mut(id).unwrap();
    assert!(o.is_token);
    // `TokenDefinition` has no supertypes.
    if probe.legendary { o.characteristics.supertypes = SupertypeSet(SupertypeSet::LEGENDARY); }
    if let Some(kind) = probe.counter {
        Effect::AddCounters { target: id, kind, count: 1 }.execute(s);
    }
    id
}

#[test]
fn the_list_is_whole() {
    let cards = sentences();
    assert_eq!((LIST.lines().count(), cards.len()), (105, 96));
    let mut names: Vec<&str> = cards.iter().map(|c| c[0].card).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), cards.len(), "the rows of a card stand together");
    for r in cards.iter().flatten() {
        assert!(r.pt != (0, 0) || !r.gives.is_empty() || !r.takes.is_empty(), "{}: {r:?} gives nothing", r.card);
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
        types: TypeLine::CREATURE.into(), subtype: "Faerie", colors: ColorSet::blue(), legendary: false, has: vec![], counter: None,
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
        types: TypeLine::CREATURE.into(), subtype: "Vampire", colors: ColorSet::black(), legendary: false, has: vec![], counter: None,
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
    Probe { types: TypeLine::CREATURE.into(), subtype, colors: ColorSet::colorless(), legendary: false, has: vec![], counter: None }
}

/// `attackers` of player 0 attack player 1, who does not block, and combat
/// goes on until somebody is asked something or it is over.
fn attack(s: GameState, attackers: &[ObjectId]) -> GameState { attack_watching(s, attackers, |_| {}) }

fn attack_watching(mut s: GameState, attackers: &[ObjectId], mut look: impl FnMut(&GameState)) -> GameState {
    let mut declared = false;
    for _ in 0..60 {
        look(&s);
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

/// Life, and cards in hand.
fn life(s: &GameState, player: PlayerId) -> i32 { s.player(player).life }
fn hand(s: &GameState, player: PlayerId) -> usize { s.objects.count_in_zone(Zone::Hand(player)) }
fn tokens(s: &GameState) -> Vec<ObjectId> {
    battlefield(s).into_iter().filter(|id| s.objects.get(*id).unwrap().is_token).collect()
}

/// Player 0, with mana for it, casts `name` from the hand (`half`: the words
/// that tell this way to cast it from the card's others).
fn cast(mut s: GameState, name: &str, half: &str) -> GameState {
    let spell = put(&mut s, 0, Zone::Hand(0), name);
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        for _ in 0..4 { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
    act(s, name, |a| {
        let text = format!("{a:?}");
        text.starts_with("Cast") && text.contains(&format!("object_id: {spell:?}")) && text.contains(half)
    })
}

#[test]
fn windbrisk_raptor_gives_lifelink_to_your_attackers_only() {
    let mut s = game(0);
    enter(&mut s, 0, "Windbrisk Raptor");
    let (attacker, home) = (place(&mut s, 0, &plain("Bear")), place(&mut s, 0, &plain("Bear")));
    let theirs = place(&mut s, 1, &plain("Bear"));
    let gains = |s: &GameState, id| !look(s, id).1.is_empty();
    assert!(!gains(&s, attacker), "it does not attack yet");
    let mut in_combat = false;
    let s = attack_watching(s, &[attacker], |s| if s.combat.as_ref().is_some_and(|c| c.attackers.iter().any(|a| a.object_id == attacker)) {
        in_combat = true;
        assert!(gains(s, attacker) && !gains(s, home) && !gains(s, theirs));
    });
    assert!(in_combat);
    assert_eq!((life(&s, 0), life(&s, 1)), (24, 16));
    assert!(!gains(&s, attacker), "combat is over");
}

#[test]
fn terror_of_kruin_pass_gives_menace_on_its_back_only() {
    let mut s = game(0);
    let outlaw = enter(&mut s, 0, "Kruin Outlaw");
    let (wolf, bear) = (place(&mut s, 0, &plain("Werewolf")), place(&mut s, 0, &plain("Bear")));
    let theirs = place(&mut s, 1, &plain("Werewolf"));
    let menace = |s: &GameState| [outlaw, wolf, bear, theirs].map(|id| look(s, id).1.contains(&"Menace".to_string()));
    assert_eq!(menace(&s), [false; 4]);
    Effect::Transform { target: outlaw }.execute(&mut s);
    assert_eq!(look(&s, outlaw).0, Some((3, 3)));
    assert_eq!(menace(&s), [true, true, false, false]);
    let later = place(&mut s, 0, &plain("Werewolf"));
    assert_eq!(look(&s, later).1, ["Menace"]);
    let mut gone = s.clone();
    Effect::ExilePermanent { target: outlaw }.execute(&mut gone);
    assert!(look(&gone, wolf).1.is_empty());
    Effect::Transform { target: outlaw }.execute(&mut s);
    assert_eq!(menace(&s), [false; 4]);
}

#[test]
fn odd_acorn_gang_draws_once_for_squirrels_that_hit_together() {
    // Two in the regular damage step; a third with first strike hits before.
    for (first_strike, cards) in [(false, 1), (true, 2)] {
        let mut s = game(0);
        enter(&mut s, 0, "The Odd Acorn Gang");
        let mut team: Vec<ObjectId> = (0..2).map(|_| place(&mut s, 0, &plain("Squirrel"))).collect();
        team.push(place(&mut s, 0, &plain("Bear")));
        if first_strike {
            team.push(place(&mut s, 0, &Probe { has: vec![KeywordAbility::FirstStrike], ..plain("Squirrel") }));
        }
        let before = hand(&s, 0);
        let s = attack(s, &team);
        assert_eq!(life(&s, 1), 20 - 4 * team.len() as i32);
        assert_eq!(hand(&s, 0) - before, cards, "first strike: {first_strike}");
    }
}

#[test]
fn coronation_of_the_wilds_makes_a_legendary_noble_that_taps_for_any_color() {
    let mut s = game(0);
    let keeper = enter(&mut s, 0, "Keeper of the Crown");
    let bear = place(&mut s, 0, &plain("Bear"));
    let before = hand(&s, 0);
    let mut s = resolve(cast(s, "Keeper of the Crown", &format!("{:?}", TargetChoice::Object(bear))));
    assert_eq!(hand(&s, 0) - before, 1, "draw a card");
    let c = s.compute_characteristics(bear).unwrap();
    assert!(c.supertypes.0 & SupertypeSet::LEGENDARY != 0);
    assert!(c.subtypes.contains(sym("Noble")) && c.subtypes.contains(sym("Bear")));
    assert_eq!(look(&s, bear), (Some((5, 5)), vec!["Indestructible".to_string()]), "a legend for the Keeper");
    // It lasts past the turn and the Keeper.
    Effect::ExilePermanent { target: keeper }.execute(&mut s);
    s.player_mut(0).mana_pool = Default::default();
    let taps: Vec<Action> = legal_actions(&s, reg()).into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == bear)).collect();
    let mut made: Vec<String> = taps.into_iter().map(|a| {
        let after = step(s.clone(), a, reg()).0;
        assert!(after.objects.get(bear).unwrap().status.tapped);
        format!("{:?}", after.player(0).mana_pool)
    }).collect();
    made.sort();
    made.dedup();
    assert_eq!(made.len(), 5, "{made:?}");
}

#[test]
fn phyrexian_ingester_takes_the_numbers_of_what_it_may_exile() {
    for yes in [true, false] {
        let mut s = game(0);
        let wurm = put(&mut s, 1, Zone::Battlefield, "Craw Wurm");
        Effect::AddCounters { target: wurm, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut s);
        let mut s = cast(s, "Phyrexian Ingester", "");
        for _ in 0..20 {
            if matches!(s.pending_choice.as_ref().map(|c| format!("{:?}", c.kind)), Some(k) if k.contains("YesNo")) { break; }
            let at = format!("{:?}", TargetChoice::Object(wurm));
            let aim = legal_actions(&s, reg()).into_iter().find(|a| !a.is_pass() && format!("{a:?}").contains(&at)
                && !matches!(a, Action::ActivateAbility { .. }));
            s = match aim { Some(a) => step(s, a, reg()).0, None => act(s, "a pass", |a| a.is_pass()) };
        }
        let mut s = resolve(answer(s, yes));
        let ingester = battlefield(&s).into_iter()
            .find(|id| s.objects.get(*id).unwrap().characteristics.name == sym("Phyrexian Ingester")).unwrap();
        assert_eq!(battlefield(&s).contains(&wurm), !yes);
        assert_eq!(look(&s, ingester).0, Some(if yes { (9, 7) } else { (3, 3) }), "the card, not its counter");
        Effect::ExilePermanent { target: ingester }.execute(&mut s);
        assert_eq!(s.objects.count_in_zone(Zone::Exile), 1 + yes as usize, "it does not come back");
    }
}

#[test]
fn esper_ramuh_counts_noncreature_nonland_cards() {
    let mut s = game(0);
    for card in ["Grizzly Bears", "Forest", "Giant Growth", "Lightning Bolt", "Sol Ring"] {
        put(&mut s, 0, Zone::Graveyard(0), card);
    }
    put(&mut s, 1, Zone::Graveyard(1), "Giant Growth");
    let target = place(&mut s, 1, &plain("Bear"));
    let s = resolve(cast(s, "Summon: Esper Ramuh", ""));
    let s = if s.pending_choice.is_some() {
        resolve(act(s, "a target", |a| format!("{a:?}").contains(&format!("{:?}", TargetChoice::Object(target)))))
    } else { s };
    assert_eq!(s.objects.get(target).unwrap().damage_marked, 3);
}

#[test]
fn raphael_asks_for_a_creature_card_in_your_graveyard() {
    let devils = |mut s: GameState| {
        let raphael = battlefield(&s)[0];
        let def = reg().get(s.objects.get(raphael).unwrap().card_id).unwrap();
        s.turn.step = Step::End;
        (def.triggered_abilities[0].intervening_if.expect("an if"))(&s, raphael, 0, reg())
    };
    let start = || { let mut s = game(0); enter(&mut s, 0, "Raphael, Fiendish Savior"); s };
    assert!(!devils(start()), "nothing happened");

    let mut s = start();
    Effect::Mill { player: 0, count: 1 }.execute(&mut s);
    assert!(!devils(s.clone()), "a land");
    put(&mut s, 0, Zone::Library(0), "Grizzly Bears");
    let top = s.player_mut(0).library_top_to_bottom.pop().unwrap();
    s.player_mut(0).library_top_to_bottom.insert(0, top);
    Effect::Mill { player: 0, count: 1 }.execute(&mut s);
    assert!(devils(s.clone()), "from the library");
    let bears = s.objects.objects_in_zone(Zone::Graveyard(0))
        .find(|o| o.characteristics.name == sym("Grizzly Bears")).unwrap().id;
    Effect::ExileFromGraveyard { target: bears }.execute(&mut s);
    assert!(devils(s), "it was put there this turn, wherever it is now");

    let mut s = start();
    let theirs = place(&mut s, 1, &plain("Bear"));
    let token = token(&mut s, 0, &plain("Bear"));
    for target in [theirs, token] { Effect::DestroyPermanent { target }.execute(&mut s); }
    assert!(!devils(s.clone()), "another player's card, and a token");
    let mine = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    Effect::DestroyPermanent { target: mine }.execute(&mut s);
    assert!(devils(s), "from the battlefield");
}

#[test]
fn rundvelt_hordemaster_lets_you_cast_a_goblin_only() {
    for (top, may) in [("Raging Goblin", true), ("Grizzly Bears", false), ("Forest", false)] {
        let mut s = game(0);
        enter(&mut s, 0, "Rundvelt Hordemaster");
        let goblin = place(&mut s, 0, &plain("Goblin"));
        let card = put(&mut s, 0, Zone::Library(0), top);
        let library = &mut s.player_mut(0).library_top_to_bottom;
        library.retain(|id| *id != card);
        library.insert(0, card);
        Effect::DestroyPermanent { target: goblin }.execute(&mut s);
        let s = resolve(act(s, "a pass", |a| a.is_pass()));
        let exiled: Vec<_> = s.objects.objects_in_zone(Zone::Exile).collect();
        assert_eq!((exiled.len(), exiled[0].characteristics.name), (1, sym(top)));
        assert_eq!(exiled[0].play_from_exile.is_some(), may, "{top}");
    }
}

#[test]
fn suki_the_rescuer_makes_one_ally_on_your_turn() {
    for (turn_of, allies) in [(0, 1), (1, 0)] {
        let mut s = game(turn_of);
        let suki = enter(&mut s, 0, "Suki, Courageous Rescuer");
        let gone: Vec<ObjectId> = (0..2).map(|_| place(&mut s, 0, &plain("Bear"))).collect();
        let theirs = place(&mut s, 1, &plain("Bear"));
        let after = |s: GameState| resolve(act(s, "a pass", |a| a.is_pass()));
        Effect::ExilePermanent { target: theirs }.execute(&mut s);
        s.priority.give_to(turn_of);
        assert!(tokens(&after(s.clone())).is_empty(), "another player's");
        let mut without = s.clone();
        Effect::ExilePermanent { target: suki }.execute(&mut without);
        assert!(tokens(&after(without)).is_empty(), "Suki itself");
        let mut before = s.clone();
        Effect::ReturnToHand { target: gone[0] }.execute(&mut before);
        let mut s = after(before);
        assert_eq!(tokens(&s).len(), allies, "to any zone, on turn of {turn_of}");
        if allies == 1 {
            Effect::ExilePermanent { target: gone[1] }.execute(&mut s);
            let s = after(s);
            assert_eq!(tokens(&s).len(), 1, "once each turn");
        }
    }
}

#[test]
fn thurid_copies_a_horse_and_the_copy_is_a_token() {
    for (name, copies) in [("Pegasus Charger", 1), ("Grizzly Bears", 0)] {
        let mut s = game(0);
        enter(&mut s, 0, "Thurid, Mare of Destiny");
        let s = resolve(cast(s, name, ""));
        let named = |id: &ObjectId| s.objects.get(*id).unwrap().characteristics.name == sym(name);
        assert_eq!(battlefield(&s).iter().filter(|id| named(id)).count(), 1 + copies, "{name}");
        assert_eq!(tokens(&s).len(), copies);
    }
}

#[test]
fn stormscale_wurm_has_storm() {
    let mut s = game(0);
    place(&mut s, 0, &plain("Bear"));
    let s = resolve(cast(s, "Grizzly Bears", ""));
    let s = resolve(cast(s, "Stormscale Wurm", ""));
    let wurms: Vec<_> = battlefield(&s).into_iter()
        .filter(|id| s.objects.get(*id).unwrap().characteristics.name == sym("Stormscale Wurm")).collect();
    assert_eq!((wurms.len(), tokens(&s).len()), (2, 1), "one spell was cast before it");
    assert!(wurms.iter().all(|id| look(&s, *id).0 == Some((7, 7))), "each is the other's lord");
}

#[test]
fn sorin_reaches_the_creatures_you_have_as_it_resolves() {
    let mut s = game(0);
    let bear = place(&mut s, 0, &plain("Bear"));
    let theirs = place(&mut s, 1, &plain("Bear"));
    let sorin = enter(&mut s, 0, "Sorin, Solemn Visitor");
    let mut s = resolve(act(s, "+1", |a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == sorin)));
    let later = place(&mut s, 0, &plain("Bear"));
    assert_eq!(look(&s, bear), (Some((5, 4)), vec!["Lifelink".to_string()]));
    for id in [theirs, later] { assert_eq!(look(&s, id), (Some((4, 4)), vec![])); }
}

#[test]
fn granted_exalted_and_prowess_work() {
    let mut s = game(0);
    enter(&mut s, 0, "Order of Sacred Dusk");
    let vampire = place(&mut s, 0, &plain("Vampire"));
    let mut s = attack(s, &[vampire]);
    while s.pending_choice.is_some() {
        // The order of the two triggers.
        s = act(s, "an order", |_| true);
        s = attack(s, &[]);
    }
    assert_eq!(life(&s, 1), 14, "4 power, and +1/+1 for each of two exalted");

    let mut s = game(0);
    enter(&mut s, 0, "Sokka, Tenacious Tactician");
    let ally = place(&mut s, 0, &plain("Ally"));
    let mut s = resolve(cast(s, "Sol Ring", ""));
    while s.pending_choice.is_some() { s = resolve(act(s, "an order", |_| true)); }
    assert_eq!(look(&s, ally).0, Some((5, 5)));
}
