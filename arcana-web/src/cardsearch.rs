// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The deckbuilder's card search: one line of text, read in the part of
//! Scryfall's search syntax the catalog can answer (`t:goblin r:rare mv<=2`),
//! beside the color buttons and the land button.
//!
//! The catalog knows a card's rules. Three things a deckbuilder filters by are
//! facts about its printing and are kept in `data/card-facts.tsv`: its rarity,
//! its color identity, and the mana a land makes. A card with no row there is
//! found by everything else and by no rarity.

use std::collections::HashMap;
use std::sync::OnceLock;

use arcana_core::catalog::{self, CardInfo, CardQuery};
use arcana_core::registry::CardRegistry;
use serde::{Deserialize, Serialize};

const FACTS: &str = include_str!("../data/card-facts.tsv");

const WUBRG: u8 = 0b1_1111;
/// The sixth button: no color at all.
const COLORLESS: u8 = 0b10_0000;

/// A set of colors as bits, from letters; `C` is the colorless bit.
fn color_bits(letters: impl IntoIterator<Item = char>) -> Option<u8> {
    let mut bits = 0;
    for l in letters {
        bits |= match l.to_ascii_uppercase() {
            'W' => 1, 'U' => 2, 'B' => 4, 'R' => 8, 'G' => 16, 'C' => COLORLESS,
            _ => return None,
        };
    }
    Some(bits)
}

/// Rarities in Scryfall's order, so `r>=rare` means what it does there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rarity { Common, Uncommon, Rare, Special, Mythic, Bonus }

impl Rarity {
    fn read(s: &str) -> Option<Rarity> {
        Some(match s {
            "c" | "common" => Rarity::Common,
            "u" | "uncommon" => Rarity::Uncommon,
            "r" | "rare" => Rarity::Rare,
            "s" | "special" => Rarity::Special,
            "m" | "mythic" => Rarity::Mythic,
            "b" | "bonus" => Rarity::Bonus,
            _ => return None,
        })
    }
}

/// What the table says of one card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub rarity: Rarity,
    /// Color identity, as color bits.
    pub identity: u8,
    /// The mana a land makes, as color bits with the colorless bit; 0 for a
    /// card that is not a land.
    pub makes: u8,
}

/// One row of the table: name, rarity, identity, mana made; `-` for none.
fn read_fact(line: &str) -> Option<(&str, Facts)> {
    let mut cells = line.split('\t');
    let (name, rarity, identity, makes) = (cells.next()?, cells.next()?, cells.next()?, cells.next()?);
    let colors = |cell: &str| if cell == "-" { Some(0) } else { color_bits(cell.chars()) };
    Some((name, Facts { rarity: Rarity::read(rarity)?, identity: colors(identity)?, makes: colors(makes)? }))
}

/// The table, by card name.
pub fn facts() -> &'static HashMap<&'static str, Facts> {
    static TABLE: OnceLock<HashMap<&'static str, Facts>> = OnceLock::new();
    TABLE.get_or_init(|| FACTS.lines().filter(|l| !l.starts_with('#')).filter_map(read_fact).collect())
}

// ---- the search line ---------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmp { Has, Eq, Ne, Lt, Le, Gt, Ge }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Colors { Set(u8), Several }

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number { ManaValue, Power, Toughness, Loyalty }

/// One filter of a search line.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Name(String),
    Type(String),
    Keyword(String),
    Color(Cmp, Colors),
    Identity(Cmp, Colors),
    Number(Number, Cmp, i64),
    Rarity(Cmp, Rarity),
}

/// A search line, read.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Not(Box<Expr>),
    Is(Term),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok { Open, Close, Not, Or, Atom { key: Option<(String, Cmp)>, value: String } }

const KEYS: &str = "name, t, c, id, mv, pow, tou, loy, r and kw";

