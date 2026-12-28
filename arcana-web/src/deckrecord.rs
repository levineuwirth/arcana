// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What a deck did in the games that were kept, and the odds to read it
//! against.
//!
//! One [`SeatRow`] per seat per saved game. Where 17Lands' public game and
//! replay data has a field, the row uses its name and its definition
//! (`on_play`, `num_mulligans`, `num_turns`, `won`, `opening_hand`,
//! `lands_played`, `eot_lands_in_play`), so the two can be laid side by side.
//! A row adds what a client log cannot say: who piloted the deck, and the
//! build whose rules the game was played under.
//!
//! The mana model is the same on both sides, what happened and what the list
//! entails: a land is one mana of any color it can make, a land that finds
//! another counts for each color it can find in its list, and nothing else
//! makes mana. A deck with mana creatures does better than its figures here.
//!
//! A row is read from the saved positions and never replays the game, so it
//! outlives the engine that played it. The colors a land makes and what a card
//! costs come from the catalog of the build that reads the row.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use arcana_core::engine::new_game_first_player;
use arcana_core::mana::{ManaCost, ManaCostComponent};
use arcana_core::registry::{ActivationContext, CardDefinition, CardRegistry};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;
use serde::{Deserialize, Serialize};

use crate::savedgame::{GameStore, Kind, Summary};

/// A set of mana colors, one bit each, colorless included.
pub type Mask = u8;

const LETTERS: [(char, ManaColor); 6] = [
    ('W', ManaColor::White), ('U', ManaColor::Blue), ('B', ManaColor::Black),
    ('R', ManaColor::Red), ('G', ManaColor::Green), ('C', ManaColor::Colorless),
];
/// The five colors.
const ANY_COLOR: Mask = 0b1_1111;
const BASIC_TYPES: [(&str, ManaColor); 5] = [
    ("Plains", ManaColor::White), ("Island", ManaColor::Blue), ("Swamp", ManaColor::Black),
    ("Mountain", ManaColor::Red), ("Forest", ManaColor::Green),
];

fn bit(c: ManaColor) -> Mask {
    1 << LETTERS.iter().position(|(_, m)| *m == c).expect("six mana colors")
}

fn letters(mask: Mask) -> String {
    LETTERS.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, (l, _))| *l).collect()
}

/// The turns a row follows, and the land drops the page reads.
pub const TURNS: usize = 8;
pub const LAND_TURNS: std::ops::RangeInclusive<u32> = 2..=5;

// ---------------------------------------------------------------------------
// What a cost needs and what lands give
// ---------------------------------------------------------------------------

/// What a cost asks of lands: a land of a fitting color for each pip, and any
/// land for each generic mana.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Need {
    /// For each colored or colorless symbol, the colors that pay it.
    pub pips: Vec<Mask>,
    pub generic: u32,
}

impl Need {
    /// Phyrexian mana can be paid with life and X can be zero, so neither
    /// asks for a land. `{2/W}` is counted as two generic.
    pub fn of(cost: &ManaCost) -> Need {
        let mut need = Need::default();
        for c in &cost.components {
            match c {
                ManaCostComponent::Generic(n) => need.generic += n,
                ManaCostComponent::Colored(c) => need.pips.push(bit(c.to_mana())),
                ManaCostComponent::Colorless => need.pips.push(bit(ManaColor::Colorless)),
                ManaCostComponent::Hybrid(a, b) => need.pips.push(bit(a.to_mana()) | bit(b.to_mana())),
                ManaCostComponent::MonoHybrid(_) => need.generic += 2,
                ManaCostComponent::Snow => need.generic += 1,
                ManaCostComponent::PhyrexianColored(_) | ManaCostComponent::PhyrexianHybrid(..)
                    | ManaCostComponent::X => {}
            }
        }
        need
    }

    /// How many lands it takes.
    pub fn mana(&self) -> u32 { self.generic + self.pips.len() as u32 }

    fn colors(&self) -> Mask { self.pips.iter().fold(0, |a, p| a | p) }
}

/// Can each pip have a land of its own? `groups` are lands by the colors they
/// make, with how many there are of each.
fn colors_met(groups: &mut [(Mask, u32)], pips: &[Mask]) -> bool {
    let Some((first, rest)) = pips.split_first() else { return true };
    for i in 0..groups.len() {
        if groups[i].1 > 0 && groups[i].0 & first != 0 {
            groups[i].1 -= 1;
            let met = colors_met(groups, rest);
            groups[i].1 += 1;
            if met { return true; }
        }
    }
    false
}

fn grouped(lands: impl Iterator<Item = Mask>) -> Vec<(Mask, u32)> {
    let mut by: BTreeMap<Mask, u32> = BTreeMap::new();
    for m in lands { *by.entry(m).or_insert(0) += 1; }
    by.into_iter().collect()
}

/// The colors an ability names in its text: the symbols after "Add", or all
/// five for "any color".
fn colors_in_text(text: &str) -> Mask {
    let Some(at) = text.find("Add ").or_else(|| text.find("add ")) else { return 0 };
    let said = &text[at..];
    let mut mask = 0;
    if said.contains("any color") || said.contains("any one color") || said.contains("any type") {
        mask |= ANY_COLOR;
    }
    for (i, (l, _)) in LETTERS.iter().enumerate() {
        if said.contains(&format!("{{{l}}}")) { mask |= 1 << i; }
    }
    mask
}

/// What an ability adds when it is asked on a table that holds only copies of
/// its own card. The last resort, for a land whose types and text say nothing.
fn colors_by_asking(reg: &CardRegistry, def: &CardDefinition) -> Mask {
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let id = reg.card_id_by_name(reg.interner().resolve(def.name)?)?;
        let (state, _) = new_game_first_player(vec![vec![id; 60], vec![id; 60]], reg, 0, 0);
        let source = state.objects.objects_in_zone(Zone::Hand(0)).next()?.id;
        let mut mask = 0;
        for (i, ab) in def.activated_abilities.iter().enumerate() {
            let ctx = ActivationContext {
                source, controller: 0, ability_index: i, targets: Default::default(),
                x_value: None, card_id: id, sacrificed: Vec::new(), exiled: Vec::new(),
            };
            for e in (ab.effect)(&state, &ctx, reg) {
                if let arcana_core::effects::Effect::AddMana { mana, .. } = e {
                    for u in mana { mask |= bit(u.color); }
                }
            }
        }
        Some(mask)
    }));
    asked.ok().flatten().unwrap_or(0)
}

/// A land's basic land types, as the bits of the colors they make.
fn basic_types(reg: &CardRegistry, def: &CardDefinition) -> Mask {
    BASIC_TYPES.iter().filter(|(name, _)| def.base_characteristics.subtypes.contains_name(reg.interner(), name))
        .fold(0, |mask, (_, color)| mask | bit(*color))
}

/// The colors a land can make: its basic land types and what its abilities
/// say they add. Every ability is read, not only those marked as mana
/// abilities: a pain land's colored ones are not so marked (roadmap A1.5w).
pub fn land_colors(reg: &CardRegistry, def: &CardDefinition) -> Mask {
    let mut mask = basic_types(reg, def);
    for ab in &def.activated_abilities { mask |= colors_in_text(&ab.text); }
    if mask == 0 { mask = colors_by_asking(reg, def); }
    mask
}

/// What a land that finds another land can find.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finds {
    /// The basic land types it names, as the bits of their colors; none named
    /// means any.
    pub types: Mask,
    /// Whether what it finds must be basic.
    pub basic: bool,
}

/// What an ability searches the library for, when that is a land: "a Plains
/// or Island card", "a basic land card", "a basic Forest, Plains, or Island
/// card".
fn finds_in_text(text: &str) -> Option<Finds> {
    let text = text.to_ascii_lowercase();
    let said = &text[text.find("search your library for ")?..];
    let end = [", put", " and put", "."].iter().filter_map(|stop| said.find(stop)).min().unwrap_or(said.len());
    let said = &said[..end];
    let types = BASIC_TYPES.iter().filter(|(name, _)| said.contains(&name.to_ascii_lowercase()))
        .fold(0, |mask, (_, color)| mask | bit(*color));
    (types != 0 || said.contains("land card")).then_some(Finds { types, basic: said.contains("basic") })
}

/// What the mana model needs to know of a card.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    /// For a land, the colors it makes itself; possibly none.
    pub land: Option<Mask>,
    /// A land's basic land types, as the bits of their colors.
    pub types: Mask,
    /// Whether it is a basic land.
    pub basic: bool,
    /// For a land that makes no mana itself: what it can find.
    pub finds: Option<Finds>,
    /// For a card with a mana cost.
    pub need: Option<Need>,
    pub cost: Option<String>,
}

/// Cards by name, each looked up once.
pub struct Cards<'a> {
    reg: &'a CardRegistry,
    known: HashMap<String, Option<Arc<Facts>>>,
}