/// Split a line into its parts. Quotes keep spaces together (`t:"elf warrior"`);
/// a filter is a key, a comparison and a value with no space between them.
fn lex(text: &str) -> Vec<Tok> {
    let chars: Vec<char> = text.chars().collect();
    let (mut toks, mut i) = (Vec::new(), 0);
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() { i += 1; continue; }
        if c == '(' { toks.push(Tok::Open); i += 1; continue; }
        if c == ')' { toks.push(Tok::Close); i += 1; continue; }
        if c == '-' && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) { toks.push(Tok::Not); i += 1; continue; }
        // One atom: up to a space or a bracket outside quotes. `bare` is what
        // stood before the first quote, where a key can be.
        let (mut whole, mut bare, mut quoted, mut any_quote) = (String::new(), None, false, false);
        while i < chars.len() {
            let c = chars[i];
            if c == '"' {
                if !any_quote { bare = Some(whole.len()); }
                any_quote = true; quoted = !quoted; i += 1; continue;
            }
            if !quoted && (c.is_whitespace() || c == '(' || c == ')') { break; }
            whole.push(c); i += 1;
        }
        let bare = bare.unwrap_or(whole.len());
        let key_len = whole.chars().take_while(|c| c.is_ascii_alphabetic()).count();
        let op = [("!=", Cmp::Ne), ("<=", Cmp::Le), (">=", Cmp::Ge), (":", Cmp::Has), ("=", Cmp::Eq), ("<", Cmp::Lt), (">", Cmp::Gt)]
            .into_iter().find(|(s, _)| whole[key_len..].starts_with(s) && key_len + s.len() <= bare);
        match op {
            Some((s, cmp)) if key_len > 0 && whole.len() > key_len + s.len() => toks.push(Tok::Atom {
                key: Some((whole[..key_len].to_ascii_lowercase(), cmp)),
                value: whole[key_len + s.len()..].to_string(),
            }),
            _ if !any_quote && whole.eq_ignore_ascii_case("or") => toks.push(Tok::Or),
            _ if !any_quote && whole.eq_ignore_ascii_case("and") => {}
            _ => toks.push(Tok::Atom { key: None, value: whole }),
        }
    }
    toks
}

fn colors_of(key: &str, value: &str) -> Result<Colors, String> {
    let v = value.to_ascii_lowercase();
    Ok(match v.as_str() {
        "c" | "colorless" => Colors::Set(0),
        "m" | "multi" | "multicolor" | "multicolored" | "gold" => Colors::Several,
        "white" => Colors::Set(1), "blue" => Colors::Set(2), "black" => Colors::Set(4),
        "red" => Colors::Set(8), "green" => Colors::Set(16),
        _ => match color_bits(v.chars()).filter(|b| b & COLORLESS == 0 && *b != 0) {
            Some(bits) => Colors::Set(bits),
            None => return Err(format!("`{key}` takes colors, as in {key}:r or {key}:uw; {key}:c is colorless and {key}:m more than one color.")),
        },
    })
}

fn term(key: &str, cmp: Cmp, value: &str) -> Result<Term, String> {
    let text_only = |what: &str| if matches!(cmp, Cmp::Has | Cmp::Eq) { Ok(value.to_lowercase()) }
        else { Err(format!("`{key}` takes a colon, as in {key}:{what}.")) };
    let number = |which| value.parse::<i64>().map(|n| Term::Number(which, cmp, n))
        .map_err(|_| format!("`{key}` takes a number, as in {key}<=3."));
    match key {
        "name" | "n" => Ok(Term::Name(text_only("bolt")?)),
        "t" | "type" => Ok(Term::Type(text_only("goblin")?)),
        "kw" | "keyword" => Ok(Term::Keyword(text_only("flying")?)),
        "c" | "color" | "colors" => {
            let colors = colors_of(key, value)?;
            if colors == Colors::Several && !matches!(cmp, Cmp::Has | Cmp::Eq | Cmp::Ne) {
                return Err(format!("`{key}:m` takes a colon."));
            }
            Ok(Term::Color(cmp, colors))
        }
        "id" | "identity" | "ci" => {
            let colors = colors_of(key, value)?;
            if colors == Colors::Several && !matches!(cmp, Cmp::Has | Cmp::Eq | Cmp::Ne) {
                return Err(format!("`{key}:m` takes a colon."));
            }
            Ok(Term::Identity(cmp, colors))
        }
        "mv" | "cmc" | "manavalue" => number(Number::ManaValue),
        "pow" | "power" => number(Number::Power),
        "tou" | "toughness" => number(Number::Toughness),
        "loy" | "loyalty" => number(Number::Loyalty),
        "r" | "rarity" => Rarity::read(&value.to_ascii_lowercase()).map(|r| Term::Rarity(cmp, r))
            .ok_or_else(|| format!("`{key}` takes common, uncommon, rare or mythic, as in {key}:rare.")),
        _ => Err(format!("Arcana has no filter `{key}`. It has {KEYS}.")),
    }
}

/// How deep brackets and `-` may nest, counted together. Reading a line,
/// matching a card against it and dropping it each recurse once a level, and
/// a stack that overflows ends the whole server, whoever sent the line.
const MAX_NESTING: usize = 64;

struct Parser { toks: Vec<Tok>, at: usize, depth: usize }

impl Parser {
    /// What stands inside a `(` or after a `-`, one level down.
    fn nested(&mut self, read: fn(&mut Self) -> Result<Expr, String>) -> Result<Expr, String> {
        if self.depth == MAX_NESTING {
            return Err(format!("Brackets and `-` nest at most {MAX_NESTING} deep."));
        }
        self.depth += 1;
        let inner = read(self);
        self.depth -= 1;
        inner
    }

    fn either(&mut self) -> Result<Expr, String> {
        let mut sides = vec![self.all()?];
        while self.toks.get(self.at) == Some(&Tok::Or) {
            self.at += 1;
            sides.push(self.all()?);
        }
        if sides.iter().any(|s| *s == Expr::All(Vec::new())) && sides.len() > 1 {
            return Err("`or` takes a filter on each side.".into());
        }
        Ok(if sides.len() == 1 { sides.remove(0) } else { Expr::Any(sides) })
    }

    fn all(&mut self) -> Result<Expr, String> {
        let mut parts = Vec::new();
        while !matches!(self.toks.get(self.at), None | Some(Tok::Or | Tok::Close)) {
            parts.push(self.one()?);
        }
        Ok(if parts.len() == 1 { parts.remove(0) } else { Expr::All(parts) })
    }

    fn one(&mut self) -> Result<Expr, String> {
        let tok = self.toks.get(self.at).cloned();
        self.at += 1;
        match tok {
            Some(Tok::Not) => match self.toks.get(self.at) {
                None | Some(Tok::Or | Tok::Close) => Err("`-` takes a filter after it, as in -t:land.".into()),
                _ => Ok(Expr::Not(Box::new(self.nested(Self::one)?))),
            },
            Some(Tok::Open) => {
                let inner = self.nested(Self::either)?;
                if self.toks.get(self.at) != Some(&Tok::Close) { return Err("A `(` is never closed.".into()); }
                self.at += 1;
                Ok(inner)
            }
            Some(Tok::Atom { key: Some((key, cmp)), value }) => Ok(Expr::Is(term(&key, cmp, &value)?)),
            Some(Tok::Atom { key: None, value }) => Ok(Expr::Is(Term::Name(value.to_lowercase()))),
            _ => Err("The search could not be read.".into()),
        }
    }
}

/// Read a search line. An empty line finds every card; a line that cannot be
/// read says why, in words for the page.
pub fn parse(text: &str) -> Result<Expr, String> {
    let mut p = Parser { toks: lex(text), at: 0, depth: 0 };
    let expr = p.either()?;
    match p.toks.get(p.at) {
        None => Ok(expr),
        Some(Tok::Close) => Err("A `)` has no `(` before it.".into()),
        Some(_) => Err("The search could not be read.".into()),
    }
}

fn compare<T: PartialOrd>(have: T, cmp: Cmp, want: T) -> bool {
    match cmp {
        Cmp::Has | Cmp::Eq => have == want,
        Cmp::Ne => have != want,
        Cmp::Lt => have < want,
        Cmp::Le => have <= want,
        Cmp::Gt => have > want,
        Cmp::Ge => have >= want,
    }
}

/// Sets of colors compare as sets: `<=` is "within", `>=` is "at least".
fn compare_colors(have: u8, cmp: Cmp, want: Colors, has: Cmp) -> bool {
    let want = match want {
        Colors::Several => return (have.count_ones() >= 2) != (cmp == Cmp::Ne),
        Colors::Set(bits) => bits,
    };
    let (within, holds) = (have & !want == 0, want & !have == 0);
    match if cmp == Cmp::Has { has } else { cmp } {
        // "c:c": colorless is no color, not every card.
        Cmp::Has | Cmp::Ge if want == 0 => have == 0,
        Cmp::Has | Cmp::Ge => holds,
        Cmp::Eq => have == want,
        Cmp::Ne => have != want,
        Cmp::Le => within,
        Cmp::Lt => within && have != want,
        Cmp::Gt => holds && have != want,
    }
}