impl<'a> Cards<'a> {
    pub fn new(reg: &'a CardRegistry) -> Self { Self { reg, known: HashMap::new() } }

    /// `None` for a name this build's catalog does not have.
    pub fn facts(&mut self, name: &str) -> Option<Arc<Facts>> {
        if let Some(f) = self.known.get(name) { return f.clone(); }
        let facts = self.reg.get_by_str(name).map(|def| {
            let chars = &def.base_characteristics;
            let cost = chars.mana_cost.as_ref();
            let land = chars.is_land().then(|| land_colors(self.reg, def));
            Arc::new(Facts {
                land,
                types: if land.is_some() { basic_types(self.reg, def) } else { 0 },
                basic: land.is_some() && chars.supertypes.is_basic(),
                finds: if land == Some(0) { def.activated_abilities.iter().find_map(|ab| finds_in_text(&ab.text)) } else { None },
                need: cost.filter(|_| !chars.is_land()).map(Need::of),
                cost: cost.map(|c| c.to_string()),
            })
        });
        self.known.insert(name.to_string(), facts.clone());
        facts
    }
}

/// The colors each land of a list makes in that list. A land that finds
/// another counts for every color the lands it can find there make, so a
/// fetch land is a source of each color it can reach.
pub fn lands_of(cards: &mut Cards, list: &[String]) -> HashMap<String, Mask> {
    let mut lands: Vec<(&str, Arc<Facts>)> = Vec::new();
    for name in list {
        if lands.iter().any(|(n, _)| *n == name.as_str()) { continue; }
        if let Some(f) = cards.facts(name).filter(|f| f.land.is_some()) { lands.push((name.as_str(), f)); }
    }
    lands.iter().map(|(name, f)| {
        let mut mask = f.land.unwrap_or(0);
        if let Some(finds) = f.finds {
            for (_, found) in &lands {
                if (!finds.basic || found.basic) && (finds.types == 0 || found.types & finds.types != 0) {
                    mask |= found.land.unwrap_or(0);
                }
            }
        }
        (name.to_string(), mask)
    }).collect()
}

/// A land's colors for a seat: what it makes in the seat's list, or by itself
/// for a land the list does not hold.
fn land_mask(in_list: &HashMap<String, Mask>, cards: &mut Cards, name: &str) -> Mask {
    in_list.get(name).copied().unwrap_or_else(|| cards.facts(name).and_then(|f| f.land).unwrap_or(0))
}

// ---------------------------------------------------------------------------
// Odds
// ---------------------------------------------------------------------------

fn choose(n: u32, k: u32) -> f64 {
    if k > n { return 0.0; }
    let k = k.min(n - k);
    (0..k).fold(1.0, |c, i| c * f64::from(n - i) / f64::from(i + 1))
}

/// The chance that `draws` cards taken from `of`, which hold `good`, include at
/// least `want` of them.
pub fn at_least(of: u32, good: u32, draws: u32, want: u32) -> f64 {
    let draws = draws.min(of);
    let all = choose(of, draws);
    if all == 0.0 { return if want == 0 { 1.0 } else { 0.0 }; }
    (want..=draws.min(good)).map(|k| choose(good, k) * choose(of - good, draws - k)).sum::<f64>() / all
}

/// Cards seen by the end of a player's own turn `turn`: seven, and a draw each
/// turn but the first turn of the game.
fn seen_by(turn: u32, on_play: bool) -> u32 { 7 + turn - u32::from(on_play) }

/// The chance that `seen` cards from a deck of `cards`, whose lands are
/// `groups`, hold `need.mana()` lands with a fitting one for each pip.
fn castable(cards: u32, groups: &[(Mask, u32)], need: &Need, seen: u32) -> f64 {
    // Only the colors the cost names tell lands apart.
    let named = need.colors();
    let mut by = grouped(groups.iter().flat_map(|(m, n)| std::iter::repeat(m & named).take(*n as usize)));
    let lands: u32 = by.iter().map(|g| g.1).sum();
    let seen = seen.min(cards);
    let all = choose(cards, seen);
    if all == 0.0 { return 0.0; }
    // Walk every way to hold some of each kind of land, the kinds that pay
    // for most first, and stop where the answer is settled: a hand that can
    // already pay can whatever else it holds, and one that cannot reach the
    // lands it needs cannot. A five-color cost in a five-color land base is
    // tens of millions of hands without this.
    fn walk(
        by: &[(Mask, u32)], rest: u32, held: &mut Vec<(Mask, u32)>, lands: u32, ways: f64, left: u32, others: u32,
        need: &Need,
    ) -> f64 {
        if lands >= need.mana() && colors_met(held, &need.pips) { return ways * choose(rest + others, left); }
        if lands + left.min(rest) < need.mana() { return 0.0; }
        let Some(((mask, count), tail)) = by.split_first() else { return 0.0 };
        let mut sum = 0.0;
        for k in 0..=(*count).min(left) {
            held.push((*mask, k));
            sum += walk(tail, rest - count, held, lands + k, ways * choose(*count, k), left - k, others, need);
            held.pop();
        }
        sum
    }
    by.sort_by_key(|(mask, _)| (std::cmp::Reverse(mask.count_ones()), *mask));
    walk(&by, lands, &mut Vec::new(), 0, 1.0, seen, cards - lands, need) / all
}

/// A land drop made on time, by the list alone.
#[derive(Clone, Debug, Serialize)]
pub struct LandOdds {
    pub turn: u32,
    pub on_play: f64,
    pub on_draw: f64,
}

/// One spell on its curve: the turn it first could be cast, and the chances of
/// the lands and of the colors too.
#[derive(Clone, Debug, Serialize)]
pub struct SpellOdds {
    pub name: String,
    pub cost: String,
    pub copies: u32,
    /// The turn its lands first allow it.
    pub turn: u32,
    /// Enough lands, on the play and on the draw.
    pub lands: [f64; 2],
    /// Enough lands of the right colors, on the play and on the draw.
    pub castable: [f64; 2],
    /// With a copy of it in hand and enough lands, the chance the colors are
    /// among them: what a game that held it on that turn can be read against.
    pub colors_given: [f64; 2],
}

/// What a list entails, with no games: exact for a random seven, before any
/// mulligan, under this module's mana model.
#[derive(Clone, Debug, Serialize)]
pub struct DeckOdds {
    pub cards: u32,
    pub lands: u32,
    /// Lands that make each color, as `("R", 10)`.
    pub sources: Vec<(String, u32)>,
    pub land_by_turn: Vec<LandOdds>,
    /// Spells with a color in their cost, worst first by what colors cost them.
    pub spells: Vec<SpellOdds>,
    /// The list, for the page: each name with its copies.
    pub list: Vec<(String, u32)>,
    /// Names this build's catalog lacks.
    pub unknown: Vec<String>,
    /// Lands the model reads no color for: they pay generic costs only.
    pub no_color: Vec<String>,
}

pub fn deck_odds(cards: &mut Cards, list: &[String]) -> DeckOdds {
    let mut copies: BTreeMap<&str, u32> = BTreeMap::new();
    for name in list { *copies.entry(name.as_str()).or_insert(0) += 1; }
    let size = list.len() as u32;
    let in_list = lands_of(cards, list);
    let (mut lands, mut unknown, mut spells, mut no_color) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (name, n) in &copies {
        match cards.facts(name) {
            None => unknown.push(name.to_string()),
            Some(f) => {
                if f.land.is_some() {
                    let mask = in_list.get(*name).copied().unwrap_or(0);
                    if mask == 0 { no_color.push(name.to_string()); }
                    lands.push((mask, *n));
                }
                if let Some(need) = f.need.clone().filter(|need| !need.pips.is_empty()) {
                    spells.push((name.to_string(), f.cost.clone().unwrap_or_default(), *n, need));
                }
            }
        }
    }
    let land_count: u32 = lands.iter().map(|l| l.1).sum();
    let groups = grouped(lands.iter().flat_map(|(m, n)| std::iter::repeat(*m).take(*n as usize)));
    let sources = LETTERS.iter().enumerate()
        .map(|(i, (l, _))| (l.to_string(), lands.iter().filter(|(m, _)| m & (1 << i) != 0).map(|l| l.1).sum::<u32>()))
        .filter(|(_, n)| *n > 0).collect();
    let land_by_turn = LAND_TURNS.map(|turn| LandOdds {
        turn,
        on_play: at_least(size, land_count, seen_by(turn, true), turn),
        on_draw: at_least(size, land_count, seen_by(turn, false), turn),
    }).collect();
    let mut spells: Vec<SpellOdds> = spells.into_iter().map(|(name, cost, copies, need)| {
        let turn = need.mana().max(1);
        let each = |f: &dyn Fn(u32) -> f64| [f(seen_by(turn, true)), f(seen_by(turn, false))];
        SpellOdds {
            lands: each(&|seen| at_least(size, land_count, seen, need.mana())),
            castable: each(&|seen| castable(size, &groups, &need, seen)),
            // One copy is in hand: the rest of what was seen is from the rest of the list.
            colors_given: each(&|seen| {
                let lands = at_least(size - 1, land_count, seen - 1, need.mana());
                if lands > 0.0 { castable(size - 1, &groups, &need, seen - 1) / lands } else { 0.0 }
            }),
            name, cost, copies, turn,
        }
    }).collect();
    let lost = |s: &SpellOdds| s.lands[0] - s.castable[0];
    spells.sort_by(|a, b| lost(b).total_cmp(&lost(a)).then_with(|| a.name.cmp(&b.name)));
    DeckOdds {
        cards: size, lands: land_count, sources, land_by_turn, spells,
        list: copies.iter().map(|(n, c)| (n.to_string(), *c)).collect(),
        unknown, no_color,
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// A list's identity: the same cards in the same numbers, under any name and
/// in any order. Sixteen hex digits of FNV-1a over the sorted names.
pub fn deck_key(list: &[String]) -> String {
    let mut names: Vec<&str> = list.iter().map(String::as_str).collect();
    names.sort_unstable();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in names.iter().flat_map(|n| n.bytes().chain(std::iter::once(b'\n'))) {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A card in hand as a turn's main phase began that cost no more than the
/// lands in play at the turn's end, and that their colors could not pay for.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stuck {
    pub card: String,
    /// The colors there were too few lands of, as letters.
    pub short: String,
    /// True when the lands in hand at the turn's end would have paid for it
    /// with those in play: the colors had come, and other lands were played.
    pub in_hand: bool,
}

/// One of a seat's own turns.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TurnRow {
    /// The game's turn number.
    pub turn: u32,
    /// False for the turn the game ended in.
    pub finished: bool,
    pub lands_played: u32,
    pub eot_lands_in_play: u32,
    /// Lands still in hand at the end of the turn: with no land played, a
    /// drop that was passed up and not one that was missed.
    pub eot_lands_in_hand: u32,
    /// Cards in hand as the turn's main phase began that the lands in play at
    /// its end could pay for, colors and all. The hand is read before
    /// anything is cast: at the end of a turn the cards left in it are the
    /// ones that could not be.
    pub ready: Vec<String>,
    /// Cards in hand then that were stuck on colors.
    pub stuck: Vec<Stuck>,
}

/// One seat of one saved game.
#[derive(Clone, Debug, Serialize)]
pub struct SeatRow {
    pub game: String,
    /// When it ended, in milliseconds since 1970.
    pub game_time: u64,
    /// The commit whose rules it was played under.
    pub build: String,
    pub seat: PlayerId,
    pub human: bool,
    pub pilot_name: String,
    /// The bot's difficulty; `None` for a person.
    pub difficulty: Option<String>,
    /// The list's [`deck_key`].
    pub deck: String,
    pub deck_name: String,
    pub colors: Vec<char>,
    pub opp_deck: String,
    pub opp_deck_name: String,
    pub opp_colors: Vec<char>,
    pub opp_human: bool,
    pub opp_difficulty: Option<String>,
    pub on_play: bool,
    pub num_mulligans: u32,
    pub opp_num_mulligans: u32,
    pub num_turns: u32,
    /// `None` is a draw.
    pub won: Option<bool>,
    pub reason: String,
    /// True when the saved positions stop before the end.
    pub incomplete: bool,
    /// The hand that was kept, cards later put on the bottom included.
    pub opening_hand: Vec<String>,
    /// Lands in hand once the game began.
    pub opening_hand_lands: u32,
    /// The seat's own turns, the first [`TURNS`] of them.
    pub turns: Vec<TurnRow>,
    /// For each of [`LAND_TURNS`]: the chance, from the hand that was kept, of
    /// that many lands by that turn with a land played whenever one is held.
    /// The cards drawn are one a turn, or as many as had left the library by
    /// then if that is more, less one for each land in the graveyard that
    /// finds another: a spell that draws is counted, and so, wrongly, is a
    /// card milled or put onto the battlefield by a spell.
    pub land_odds: Vec<f64>,
}

#[derive(Deserialize)]
struct LeanCard {
    name: String,
    #[serde(default)]
    is_land: bool,
}
#[derive(Deserialize)]
struct LeanPermanent { card: usize }
#[derive(Deserialize)]
struct LeanSeat {
    /// How many cards the library holds.
    #[serde(default)]
    library: u32,
    hand: Vec<usize>,
    #[serde(default)]
    graveyard: Vec<usize>,
    battlefield: Vec<LeanPermanent>,
}
#[derive(Deserialize)]
struct LeanPosition {
    turn: u32,
    #[serde(default)]
    step: String,
    active: PlayerId,
    seats: Vec<LeanSeat>,
}
#[derive(Deserialize)]
struct LeanMove { at: usize, by: PlayerId, kind: Kind }
/// The parts of a saved game a row is read from. The moves themselves are
/// left unread, so a row does not depend on the build still knowing them.
#[derive(Deserialize)]
struct Lean {
    decks: Vec<Vec<String>>,
    cards: Vec<LeanCard>,
    positions: Vec<LeanPosition>,
    moves: Vec<LeanMove>,
    end: usize,
}

/// Both seats' rows from a saved game's two lines.
pub fn rows_of(summary: &Summary, body: &str, cards: &mut Cards) -> Result<Vec<SeatRow>, String> {
    let game: Lean = serde_json::from_str(body).map_err(|e| format!("the saved game is damaged: {e}"))?;
    if summary.seats.len() != 2 || game.decks.len() != 2 {
        return Err("not a two-player game".into());
    }
    let damaged = || "the saved game is damaged: a position or a card is missing".to_string();
    let at = |p: usize| game.positions.get(p).ok_or_else(damaged);
    // The positions in the order they were played through.
    let line: Vec<usize> = game.moves.iter().map(|m| m.at).chain(std::iter::once(game.end)).collect();
    for p in &line {
        let pos = at(*p)?;
        let cards_ok = pos.seats.len() == 2 && pos.seats.iter().all(|s|
            s.hand.iter().chain(&s.graveyard).chain(s.battlefield.iter().map(|b| &b.card)).all(|c| *c < game.cards.len()));
        if !cards_ok { return Err(damaged()); }
    }
    // Where the mulligans end and the first turn begins.
    let begun = game.moves.iter().position(|m| m.kind != Kind::Mulligan).unwrap_or(game.moves.len());
    // Each turn of the game: its number, where it starts in `line`, and whose
    // it is.
    let mut turns: Vec<(u32, usize, PlayerId)> = Vec::new();
    for (i, p) in line.iter().enumerate().skip(begun) {
        let pos = at(*p)?;
        if turns.last().map_or(true, |t| t.0 != pos.turn) { turns.push((pos.turn, i, pos.active)); }
    }
    let keys: Vec<String> = game.decks.iter().map(|d| deck_key(d)).collect();
    let lands_in = |cards_at: &[usize]| cards_at.iter().filter(|c| game.cards[**c].is_land).count() as u32;

    let mut rows = Vec::with_capacity(2);
    for seat in 0..2usize {
        let (me, them) = (&summary.seats[seat], &summary.seats[1 - seat]);
        let opening = &at(line[begun])?.seats[seat];
        // The seven that were kept: the hand at the seat's last mulligan
        // choice that still held seven, which is the keep or, after a
        // mulligan, the first choice of what to put on the bottom.
        let mut kept = &opening.hand;
        for (n, m) in game.moves[..begun].iter().rev().filter(|m| usize::from(m.by) == seat).enumerate() {
            let hand = &at(m.at)?.seats[seat].hand;
            if n == 0 || hand.len() == 7 { kept = hand; }
            if hand.len() == 7 { break; }
        }
        let on_play = usize::from(summary.first) == seat;
        let list = &game.decks[seat];
        let in_list = lands_of(cards, list);
        let lands_in_list = list.iter()
            .filter(|n| cards.facts(n).is_some_and(|f| f.land.is_some())).count() as u32;
        let unseen = (list.len() as u32).saturating_sub(kept.len() as u32);
        let unseen_lands = lands_in_list.saturating_sub(lands_in(kept));
        let held = lands_in(&opening.hand);

        // The seat's own turns. What stood at the end of one is read from the
        // first position of the turn after it, or from the game's last.
        let mut own = Vec::new();
        // The cards that had left the library by the end of each.
        let mut drawn: Vec<u32> = Vec::new();
        for (n, (turn, start, active)) in turns.iter().enumerate() {
            let stop = turns.get(n + 1).map(|t| t.1);
            if usize::from(*active) == seat && own.len() < TURNS {
                let after = at(line[stop.unwrap_or(line.len() - 1)])?;
                let there = &after.seats[seat];
                let lands: Vec<Mask> = there.battlefield.iter().map(|b| &game.cards[b.card])
                    .filter(|c| c.is_land)
                    .map(|c| land_mask(&in_list, cards, &c.name)).collect();
                let mut groups = grouped(lands.iter().copied());
                // The lands that had come, played or not.
                let mut come = grouped(lands.iter().copied().chain(there.hand.iter().map(|c| &game.cards[*c])
                    .filter(|c| c.is_land).map(|c| land_mask(&in_list, cards, &c.name))));
                let (mut ready, mut stuck) = (Vec::new(), Vec::new());
                // The hand before anything was cast from it.
                let main = (*start..stop.unwrap_or(line.len())).find(|i| game.positions[line[*i]].step == "Main");
                let hand = &at(line[main.unwrap_or(*start)])?.seats[seat].hand;
                for c in hand.iter().map(|c| &game.cards[*c]).filter(|c| !c.is_land) {
                    let Some(need) = cards.facts(&c.name).and_then(|f| f.need.clone()) else { continue };
                    if need.pips.is_empty() || need.mana() > lands.len() as u32 { continue; }
                    if colors_met(&mut groups, &need.pips) {
                        if !ready.contains(&c.name) { ready.push(c.name.clone()); }
                        continue;
                    }
                    // A color is short when fewer lands make it than pips ask for it alone.
                    let short = LETTERS.iter().enumerate().map(|(i, _)| 1u8 << i).filter(|b| {
                        let asked = need.pips.iter().filter(|p| **p == *b).count();
                        asked > 0 && lands.iter().filter(|l| **l & b != 0).count() < asked
                    }).fold(0, |a, b| a | b);
                    let seen = Stuck {
                        card: c.name.clone(), short: letters(short), in_hand: colors_met(&mut come, &need.pips),
                    };
                    if !stuck.contains(&seen) { stuck.push(seen); }
                }
                let played = (*start..stop.unwrap_or(game.moves.len())).filter_map(|i| game.moves.get(i))
                    .filter(|m| usize::from(m.by) == seat && m.kind == Kind::Land).count() as u32;
                // A land that went to find another took a card from the
                // library that was not drawn.
                let found = there.graveyard.iter().map(|c| &game.cards[*c])
                    .filter(|c| c.is_land && cards.facts(&c.name).is_some_and(|f| f.finds.is_some())).count() as u32;
                drawn.push(opening.library.saturating_sub(there.library).saturating_sub(found));
                own.push(TurnRow {
                    turn: *turn, finished: stop.is_some(), lands_played: played,
                    eot_lands_in_play: lands.len() as u32, eot_lands_in_hand: lands_in(&there.hand),
                    ready, stuck,
                });
            }
        }
        let land_odds = LAND_TURNS.map(|turn| {
            let a_turn = turn - u32::from(on_play);
            let draws = drawn.get(turn as usize - 1).map_or(a_turn, |d| (*d).max(a_turn));
            at_least(unseen, unseen_lands, draws, turn.saturating_sub(held))
        }).collect();
        let opening_hand = kept.iter().map(|c| game.cards[*c].name.clone()).collect();
        rows.push(SeatRow {
            game: summary.id.clone(), game_time: summary.ended_at, build: summary.commit.clone(),
            seat: seat as PlayerId, human: me.human, pilot_name: me.name.clone(),
            difficulty: me.difficulty.clone(),
            deck: keys[seat].clone(), deck_name: me.deck.clone(), colors: me.colors.clone(),
            opp_deck: keys[1 - seat].clone(), opp_deck_name: them.deck.clone(),
            opp_colors: them.colors.clone(), opp_human: them.human, opp_difficulty: them.difficulty.clone(),
            on_play,
            num_mulligans: 7u32.saturating_sub(opening.hand.len() as u32),
            opp_num_mulligans: 7u32.saturating_sub(at(line[begun])?.seats[1 - seat].hand.len() as u32),
            num_turns: summary.turns,
            won: summary.winner.map(|w| usize::from(w) == seat),
            reason: summary.reason.clone(), incomplete: summary.incomplete.is_some(),
            opening_hand, opening_hand_lands: held, turns: own, land_odds,
        });
    }
    Ok(rows)
}

// ---------------------------------------------------------------------------
// The rows of every kept game
// ---------------------------------------------------------------------------

/// What the records page is sent.
#[derive(Clone, Debug, Serialize)]
pub struct Records {
    /// False when the server was told to keep no games.
    pub keeping: bool,
    #[serde(serialize_with = "each_row")]
    pub rows: Vec<Arc<SeatRow>>,
    /// Files this build could not read a row from.
    pub unreadable: usize,
}

fn each_row<S: serde::Serializer>(rows: &[Arc<SeatRow>], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(rows.iter().map(|r| &**r))
}

/// Rows already read, by game, with the file's size and time when they were.
#[derive(Default)]
pub struct RowCache {
    read: Mutex<HashMap<String, ((u64, u128), Vec<Arc<SeatRow>>)>>,
    /// Each list's odds, by its key.
    odds: Mutex<HashMap<String, DeckOdds>>,
}

impl RowCache {
    /// Every row, newest game first. A game's file is read once and again only
    /// if it changes.
    pub fn rows(&self, store: &GameStore, reg: &CardRegistry) -> Result<Records, String> {
        let files = store.files()?;
        let have: HashMap<String, ((u64, u128), Vec<Arc<SeatRow>>)> = {
            let read = self.read.lock().unwrap_or_else(|e| e.into_inner());
            files.iter().filter_map(|(id, stamp)|
                read.get(id).filter(|(s, _)| s == stamp).map(|hit| (id.clone(), hit.clone()))).collect()
        };
        let todo: Vec<&(String, (u64, u128))> = files.iter().filter(|(id, _)| !have.contains_key(id)).collect();
        // Reading is mostly unpacking and parsing, so it is shared out.
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4);
        let per = todo.len().div_ceil(workers).max(1);
        let fresh: Vec<(String, (u64, u128), Result<Vec<Arc<SeatRow>>, String>)> = std::thread::scope(|scope| {
            let jobs: Vec<_> = todo.chunks(per).map(|chunk| scope.spawn(move || {
                let mut cards = Cards::new(reg);
                chunk.iter().map(|(id, stamp)| {
                    let rows = store.lines(id).and_then(|(summary, body)| rows_of(&summary, &body, &mut cards))
                        .map(|rows| rows.into_iter().map(Arc::new).collect());
                    (id.clone(), *stamp, rows)
                }).collect::<Vec<_>>()
            })).collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
        });
        let mut all = have;
        let mut unreadable = 0;
        for (id, stamp, rows) in fresh {
            match rows {
                Ok(rows) => { all.insert(id, (stamp, rows)); }
                Err(_) => unreadable += 1,
            }
        }
        let mut ids: Vec<&String> = all.keys().collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let rows = ids.iter().flat_map(|id| all[*id].1.iter().cloned()).collect();
        // Games that are gone drop out with the swap.
        *self.read.lock().unwrap_or_else(|e| e.into_inner()) = all;
        Ok(Records { keeping: true, rows, unreadable })
    }

    /// The odds of the list with this key, taken from the newest game that
    /// played it.
    pub fn odds(&self, store: &GameStore, reg: &CardRegistry, key: &str) -> Result<DeckOdds, String> {
        let records = self.rows(store, reg)?;
        let row = records.rows.iter().find(|r| r.deck == key).ok_or("no kept game played that list")?;
        let (_, body) = store.lines(&row.game)?;
        #[derive(Deserialize)]
        struct Decks { decks: Vec<Vec<String>> }
        let decks: Decks = serde_json::from_str(&body).map_err(|e| format!("the saved game is damaged: {e}"))?;
        let list = decks.decks.get(usize::from(row.seat)).ok_or("the saved game is damaged")?;
        // A key is its list, so its odds are worked out once.
        if let Some(known) = self.odds.lock().unwrap_or_else(|e| e.into_inner()).get(key) { return Ok(known.clone()); }
        let odds = deck_odds(&mut Cards::new(reg), list);
        self.odds.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string(), odds.clone());
        Ok(odds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savedgame::{SavedSeat, FORMAT};
    use crate::{GameCore, SaveNote};
    use std::path::PathBuf;
    use std::sync::OnceLock;

    fn catalog() -> &'static CardRegistry {
        static REG: OnceLock<&'static CardRegistry> = OnceLock::new();
        REG.get_or_init(|| Box::leak(Box::new(arcana_cards::build_catalog())))
    }

    const W: Mask = 1;
    const U: Mask = 2;
    const B: Mask = 4;
    const R: Mask = 8;
    const G: Mask = 16;
    const C: Mask = 32;

    fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-12 }

    /// The two figures the author was given as examples, and the edges.
    #[test]
    fn the_chance_of_enough_of_a_kind_is_exact() {
        // Two of ten red sources among nine cards of sixty.
        assert!((at_least(60, 10, 9, 2) - 0.467).abs() < 5e-4, "{}", at_least(60, 10, 9, 2));
        // A second land for a kept one-lander: one draw, then two, from 23 lands in 53.
        assert!(close(at_least(53, 23, 1, 1), 23.0 / 53.0));
        assert!(close(at_least(53, 23, 2, 1), 1.0 - (30.0 * 29.0) / (53.0 * 52.0)));
        assert!(close(at_least(53, 23, 2, 0), 1.0), "nothing wanted is certain");
        assert!(close(at_least(53, 23, 2, 3), 0.0), "more than is drawn cannot be");
        assert!(close(at_least(53, 2, 9, 3), 0.0), "more than there is cannot be");
        assert!(close(at_least(7, 3, 9, 3), 1.0), "the whole deck holds them all");
    }

    /// A pip needs a land of its own that makes its color.
    #[test]
    fn each_pip_needs_its_own_land() {
        let rr = Need { pips: vec![R, R], generic: 1 };
        let met = |lands: &[(Mask, u32)]| colors_met(&mut lands.to_vec(), &rr.pips);
        assert!(!met(&[(U, 3)]), "no red at all");
        assert!(!met(&[(U, 2), (R, 1)]), "one red source for two red pips");
        assert!(met(&[(U, 1), (R, 2)]));
        assert!(met(&[(U | R, 1), (R, 1)]), "a land of two colors pays either");
        // One two-color land cannot pay both of two different pips.
        let ur = [U, R];
        assert!(!colors_met(&mut [(U | R, 1), (G, 3)], &ur));
        assert!(colors_met(&mut [(U | R, 1), (U, 1)], &ur), "the single-color land must take its pip");
        assert!(colors_met(&mut [(G, 4)], &[]), "no pips ask for nothing");
    }

    /// The colored odds against a sum written out for one case, and their
    /// bounds: never more than the land odds, and equal to them when every
    /// land makes the color.
    #[test]
    fn a_spell_on_its_curve_needs_the_lands_and_their_colors() {
        let need = Need { pips: vec![R, R], generic: 1 };
        let lands = [(R, 10), (U, 14)];
        // Nine cards: r red sources, u blue, the rest spells; at least three
        // lands with two red among them.
        let mut by_hand = 0.0;
        for r in 2..=9u32 {
            for u in 0..=(9 - r) {
                if r + u >= 3 { by_hand += choose(10, r) * choose(14, u) * choose(36, 9 - r - u); }
            }
        }
        by_hand /= choose(60, 9);
        let got = castable(60, &lands, &need, 9);
        assert!(close(got, by_hand), "{got} against {by_hand}");
        assert!(got < at_least(60, 24, 9, 3) && got < at_least(60, 10, 9, 2));
        assert!(close(castable(60, &[(R, 24)], &need, 9), at_least(60, 24, 9, 3)));
        assert!(close(castable(60, &[(U, 24)], &need, 9), 0.0));
        // Two-color lands count for either pip, and only once.
        let ur = Need { pips: vec![U, R], generic: 0 };
        let mut both = 0.0;
        for d in 0..=8u32 {
            for u in 0..=(8 - d) {
                // d duals of 4, u Islands of 10; payable with two duals, or a dual and an Island.
                if d >= 2 || (d >= 1 && u >= 1) { both += choose(4, d) * choose(10, u) * choose(46, 8 - d - u); }
            }
        }
        assert!(close(castable(60, &[(U | R, 4), (U, 10)], &ur, 8), both / choose(60, 8)));
    }

    /// What the catalog says of lands and costs.
    #[test]
    fn lands_and_costs_are_read_from_the_catalog() {
        let mut cards = Cards::new(catalog());
        let land = |cards: &mut Cards, n: &str| cards.facts(n).unwrap_or_else(|| panic!("{n}")).land;
        assert_eq!(land(&mut cards, "Forest"), Some(G));
        assert_eq!(land(&mut cards, "Steam Vents"), Some(U | R));
        assert_eq!(land(&mut cards, "Sulfur Falls"), Some(U | R));
        assert_eq!(land(&mut cards, "Mana Confluence"), Some(ANY_COLOR));
        assert_eq!(land(&mut cards, "Darksteel Citadel"), Some(bit(ManaColor::Colorless)));
        assert_eq!(land(&mut cards, "Llanowar Elves"), None, "a creature is not a land");
        let anger = cards.facts("Anger of the Gods").unwrap();
        assert_eq!(anger.need, Some(Need { pips: vec![R, R], generic: 1 }));
        assert_eq!(anger.cost.as_deref(), Some("{1}{R}{R}"));
        let charm = cards.facts("Boros Charm").unwrap();
        let mut pips = charm.need.clone().unwrap().pips;
        pips.sort();
        assert_eq!(pips, vec![W, R]);
        assert_eq!(cards.facts("Forest").unwrap().need, None, "a land has no cost to meet");
        assert!(cards.facts("No Such Card").is_none());
        // A pain land's colored abilities are not marked as mana abilities
        // (they deal damage); they are read all the same.
        assert_eq!(land(&mut cards, "Shivan Reef"), Some(U | R | C));
        assert_eq!(land(&mut cards, "Adarkar Wastes"), Some(W | U | C));
        assert_eq!(land(&mut cards, "Sulfurous Springs"), Some(B | R | C));
        assert_eq!(land(&mut cards, "Ancient Tomb"), Some(C));
        // What a land is, for a land that finds lands.
        let plains = cards.facts("Plains").unwrap();
        assert_eq!((plains.basic, plains.types, plains.finds), (true, W, None));
        let vents = cards.facts("Steam Vents").unwrap();
        assert_eq!((vents.basic, vents.types), (false, U | R));
        let strand = cards.facts("Flooded Strand").unwrap();
        assert_eq!((strand.land, strand.finds), (Some(0), Some(Finds { types: W | U, basic: false })));
        assert_eq!(cards.facts("Fabled Passage").unwrap().finds, Some(Finds { types: 0, basic: true }));
        assert_eq!(cards.facts("Maze of Ith").unwrap().finds, None);
    }

    #[test]
    fn a_search_for_a_land_is_read_from_its_text() {
        let finds = |types, basic| Some(Finds { types, basic });
        assert_eq!(finds_in_text("{T}, Pay 1 life, Sacrifice this land: Search your library for an Island or Swamp card, put it onto the battlefield, then shuffle."), finds(U | B, false));
        assert_eq!(finds_in_text("Search your library for a basic land card, put it onto the battlefield tapped, then shuffle."), finds(0, true));
        assert_eq!(finds_in_text("search your library for a basic Forest, Plains, or Island card, put it onto the battlefield tapped"), finds(W | U | G, true));
        assert_eq!(finds_in_text("Search your library for a Forest card and a Plains card, put them onto the battlefield tapped, then shuffle."), finds(W | G, false));
        // A search for some other card, and the name of a type after the search is over.
        assert_eq!(finds_in_text("{T}: Search your library for a card, put it into your hand, then shuffle."), None);
        assert_eq!(finds_in_text("Search your library for a creature card. Then sacrifice a Forest."), None);
        assert_eq!(finds_in_text("{T}: Add {G}."), None);
    }

    /// A land that finds another is a source of what it can find in the list
    /// it is in, and of nothing in a list that holds none.
    #[test]
    fn a_fetch_land_makes_what_it_can_find_in_its_list() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let mut cards = Cards::new(catalog());
        let with = lands_of(&mut cards, &list(&["Flooded Strand", "Steam Vents", "Plains", "Fabled Passage", "Mountain",
                                                "Maze of Ith", "Anger of the Gods", "Plains"]));
        assert_eq!(with.len(), 6, "{with:?}");
        // The Strand finds the Plains, and the Vents as an Island.
        assert_eq!(with["Flooded Strand"], W | U | R);
        // The Passage finds only the basics.
        assert_eq!(with["Fabled Passage"], W | R);
        assert_eq!((with["Steam Vents"], with["Plains"], with["Maze of Ith"]), (U | R, W, 0));
        let alone = lands_of(&mut cards, &list(&["Flooded Strand", "Mountain", "Forest"]));
        assert_eq!(alone["Flooded Strand"], 0, "no Plains or Island to find");

        let odds = deck_odds(&mut cards, &list(&["Flooded Strand", "Flooded Strand", "Steam Vents", "Plains", "Maze of Ith",
                                                 "Anger of the Gods"]));
        assert_eq!(odds.lands, 5);
        assert_eq!(odds.sources, vec![("W".to_string(), 3), ("U".to_string(), 3), ("R".to_string(), 3)]);
        assert_eq!(odds.no_color, vec!["Maze of Ith".to_string()]);
    }