impl Expr {
    /// Whether a card is found. `facts` is its row in the table, if it has one.
    pub fn matches(&self, card: &CardInfo, facts: Option<&Facts>) -> bool {
        match self {
            Expr::All(parts) => parts.iter().all(|p| p.matches(card, facts)),
            Expr::Any(parts) => parts.iter().any(|p| p.matches(card, facts)),
            Expr::Not(inner) => !inner.matches(card, facts),
            Expr::Is(term) => {
                let colors = color_bits(card.colors.iter().copied()).unwrap_or(0);
                match term {
                    Term::Name(text) => card.name.to_lowercase().contains(text),
                    Term::Type(text) => card.type_line.to_lowercase().contains(text),
                    Term::Keyword(text) => card.keywords.iter().any(|k| k.to_lowercase() == *text),
                    // As Scryfall reads them: c:rg is at least red and green,
                    // id:rg is what fits a red and green deck.
                    Term::Color(cmp, want) => compare_colors(colors, *cmp, *want, Cmp::Ge),
                    Term::Identity(cmp, want) => compare_colors(facts.map_or(colors, |f| f.identity), *cmp, *want, Cmp::Le),
                    Term::Number(which, cmp, want) => match which {
                        Number::ManaValue => Some(i64::from(card.mana_value)),
                        Number::Power => card.power.map(i64::from),
                        Number::Toughness => card.toughness.map(i64::from),
                        Number::Loyalty => card.loyalty.map(i64::from),
                    }.is_some_and(|have| compare(have, *cmp, *want)),
                    Term::Rarity(cmp, want) => facts.is_some_and(|f| compare(f.rarity, *cmp, *want)),
                }
            }
        }
    }
}

// ---- the request ---------------------------------------------------------------

/// What the deckbuilder asks: the line, the color buttons that are down (`C`
/// is colorless), and whether the land button is.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CardSearch {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub colors: Vec<char>,
    #[serde(default)]
    pub lands: bool,
    pub limit: Option<usize>,
}

/// The cards found, in the deckbuilder's order, and how many there were
/// before the cap.
#[derive(Clone, Debug, Serialize)]
pub struct Found {
    pub cards: Vec<CardInfo>,
    pub total: usize,
}

/// The buttons. A color button finds cards of that color, and the colorless
/// one cards of none. With the land button down only lands are found, and a
/// color button then means the mana a land makes.
fn buttons(card: &CardInfo, facts: Option<&Facts>, colors: u8, lands: bool) -> bool {
    if lands && !card.is_land { return false; }
    if colors == 0 { return true; }
    let have = if lands { facts.map_or(0, |f| f.makes) & WUBRG } else { color_bits(card.colors.iter().copied()).unwrap_or(0) };
    have & colors != 0 || (have == 0 && colors & COLORLESS != 0)
}

/// Search the catalog. `Err` is a line that could not be read, or a color
/// button that is no color.
pub fn find(registry: &CardRegistry, asked: &CardSearch) -> Result<Found, String> {
    let expr = parse(&asked.q)?;
    let colors = color_bits(asked.colors.iter().copied()).ok_or("The colors are W, U, B, R, G and C.")?;
    let table = facts();
    let mut cards: Vec<CardInfo> = catalog::query(registry, &CardQuery::default()).into_iter()
        .filter(|c| {
            let f = table.get(c.name.as_str());
            buttons(c, f, colors, asked.lands) && expr.matches(c, f)
        })
        .collect();
    let total = cards.len();
    cards.truncate(asked.limit.unwrap_or(200));
    Ok(Found { cards, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> &'static CardRegistry {
        thread_local! { static REG: &'static CardRegistry = Box::leak(Box::new(arcana_cards::build_catalog())); }
        REG.with(|r| *r)
    }

    fn names(q: &str, colors: &str, lands: bool) -> Vec<String> {
        let asked = CardSearch { q: q.into(), colors: colors.chars().collect(), lands, limit: Some(100_000) };
        find(catalog(), &asked).unwrap_or_else(|e| panic!("{q}: {e}")).cards.into_iter().map(|c| c.name).collect()
    }

    fn all(q: &str) -> Vec<CardInfo> {
        find(catalog(), &CardSearch { q: q.into(), limit: Some(100_000), ..Default::default() })
            .unwrap_or_else(|e| panic!("{q}: {e}")).cards
    }

    /// Brackets and `-` count together, and what stands side by side does not
    /// add up.
    #[test]
    fn a_line_nests_only_so_deep() {
        for (open, close, levels) in [("(", ")", 1), ("-", "", 1), ("-(", ")", 2)] {
            let line = |n: usize| format!("{}elf{}", open.repeat(n), close.repeat(n));
            let most = MAX_NESTING / levels;
            assert!(parse(&line(most)).is_ok(), "{open} {most} times");
            for n in [most + 1, 50_000] {
                let why = parse(&line(n)).expect_err("too deep");
                assert!(why.contains("nest at most 64 deep"), "{open} {n} times: {why}");
            }
        }
        assert!(parse(&"(elf) -goblin ".repeat(1_000)).is_ok());
    }

    #[test]
    fn a_line_is_read_as_scryfall_reads_it() {
        use Expr::*;
        let name = |s: &str| Is(Term::Name(s.into()));
        assert_eq!(parse(""), Ok(All(vec![])));
        assert_eq!(parse("Lightning  bolt"), Ok(All(vec![name("lightning"), name("bolt")])));
        assert_eq!(parse("\"lightning bolt\""), Ok(name("lightning bolt")));
        assert_eq!(parse("t:\"elf warrior\" mv<=2"),
            Ok(All(vec![Is(Term::Type("elf warrior".into())), Is(Term::Number(Number::ManaValue, Cmp::Le, 2))])));
        assert_eq!(parse("-t:land (r:rare OR rarity>=m)"), Ok(All(vec![
            Not(Box::new(Is(Term::Type("land".into())))),
            Any(vec![Is(Term::Rarity(Cmp::Has, Rarity::Rare)), Is(Term::Rarity(Cmp::Ge, Rarity::Mythic))]),
        ])));
        assert_eq!(parse("c:uw id<=rg c:m"), Ok(All(vec![
            Is(Term::Color(Cmp::Has, Colors::Set(3))), Is(Term::Identity(Cmp::Le, Colors::Set(24))),
            Is(Term::Color(Cmp::Has, Colors::Several)),
        ])));
        // A colon in a name is a name, and a hyphen inside a word is no "not".
        assert_eq!(parse("Protection: Red"), Ok(All(vec![name("protection:"), name("red")])));
        assert_eq!(parse("al-abara"), Ok(name("al-abara")));
    }

    #[test]
    fn a_line_that_cannot_be_read_says_why() {
        for (line, part) in [
            ("o:flying", "no filter `o`"), ("mv<=two", "takes a number"), ("r:shiny", "takes common"),
            ("c:purple", "takes colors"), ("(t:elf", "never closed"), ("t:elf)", "no `(`"),
            ("t:elf or", "each side"), ("or t:elf", "each side"), ("t>goblin", "takes a colon"), ("(t:elf -)", "takes a filter after it"),
        ] {
            let said = parse(line).expect_err(line);
            assert!(said.contains(part), "{line}: {said}");
        }
        assert!(find(catalog(), &CardSearch { colors: vec!['X'], ..Default::default() }).is_err());
    }

    #[test]
    fn the_table_reads_and_covers_the_catalog() {
        let rows = FACTS.lines().filter(|l| !l.starts_with('#')).count();
        assert_eq!(facts().len(), rows, "every row of card-facts.tsv reads, and no name is there twice");
        let reg = catalog();
        let all = catalog::query(reg, &CardQuery::default());
        let with = all.iter().filter(|c| facts().contains_key(c.name.as_str())).count();
        // Not every card: newly landed cards have no row until the table is
        // made again, and are then found by everything but rarity.
        assert!(with * 100 >= all.len() * 95, "{with} of {} cards have a row", all.len());
        let fact = |name: &str| *facts().get(name).unwrap_or_else(|| panic!("{name} has no row"));
        assert_eq!(fact("Stomping Ground"), Facts { rarity: Rarity::Rare, identity: 24, makes: 24 });
        assert_eq!(fact("Command Tower").makes, WUBRG);
        assert_eq!(fact("Mountain").makes, 8);
        assert_eq!(fact("Goblin Guide"), Facts { rarity: Rarity::Rare, identity: 8, makes: 0 });
    }

    #[test]
    fn filters_find_what_they_say() {
        let total = all("").len();
        assert_eq!(total, catalog().len());
        let goblins = all("t:goblin mv<=2 c:r");
        assert!(goblins.len() > 20 && goblins.iter().all(|c| c.type_line.contains("Goblin") && c.mana_value <= 2 && c.colors.contains(&'R')));
        assert!(goblins.iter().any(|c| c.name == "Goblin Guide"));
        // Rarity comes from the table; a rarity and its complement split the cards that have a row.
        let rare = all("r:rare t:goblin");
        assert!(rare.iter().any(|c| c.name == "Goblin Guide") && rare.iter().all(|c| facts()[c.name.as_str()].rarity == Rarity::Rare));
        let rowed = all("r>=common").len();
        assert_eq!(rowed, all("").iter().filter(|c| facts().contains_key(c.name.as_str())).count());
        assert_eq!(all("r<rare").len() + all("r>=rare").len(), rowed);
        assert_eq!(all("t:creature").len() + all("-t:creature").len(), total);
        assert_eq!(all("t:elf or t:goblin").len(), all("t:elf").len() + all("t:goblin").len() - all("t:elf t:goblin").len());
        // Colors: at least, exactly, within, none, several.
        assert!(all("c:uw").iter().all(|c| c.colors.contains(&'U') && c.colors.contains(&'W')));
        assert!(all("c=uw").iter().all(|c| c.colors == ['U', 'W']));
        assert!(all("c<=uw t:creature").iter().all(|c| c.colors.iter().all(|l| "UW".contains(*l))));
        assert!(all("c:c").iter().all(|c| c.colors.is_empty()) && all("c:m").iter().all(|c| c.colors.len() >= 2));
        // Identity is what fits a deck: a Gruul land is in, an Izzet one is not.
        let gruul: Vec<String> = all("id:rg t:land").into_iter().map(|c| c.name).collect();
        assert!(gruul.contains(&"Stomping Ground".to_string()) && gruul.contains(&"Mountain".to_string()));
        assert!(!gruul.contains(&"Steam Vents".to_string()));
        assert!(all("kw:flying pow>=5").iter().all(|c| c.keywords.iter().any(|k| k == "Flying") && c.power >= Some(5)));
        assert!(all("\"lightning bolt\"").iter().any(|c| c.name == "Lightning Bolt"));
        // The cap is on what is sent, not on what is counted.
        let capped = find(catalog(), &CardSearch { q: "t:creature".into(), limit: Some(25), ..Default::default() }).unwrap();
        assert_eq!((capped.cards.len(), capped.total), (25, all("t:creature").len()));
    }

    #[test]
    fn the_land_button_finds_lands_by_the_mana_they_make() {
        let lands = names("", "", true);
        assert!(lands.len() > 300 && lands.contains(&"Stomping Ground".to_string()) && !lands.contains(&"Goblin Guide".to_string()));
        let red = names("", "R", true);
        assert!(red.contains(&"Mountain".to_string()) && red.contains(&"Stomping Ground".to_string()) && red.contains(&"Command Tower".to_string()));
        assert!(!red.contains(&"Island".to_string()) && !red.contains(&"Ancient Tomb".to_string()));
        // The colorless button: lands that make no colored mana.
        let none = names("", "C", true);
        assert!(none.contains(&"Ancient Tomb".to_string()) && !none.contains(&"Mountain".to_string()));
        // Without it a color button is a card's own color, and lands have none.
        let cards = names("", "R", false);
        assert!(cards.contains(&"Goblin Guide".to_string()) && !cards.contains(&"Mountain".to_string()));
        // The buttons and the line are both asked.
        assert_eq!(names("stomping", "R", true), ["Stomping Ground"]);
    }

    /// Makes `data/card-facts.tsv` again from Scryfall's oracle-cards file:
    ///
    ///     SCRYFALL_ORACLE=<oracle-cards.jsonl.gz> \
    ///       cargo test -p arcana-web --lib -- --ignored regenerate_card_facts
    ///
    /// A card is looked up by its name, then as a face of a two-faced card,
    /// then (an Arena rebalance, "A-…") as the card it rebalances.
    #[test]
    #[ignore = "rewrites data/card-facts.tsv; needs SCRYFALL_ORACLE"]
    fn regenerate_card_facts() {
        use std::io::{BufRead, BufReader};
        let from = std::env::var("SCRYFALL_ORACLE").expect("SCRYFALL_ORACLE names the oracle-cards file");
        let file = std::fs::File::open(&from).expect("the oracle-cards file opens");
        // A game card before a token or an art card of the same name.
        let rank = |c: &serde_json::Value| {
            let is = |key: &str, values: &[&str]| values.contains(&c[key].as_str().unwrap_or(""));
            u8::from(is("layout", &["token", "double_faced_token", "emblem", "art_series"])) + u8::from(is("set_type", &["token", "memorabilia"]))
        };
        let mut by_name: HashMap<String, serde_json::Value> = HashMap::new();
        let mut by_face: HashMap<String, serde_json::Value> = HashMap::new();
        let keep = |map: &mut HashMap<String, serde_json::Value>, name: &str, card: &serde_json::Value| {
            if map.get(name).is_none_or(|old| rank(card) < rank(old)) { map.insert(name.to_string(), card.clone()); }
        };
        for line in BufReader::new(flate2::read::GzDecoder::new(file)).lines() {
            let line = line.expect("the file decompresses");
            let line = line.trim().trim_end_matches(',');
            if !line.starts_with('{') { continue; }
            let card: serde_json::Value = serde_json::from_str(line).expect("a line is a card");
            keep(&mut by_name, card["name"].as_str().unwrap_or(""), &card);
            for face in card["card_faces"].as_array().into_iter().flatten() {
                keep(&mut by_face, face["name"].as_str().unwrap_or(""), &card);
            }
        }
        let letters = |v: &serde_json::Value| {
            let mut s: Vec<&str> = v.as_array().into_iter().flatten().filter_map(|l| l.as_str())
                .filter(|l| ["W", "U", "B", "R", "G", "C"].contains(l)).collect();
            s.sort_by_key(|l| "WUBRGC".find(l));
            if s.is_empty() { "-".to_string() } else { s.concat() }
        };
        let mut cards = catalog::query(catalog(), &CardQuery::default());
        cards.sort_by(|a, b| a.name.cmp(&b.name));
        cards.dedup_by(|a, b| a.name == b.name);
        let (mut out, mut missing) = (String::new(), Vec::new());
        out.push_str("# name, rarity, color identity, the mana a land makes; tabs between, - for none.\n");
        out.push_str("# From Scryfall's oracle-cards file: the rarity is that of the printing it lists.\n");
        out.push_str("# Made by `regenerate_card_facts` in src/cardsearch.rs; not edited by hand.\n");
        for c in cards.iter().filter(|c| !c.name.is_empty()) {
            let plain = c.name.strip_prefix("A-").unwrap_or(&c.name);
            let Some(card) = by_name.get(&c.name).or_else(|| by_face.get(&c.name))
                .or_else(|| by_name.get(plain)).or_else(|| by_face.get(plain)) else { missing.push(c.name.clone()); continue };
            let Some(rarity) = card["rarity"].as_str().and_then(|r| Rarity::read(r)).map(|_| &card["rarity"].as_str().unwrap()[..1]) else {
                missing.push(c.name.clone()); continue
            };
            let makes = if c.is_land { letters(&card["produced_mana"]) } else { "-".to_string() };
            out.push_str(&format!("{}\t{rarity}\t{}\t{makes}\n", c.name, letters(&card["color_identity"])));
        }
        let to = concat!(env!("CARGO_MANIFEST_DIR"), "/data/card-facts.tsv");
        std::fs::write(to, out).expect("the table is written");
        eprintln!("{} cards, {} without a row: {:?}", cards.len(), missing.len(), missing);
    }
}