    /// Every way to hold the lands, walked through with no stopping early.
    fn castable_plainly(cards: u32, groups: &[(Mask, u32)], need: &Need, seen: u32) -> f64 {
        fn walk(by: &[(Mask, u32)], held: &mut Vec<(Mask, u32)>, ways: f64, left: u32, others: u32, need: &Need) -> f64 {
            let Some(((mask, count), rest)) = by.split_first() else {
                let lands: u32 = held.iter().map(|h| h.1).sum();
                if lands < need.mana() || !colors_met(held, &need.pips) { return 0.0; }
                return ways * choose(others, left);
            };
            (0..=(*count).min(left)).map(|k| {
                held.push((*mask, k));
                let sum = walk(rest, held, ways * choose(*count, k), left - k, others, need);
                held.pop();
                sum
            }).sum()
        }
        let lands: u32 = groups.iter().map(|g| g.1).sum();
        walk(groups, &mut Vec::new(), 1.0, seen, cards - lands, need) / choose(cards, seen)
    }

    /// Stopping where the answer is settled changes no figure.
    #[test]
    fn the_short_walk_agrees_with_the_long_one() {
        let lands = [(W | U, 3), (U | B, 2), (B | R, 3), (R | G, 2), (G | W, 3), (W, 2), (U, 2), (B, 1), (R, 2), (G, 2),
                     (ANY_COLOR, 2), (C, 2)];
        let costs = [
            Need { pips: vec![W, U, B, R, G], generic: 0 },
            Need { pips: vec![U, U, R], generic: 1 },
            Need { pips: vec![G], generic: 4 },
            Need { pips: vec![W | U, B | R], generic: 1 },
            Need { pips: vec![C, G], generic: 0 },
        ];
        for need in &costs {
            for seen in [7, 9, 12] {
                let (short, long) = (castable(60, &lands, need, seen), castable_plainly(60, &lands, need, seen));
                assert!((short - long).abs() < 1e-9, "{need:?} in {seen}: {short} against {long}");
                assert!(short > 0.0 && short < 1.0);
            }
        }
    }

    #[test]
    fn a_list_is_the_same_deck_in_any_order_and_another_with_one_card_changed() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let a = deck_key(&list(&["Island", "Mountain", "Mountain", "Opt"]));
        assert_eq!(a, deck_key(&list(&["Mountain", "Opt", "Island", "Mountain"])));
        assert_ne!(a, deck_key(&list(&["Island", "Island", "Mountain", "Opt"])));
        assert_ne!(a, deck_key(&list(&["Island", "Mountain", "Mountain", "Opt", "Opt"])));
        assert_eq!(a.len(), 16);
        // Names that run together differently are different lists.
        assert_ne!(deck_key(&list(&["ab", "c"])), deck_key(&list(&["a", "bc"])));
    }

    fn summary(first: PlayerId, winner: Option<PlayerId>) -> Summary {
        let seat = |name: &str, human: bool| SavedSeat {
            name: name.into(), human, difficulty: (!human).then(|| "Normal".to_string()),
            deck: format!("{name}'s deck"), colors: vec!['U', 'R'], life: 20,
        };
        Summary {
            format: FORMAT, id: "0000000000001-0001".into(), ended_at: 1, commit: "abc1234".into(),
            seats: vec![seat("Robin", true), seat("The Tempest", false)],
            first, winner, reason: "life".into(), turns: 7, incomplete: None,
        }
    }

    /// A game written out by hand: seat 0, on the play, keeps three Islands and
    /// four copies of a card that costs one generic and two red, plays an
    /// Island on each of its first three turns and a Mountain on its fourth,
    /// in which the game ends.
    fn written_game() -> String {
        let list: Vec<&str> = std::iter::repeat("Island").take(14)
            .chain(std::iter::repeat("Mountain").take(10))
            .chain(std::iter::repeat("Anger of the Gods").take(36)).collect();
        // Cards: 0 Island, 1 Mountain, 2 Anger of the Gods.
        let seat = |hand: &[usize], lands: &[usize]| serde_json::json!({
            "life": 20, "library": 40, "hand": hand, "graveyard": [], "exile": [],
            "battlefield": lands.iter().enumerate()
                .map(|(i, c)| serde_json::json!({ "id": i + 1, "card": c, "marks": {} })).collect::<Vec<_>>(),
        });
        let pos = |turn: u32, active: u8, a: serde_json::Value, b: serde_json::Value| serde_json::json!({
            "turn": turn, "phase": "PrecombatMain", "step": "Main", "active": active, "seats": [a, b], "stack": [],
        });
        let foe = || seat(&[1, 1, 1, 2, 2, 2, 2], &[]);
        let positions = vec![
            /* 0 */ pos(0, 0, seat(&[0, 0, 0, 2, 2, 2, 2], &[]), foe()),
            /* 1 */ pos(1, 0, seat(&[0, 0, 0, 2, 2, 2, 2], &[]), foe()),
            /* 2 */ pos(1, 0, seat(&[0, 0, 2, 2, 2, 2], &[0]), foe()),
            /* 3 */ pos(2, 1, seat(&[0, 0, 2, 2, 2, 2], &[0]), foe()),
            /* 4 */ pos(2, 1, seat(&[0, 0, 2, 2, 2, 2], &[0]), seat(&[1, 1, 2, 2, 2, 2, 2], &[1])),
            /* 5 */ pos(3, 0, seat(&[0, 0, 2, 2, 2, 2, 2], &[0]), seat(&[1, 1, 2, 2, 2, 2, 2], &[1])),
            /* 6 */ pos(3, 0, seat(&[0, 2, 2, 2, 2, 2], &[0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2], &[1])),
            /* 7 */ pos(4, 1, seat(&[0, 2, 2, 2, 2, 2], &[0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2, 2], &[1])),
            /* 8 */ pos(5, 0, seat(&[0, 1, 2, 2, 2, 2, 2], &[0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2, 2], &[1])),
            /* 9 */ pos(5, 0, seat(&[1, 2, 2, 2, 2, 2], &[0, 0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2, 2], &[1])),
            /* 10 */ pos(6, 1, seat(&[1, 2, 2, 2, 2, 2], &[0, 0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2, 2, 2], &[1])),
            /* 11 */ pos(7, 0, seat(&[1, 2, 2, 2, 2, 2, 2], &[0, 0, 0]), seat(&[1, 1, 2, 2, 2, 2, 2, 2, 2], &[1])),
            /* 12 */ pos(7, 0, seat(&[2, 2, 2, 2, 2, 2], &[0, 0, 0, 1]), seat(&[1, 1, 2, 2, 2, 2, 2, 2, 2], &[1])),
        ];
        let mv = |at: usize, by: u8, kind: &str| serde_json::json!({ "at": at, "by": by, "kind": kind, "text": "", "legal": 1 });
        let moves = vec![
            mv(0, 0, "mulligan"), mv(0, 1, "mulligan"),
            mv(1, 0, "land"), mv(2, 0, "pass"),
            mv(3, 1, "land"), mv(4, 1, "pass"),
            mv(5, 0, "land"), mv(6, 0, "pass"),
            mv(7, 1, "pass"),
            mv(8, 0, "land"), mv(9, 0, "pass"),
            mv(10, 1, "pass"),
            mv(11, 0, "land"),
        ];
        serde_json::json!({
            "decks": [list, list], "seed": 1, "actions": [],
            "cards": [
                { "name": "Island", "is_land": true },
                { "name": "Mountain", "is_land": true },
                { "name": "Anger of the Gods", "is_land": false },
                { "name": "Scalding Tarn", "is_land": true },
            ],
            "positions": positions, "moves": moves, "end": 12,
        }).to_string()
    }

    /// The row says what the written game holds: the hand kept, the lands in
    /// play at the end of each own turn, the card stuck on colors, and the odds
    /// from the hand.
    #[test]
    fn a_row_is_read_from_the_saved_positions() {
        let rows = rows_of(&summary(0, Some(0)), &written_game(), &mut Cards::new(catalog())).unwrap();
        assert_eq!(rows.len(), 2);
        let (me, foe) = (&rows[0], &rows[1]);
        assert_eq!(me.deck, foe.deck, "both seats play the one list");
        assert_eq!((me.deck.as_str(), me.opp_deck.as_str()), (foe.opp_deck.as_str(), foe.deck.as_str()));
        assert_eq!((me.human, me.pilot_name.as_str(), me.difficulty.as_deref()), (true, "Robin", None));
        assert_eq!((foe.human, foe.difficulty.as_deref(), foe.opp_human), (false, Some("Normal"), true));
        assert_eq!((me.on_play, foe.on_play), (true, false));
        assert_eq!((me.won, foe.won), (Some(true), Some(false)));
        assert_eq!((me.build.as_str(), me.num_turns, me.reason.as_str()), ("abc1234", 7, "life"));
        assert_eq!((me.num_mulligans, me.opp_num_mulligans), (0, 0));
        assert_eq!(me.opening_hand.iter().filter(|c| *c == "Island").count(), 3);
        assert_eq!((me.opening_hand.len(), me.opening_hand_lands), (7, 3));

        let anger = |short: &str| vec![Stuck { card: "Anger of the Gods".into(), short: short.into(), in_hand: false }];
        let turn = |turn, finished, eot, held, stuck| TurnRow {
            turn, finished, lands_played: 1, eot_lands_in_play: eot, eot_lands_in_hand: held, ready: vec![], stuck,
        };
        assert_eq!(me.turns, vec![
            turn(1, true, 1, 2, vec![]),
            turn(3, true, 2, 1, vec![]),
            // Three lands and a card that costs three, with no red among them.
            turn(5, true, 3, 1, anger("R")),
            // The Mountain is one red source for two red pips. The game ends here.
            turn(7, false, 4, 0, anger("R")),
        ]);
        // With a second Mountain where an Island was, the colors are there;
        // and a card that was then cast was in hand when the main phase began.
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        game["positions"][12]["seats"][0]["battlefield"][0]["card"] = 1.into();
        game["positions"][12]["seats"][0]["hand"] = serde_json::json!([]);
        let paid = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        let last = paid[0].turns.last().unwrap();
        assert_eq!((last.stuck.len(), last.ready.clone()), (0, vec!["Anger of the Gods".to_string()]));
        // With two Mountains held at the end of the third turn, the red had
        // come: Islands were played in their place.
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        game["positions"][10]["seats"][0]["hand"] = serde_json::json!([1, 1, 2, 2, 2, 2, 2]);
        let held = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        assert_eq!(held[0].turns[2].stuck, vec![Stuck { card: "Anger of the Gods".into(), short: "R".into(), in_hand: true }]);
        assert_eq!(held[0].turns[2].eot_lands_in_hand, 2);
        // Six cards gone from the library by the end of the third turn, where
        // a card a turn would be two: the fourth land is likelier for it, and
        // the fifth, on a turn the game did not reach, is as before.
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        for p in 10..=12 { game["positions"][p]["seats"][0]["library"] = 34.into(); }
        let drew = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        let want = [1.0, 1.0, at_least(53, 21, 6, 1), at_least(53, 21, 4, 2)];
        assert!(drew[0].land_odds.iter().zip(want).all(|(a, b)| close(*a, b)), "{:?}", drew[0].land_odds);
        // Three of the six were found by lands now in the graveyard, and were
        // not drawn: the odds are those of a card a turn again.
        for p in 10..=12 { game["positions"][p]["seats"][0]["graveyard"] = serde_json::json!([3, 3, 3]); }
        let found = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        assert!(found[0].land_odds.iter().zip(&me.land_odds).all(|(a, b)| close(*a, *b)), "{:?}", found[0].land_odds);

        // A land that finds an Island or a Mountain pays for red in a list that
        // holds Mountains: two of them and two Islands cast the card.
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        for n in 0..4 { game["decks"][0][n] = "Scalding Tarn".into(); }
        game["positions"][12]["seats"][0]["battlefield"][0]["card"] = 3.into();
        game["positions"][12]["seats"][0]["battlefield"][1]["card"] = 3.into();
        let tarns = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        let last = tarns[0].turns.last().unwrap();
        assert_eq!((last.stuck.len(), last.ready.clone()), (0, vec!["Anger of the Gods".to_string()]));
        assert_ne!(tarns[0].deck, me.deck);

        // After two mulligans the cards go to the bottom one at a time; the
        // seven kept are the hand before the first of them.
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        let six = serde_json::json!({ "turn": 0, "phase": "Beginning", "step": "Untap", "active": 0, "stack": [], "seats": [
            { "life": 20, "library": 40, "hand": [0, 0, 0, 2, 2, 2], "graveyard": [], "exile": [], "battlefield": [] },
            game["positions"][0]["seats"][1].clone() ] });
        game["positions"].as_array_mut().unwrap().push(six);
        let bottom = |at: usize| serde_json::json!({ "at": at, "by": 0, "kind": "mulligan", "text": "", "legal": 1 });
        let moves = game["moves"].as_array_mut().unwrap();
        moves.insert(1, bottom(0));
        moves.insert(2, bottom(13));
        let twice = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        assert_eq!(twice[0].opening_hand.len(), 7, "{:?}", twice[0].opening_hand);
        // The other seat's turns are its own: one Mountain, played on its first.
        assert_eq!(foe.turns.iter().map(|t| (t.turn, t.lands_played, t.eot_lands_in_play, t.finished))
            .collect::<Vec<_>>(), vec![(2, 1, 1, true), (4, 0, 1, true), (6, 0, 1, true)]);
        assert!(foe.turns.iter().all(|t| t.stuck.is_empty() && t.ready.is_empty()), "one land pays for no three-drop");
        assert_eq!(foe.turns.iter().map(|t| t.eot_lands_in_hand).collect::<Vec<_>>(), vec![2, 2, 2]);

        // Three lands kept: the second and third land are certain. The fourth
        // needs one of 21 lands among 53 unseen cards in three draws on the
        // play, the fifth two in four.
        let want = [1.0, 1.0, at_least(53, 21, 3, 1), at_least(53, 21, 4, 2)];
        assert!(me.land_odds.iter().zip(want).all(|(a, b)| close(*a, b)), "{:?}", me.land_odds);
        // The other seat kept three Mountains and draws first.
        let want = [1.0, 1.0, at_least(53, 21, 4, 1), at_least(53, 21, 5, 2)];
        assert!(foe.land_odds.iter().zip(want).all(|(a, b)| close(*a, b)), "{:?}", foe.land_odds);
    }

    /// A turn is whose the position says it is, not whose it would be by
    /// taking turns: with the written game's second turn made an extra turn of
    /// the first seat, that seat has five turns and the other two.
    #[test]
    fn an_extra_turn_is_its_takers() {
        let mut game: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        for p in [3, 4] { game["positions"][p]["active"] = 0.into(); }
        let rows = rows_of(&summary(0, Some(0)), &game.to_string(), &mut Cards::new(catalog())).unwrap();
        let turns = |seat: usize| rows[seat].turns.iter().map(|t| (t.turn, t.eot_lands_in_play)).collect::<Vec<_>>();
        assert_eq!(turns(0), vec![(1, 1), (2, 1), (3, 2), (5, 3), (7, 4)]);
        assert_eq!(turns(1), vec![(4, 1), (6, 1)]);
    }

    /// A file that does not hold what a row needs is refused, not read wrongly.
    #[test]
    fn a_damaged_game_gives_no_row() {
        let mut cards = Cards::new(catalog());
        let whole: serde_json::Value = serde_json::from_str(&written_game()).unwrap();
        let broken = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut v = whole.clone();
            change(&mut v);
            v.to_string()
        };
        assert!(rows_of(&summary(0, None), "{", &mut cards).is_err());
        assert!(rows_of(&summary(0, None), &broken(&|v| v["end"] = 99.into()), &mut cards).is_err());
        assert!(rows_of(&summary(0, None), &broken(&|v| v["moves"][3]["at"] = 99.into()), &mut cards).is_err());
        assert!(rows_of(&summary(0, None), &broken(&|v| v["positions"][5]["seats"][0]["hand"][0] = 7.into()), &mut cards).is_err());
        assert!(rows_of(&summary(0, None), &broken(&|v| { v["decks"].as_array_mut().unwrap().pop(); }), &mut cards).is_err());
        // A draw is neither seat's win.
        let rows = rows_of(&summary(1, None), &written_game(), &mut cards).unwrap();
        assert_eq!((rows[0].won, rows[1].won, rows[0].on_play), (None, None, false));
    }

    /// What the list entails: the land odds are the plain ones, each colored
    /// spell is on its curve less often than its lands are, and the worst comes
    /// first.
    #[test]
    fn a_lists_odds_need_no_games() {
        let list: Vec<String> = [("Island", 14), ("Mountain", 10), ("Anger of the Gods", 4), ("Opt", 4),
                                 ("Lightning Bolt", 28)]
            .iter().flat_map(|(n, c)| std::iter::repeat(n.to_string()).take(*c)).collect();
        let odds = deck_odds(&mut Cards::new(catalog()), &list);
        assert_eq!((odds.cards, odds.lands, odds.unknown.len()), (60, 24, 0));
        assert_eq!(odds.sources, vec![("U".to_string(), 14), ("R".to_string(), 10)]);
        assert_eq!(odds.land_by_turn.iter().map(|l| l.turn).collect::<Vec<_>>(), vec![2, 3, 4, 5]);
        let third = &odds.land_by_turn[1];
        assert!(close(third.on_play, at_least(60, 24, 9, 3)) && close(third.on_draw, at_least(60, 24, 10, 3)));
        assert!(third.on_draw > third.on_play);

        let spell = |n: &str| odds.spells.iter().find(|s| s.name == n).unwrap_or_else(|| panic!("{n}"));
        let anger = spell("Anger of the Gods");
        assert_eq!((anger.turn, anger.copies, anger.cost.as_str()), (3, 4, "{1}{R}{R}"));
        assert!(close(anger.lands[0], at_least(60, 24, 9, 3)));
        assert!(close(anger.castable[0], castable(60, &[(R, 10), (U, 14)], &Need { pips: vec![R, R], generic: 1 }, 9)));
        assert!(anger.castable[0] < 0.47 && anger.castable[1] > anger.castable[0], "{:?}", anger.castable);
        // With one Anger in hand, the other eight cards seen are from the other 59.
        let rr = Need { pips: vec![R, R], generic: 1 };
        assert!(close(anger.colors_given[0], castable(59, &[(R, 10), (U, 14)], &rr, 8) / at_least(59, 24, 8, 3)));
        assert!(close(anger.colors_given[1], castable(59, &[(R, 10), (U, 14)], &rr, 9) / at_least(59, 24, 9, 3)));
        assert!(anger.colors_given[0] < anger.castable[0] / anger.lands[0], "a card held is a card that is no land");
        assert!(odds.no_color.is_empty());
        // One blue of fourteen sources by turn one, on the play: seven cards.
        let opt = spell("Opt");
        assert!(close(opt.castable[0], at_least(60, 14, 7, 1)), "{:?}", opt.castable);
        assert_eq!(odds.spells[0].name, "Anger of the Gods", "the spell colors cost most comes first");
        assert!(odds.spells.iter().all(|s| s.castable[0] <= s.lands[0] + 1e-12));
        assert_eq!(odds.list.iter().map(|(_, c)| c).sum::<u32>(), 60);

        let with_unknown = deck_odds(&mut Cards::new(catalog()), &["Island".to_string(), "No Such Card".to_string()]);
        assert_eq!(with_unknown.unknown, vec!["No Such Card".to_string()]);
    }

    /// A game given up before a card was played still reads: no turn before
    /// the first, and none of them finished.
    #[test]
    fn a_game_conceded_at_once_has_no_finished_turn() {
        let dir = scratch("conceded");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let id = played(&store, 13, 0, true);
        let records = RowCache::default().rows(&store, catalog()).unwrap();
        assert_eq!((records.rows.len(), records.unreadable), (2, 0));
        for row in &records.rows {
            assert_eq!((&row.game, row.reason.as_str(), row.won), (&id, "conceded", Some(row.seat == 1)));
            assert_eq!(row.opening_hand.len(), 7);
            assert!(row.turns.len() <= 1 && row.turns.iter().all(|t| t.turn == 1 && !t.finished), "{:?}", row.turns);
            assert_eq!(row.land_odds.len(), 4);
        }
        // The seat to play is in its first turn; the other has had none.
        assert_eq!(records.rows.iter().map(|r| r.turns.len()).collect::<Vec<_>>(), vec![1, 0]);
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("arcana-rows-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Scratch(dir)
    }

    /// Play a game through the server's own core, the player taking `mulligans`
    /// first, or conceding at the first chance, and return the id it was saved
    /// under.
    fn played(store: &Arc<GameStore>, seed: u64, mulligans: usize, concede: bool) -> String {
        let deck = arcana_ai::deckeval::sample_deck(catalog(), crate::DECK_SEED);
        let cfg: crate::MatchConfig = serde_json::from_value(serde_json::json!({
            "seats": [
                { "kind": "Local", "profile": { "name": "Robin" }, "deck": deck,
                  "identity": { "name": "My Pile", "colors": 0, "portrait": null, "archetype": "" } },
                { "kind": "Bot", "profile": { "name": "The Cleric" }, "deck": deck, "difficulty": "Easy" },
            ],
            "first_player": { "kind": "Seat", "index": 0 }, "seed": seed,
        })).unwrap();
        let mut core = GameCore::from_match_config(catalog(), &cfg).unwrap();
        core.keep_in(store.clone());
        let mut st = core.snapshot();
        let mut taken = 0;
        for _ in 0..3000 {
            if st.view.game_over.is_some() {
                let Some(SaveNote::Id(id)) = st.saved.clone() else { panic!("not saved: {:?}", st.saved) };
                return id;
            }
            if let Some(owed) = st.bottom {
                let ids = st.view.players[0].hand.iter().take(owed as usize).map(|c| c.id).collect();
                st = core.bottom_cards(ids).expect("a bottomed hand applies");
                continue;
            }
            let legal = &st.view.legal;
            if let Some(a) = legal.iter().find(|a| concede && a.label == "Concede") {
                st = core.apply_index(a.index).expect("a listed action applies");
                continue;
            }
            let pick = |start: &str| legal.iter().find(|a| a.label.starts_with(start) && a.label != "Attack with nothing");
            let first = if taken < mulligans { taken += 1; "Mulligan" } else { "Keep" };
            let a = [first, "Play ", "Attack with", "Cast "].iter().find_map(|s| pick(s))
                .or_else(|| pick("Pass"))
                .or_else(|| legal.iter().find(|a| a.label != "Concede"))
                .expect("something to do").index;
            st = core.apply_index(a).expect("a listed action applies");
        }
        panic!("the game did not end");
    }

    /// Rows from games the server played and saved itself, checked against the
    /// saved game read whole.
    #[test]
    fn rows_of_played_games_agree_with_the_games() {
        let dir = scratch("played");
        let store = Arc::new(GameStore::new(Some(dir.0.clone())));
        let (kept, mulled) = (played(&store, 11, 0, false), played(&store, 12, 1, false));
        let cache = RowCache::default();
        let records = cache.rows(&store, catalog()).unwrap();
        assert_eq!((records.keeping, records.rows.len(), records.unreadable), (true, 4, 0));
        // Newest game first, the player's seat first within a game.
        assert!(records.rows[0].game >= records.rows[2].game);
        for id in [&kept, &mulled] {
            let (summary, game) = store.open(id).unwrap();
            let rows: Vec<&Arc<SeatRow>> = records.rows.iter().filter(|r| &r.game == id).collect();
            assert_eq!(rows.iter().map(|r| r.seat).collect::<Vec<_>>(), vec![0, 1]);
            for row in rows {
                let seat = usize::from(row.seat);
                assert_eq!(row.deck, deck_key(&game.decks[seat]));
                assert_eq!(row.won, summary.winner.map(|w| w == row.seat));
                assert_eq!((row.human, row.on_play), (seat == 0, seat == 0));
                assert_eq!(row.opening_hand.len(), 7, "the seven that were kept");
                assert!(!row.turns.is_empty() && row.turns.len() <= TURNS);
                // This deck has no way to a land but the land drop, so the
                // lands in play are the drops made.
                let mut lands = 0;
                for (n, t) in row.turns.iter().enumerate() {
                    assert!(t.lands_played <= 1, "{t:?}");
                    lands += t.lands_played;
                    assert_eq!(t.eot_lands_in_play, lands, "own turn {} of {id}", n + 1);
                    assert!(t.finished || n + 1 == row.turns.len(), "only the last can be unfinished");
                    // The player here plays a land whenever one is offered.
                    if seat == 0 && t.finished { assert!(t.lands_played == 1 || t.eot_lands_in_hand == 0, "{t:?}"); }
                    assert!(t.ready.iter().all(|c| !t.stuck.iter().any(|s| &s.card == c)), "{t:?}");
                }
                assert!(row.turns.windows(2).all(|w| w[0].turn < w[1].turn));
                assert_eq!(row.turns[0].turn, if row.on_play { 1 } else { 2 });
                assert_eq!(row.land_odds.len(), 4);
                assert!(row.land_odds.iter().all(|p| (0.0..=1.0).contains(p)));
                // With n lands kept the first n drops are certain.
                for (i, turn) in LAND_TURNS.enumerate() {
                    assert_eq!(close(row.land_odds[i], 1.0), row.opening_hand_lands >= turn, "{row:?}");
                }
            }
        }
        let me = |id: &str| records.rows.iter().find(|r| r.game == id && r.seat == 0).unwrap().clone();
        assert_eq!((me(&kept).num_mulligans, me(&kept).pilot_name.as_str()), (0, "Robin"));
        // One mulligan: seven were kept and one of them went to the bottom.
        let m = me(&mulled);
        assert_eq!(m.num_mulligans, 1);
        let lands_in_seven = m.opening_hand.iter()
            .filter(|n| catalog().get_by_str(n).is_some_and(|d| d.base_characteristics.is_land())).count() as u32;
        assert!(m.opening_hand_lands <= lands_in_seven && lands_in_seven <= m.opening_hand_lands + 1);
        assert_eq!(records.rows.iter().find(|r| r.game == mulled && r.seat == 1).unwrap().opp_num_mulligans, 1);

        // The odds are those of the list the newest game played.
        let odds = cache.odds(&store, catalog(), &m.deck).unwrap();
        let (_, game) = store.open(&mulled).unwrap();
        assert_eq!((odds.cards as usize, odds.unknown.len()), (game.decks[0].len(), 0));
        assert!(cache.odds(&store, catalog(), "0000000000000000").is_err());

        // A game that is deleted leaves, and a file that is no game is counted.
        store.delete(&kept).unwrap();
        std::fs::write(dir.0.join("0000000000002-0002.json.gz"), b"not a game").unwrap();
        let after = cache.rows(&store, catalog()).unwrap();
        assert_eq!((after.rows.len(), after.unreadable), (2, 1));
        assert!(after.rows.iter().all(|r| r.game == mulled));
        // The rows of a file that has not changed are the ones read before.
        assert!(Arc::ptr_eq(&after.rows[0], records.rows.iter().find(|r| r.game == mulled && r.seat == 0).unwrap()));
    }
}
