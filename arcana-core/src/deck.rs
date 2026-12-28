// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Deck import/export (Arena/MTGO list format) and format legality. The
//! [`FormatSpec`] is plain serde data, so built-in formats and user-defined ones
//! are the same thing — a future "custom format" is just another spec. Canonical
//! here in the engine so the deckbuilder UI and RL deck tooling share one rule
//! set.

use serde::{Deserialize, Serialize};

use crate::registry::CardRegistry;
use crate::types::CardId;

/// A parsed/built deck: maindeck + sideboard as `(card id, count)`, the deck
/// name, any list names that couldn't be resolved against the catalog, and
/// the lines that could not be read at all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ParsedDeck {
    pub name: String,
    pub main: Vec<(CardId, u32)>,
    pub sideboard: Vec<(CardId, u32)>,
    /// Every name that did not resolve, wherever in the list it stood.
    pub unresolved: Vec<(String, u32)>,
    /// Those of them, and how many copies, that stood in the sideboard (a
    /// companion's among them): the rest are missing from the deck that is
    /// played.
    #[serde(default)]
    pub unresolved_sideboard: Vec<(String, u32)>,
    /// Lines that are neither a header nor a count and a name, as written.
    /// They hold no card the parser could count, so they are reported
    /// here where `unresolved` reports a card it could not find.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

impl ParsedDeck {
    /// How many maindeck copies did not resolve.
    pub fn missing_main(&self) -> u32 {
        let copies = |l: &[(String, u32)]| l.iter().fold(0u32, |n, (_, c)| n.saturating_add(*c));
        copies(&self.unresolved).saturating_sub(copies(&self.unresolved_sideboard))
    }
}

// Counts come from text a player typed or pasted, so they are added
// without overflow: a list that says 4294967295 of a card twice has that
// many, not 4294967294 and not a panic.

fn add_entry(into: &mut Vec<(CardId, u32)>, id: CardId, count: u32) {
    match into.iter_mut().find(|(i, _)| *i == id) {
        Some(e) => e.1 = e.1.saturating_add(count),
        None => into.push((id, count)),
    }
}

fn add_unresolved(into: &mut Vec<(String, u32)>, name: String, count: u32) {
    match into.iter_mut().find(|(n, _)| *n == name) {
        Some(e) => e.1 = e.1.saturating_add(count),
        None => into.push((name, count)),
    }
}

/// The cards in `entries`, counting copies, without overflow.
fn total(entries: &[(CardId, u32)]) -> u32 {
    entries.iter().fold(0, |n, (_, c)| n.saturating_add(*c))
}

/// Strip an Arena set/collector annotation: "Opt (M21) 59" / "Opt (M21)" -> "Opt".
fn strip_set_annotation(name: &str) -> String {
    if let Some(idx) = name.rfind(" (") {
        let tail = &name[idx + 2..];
        if let Some(close) = tail.find(')') {
            let code = &tail[..close];
            let code_ok = !code.is_empty() && code.len() <= 6
                && code.chars().all(|c| c.is_ascii_alphanumeric());
            if code_ok {
                return name[..idx].trim().to_string();
            }
        }
    }
    name.to_string()
}

/// Parse a "<count> <name>" line (also "4x Name"). Returns `None` for non-card
/// lines (headers, blanks). The name is as written, set annotation and all:
/// [`resolve_written`] decides whether its last parentheses are a set code.
fn parse_card_line(line: &str) -> Option<(u32, &str)> {
    let (count_str, rest) = line.split_once(char::is_whitespace)?;
    let count: u32 = count_str.trim_end_matches('x').parse().ok()?;
    let name = rest.trim();
    if name.is_empty() { None } else { Some((count, name)) }
}

/// Resolve a list name to a card id, with front/back fallbacks for DFC/split
/// names ("A // B") which the catalog stores under a single face.
fn resolve_name(reg: &CardRegistry, name: &str) -> Option<CardId> {
    if let Some(id) = reg.card_id_by_name(name) {
        return Some(id);
    }
    if let Some((front, back)) = name.split_once(" // ") {
        return reg.card_id_by_name(front.trim()).or_else(|| reg.card_id_by_name(back.trim()));
    }
    None
}

/// Resolve a name as a list wrote it. A card's own name can end in
/// parentheses that look like a set code ("Hazmat Suit (Used)"), so the name
/// is looked up whole first, and its set annotation is stripped only when
/// that finds nothing. The name returned beside the id is the one to report
/// when there is no id: the stripped one.
fn resolve_written(reg: &CardRegistry, written: &str) -> (Option<CardId>, String) {
    if let Some(id) = resolve_name(reg, written) {
        return (Some(id), written.to_string());
    }
    let name = strip_set_annotation(written);
    (resolve_name(reg, &name), name)
}

#[derive(Clone, Copy)]
enum Section { About, Main, Sideboard, Companion }

/// `line` without a leading `SB:`, MTGO's mark for a sideboard card
/// (`SB: 2 Duress`), in any case.
fn strip_sideboard_mark(line: &str) -> Option<&str> {
    let head = line.get(..3)?;
    head.eq_ignore_ascii_case("SB:").then(|| line[3..].trim_start())
}

/// Parse the Arena/MTGO deck list format. Recognizes the `About` / `Deck` /
/// `Sideboard` / `Companion` headers and `Name <deck name>`; without headers
/// (MTGO style), the first blank line after the maindeck starts the sideboard,
/// and a line marked `SB:` is a sideboard card wherever it stands. Unknown
/// names are collected in [`ParsedDeck::unresolved`] and lines that cannot be
/// read in [`ParsedDeck::skipped`], rather than dropped.
///
/// A companion starts the game in the sideboard (CR 702.139a), so the
/// `Companion` section is not part of the maindeck. A list may name the
/// companion there and again under `Sideboard`; the sideboard ends with at
/// least the copies the `Companion` section names, not the sum of both.
pub fn parse_deck_text(text: &str, reg: &CardRegistry) -> ParsedDeck {
    let mut d = ParsedDeck::default();
    let mut section = Section::Main;
    let mut headers_used = false;
    let mut companions: Vec<(CardId, u32)> = Vec::new();
    // The companions the catalog lacks. The sideboard's lost names are kept
    // in `unresolved_sideboard`.
    let mut lost_companions: Vec<(String, u32)> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            // MTGO: a blank line after the maindeck (and before any explicit
            // header) starts the sideboard.
            if !headers_used && matches!(section, Section::Main) && !d.main.is_empty() {
                section = Section::Sideboard;
            }
            continue;
        }
        match line.to_ascii_lowercase().as_str() {
            "about" => { headers_used = true; section = Section::About; continue; }
            "deck" | "maindeck" | "commander" => {
                headers_used = true; section = Section::Main; continue;
            }
            "companion" => { headers_used = true; section = Section::Companion; continue; }
            "sideboard" => { headers_used = true; section = Section::Sideboard; continue; }
            _ => {}
        }
        if matches!(section, Section::About) {
            if let Some(rest) = line.strip_prefix("Name ").or_else(|| line.strip_prefix("name ")) {
                d.name = rest.trim().to_string();
            }
            continue;
        }
        let (card_line, marked) = match strip_sideboard_mark(line) {
            Some(rest) => (rest, true),
            None => (line, false),
        };
        let Some((count, written)) = parse_card_line(card_line) else {
            d.skipped.push(line.to_string());
            continue;
        };
        let section = if marked { Section::Sideboard } else { section };
        let (id, name) = resolve_written(reg, written);
        match (id, section) {
            (Some(id), Section::Sideboard) => add_entry(&mut d.sideboard, id, count),
            (Some(id), Section::Companion) => add_entry(&mut companions, id, count),
            (Some(id), Section::Main | Section::About) => add_entry(&mut d.main, id, count),
            (None, Section::Companion) => add_unresolved(&mut lost_companions, name, count),
            (None, Section::Sideboard) => {
                add_unresolved(&mut d.unresolved_sideboard, name.clone(), count);
                add_unresolved(&mut d.unresolved, name, count);
            }
            (None, Section::Main | Section::About) => add_unresolved(&mut d.unresolved, name, count),
        }
    }
    for (id, count) in companions {
        match d.sideboard.iter_mut().find(|(i, _)| *i == id) {
            Some(e) => e.1 = e.1.max(count),
            None => d.sideboard.push((id, count)),
        }
    }
    // A companion the catalog lacks is counted once too: only the copies
    // the sideboard's own lines did not already report.
    for (name, count) in lost_companions {
        let listed = d.unresolved_sideboard.iter().find(|(n, _)| *n == name).map_or(0, |(_, c)| *c);
        let more = count.saturating_sub(listed);
        if more > 0 {
            // A companion starts in the sideboard: it is missing from there.
            add_unresolved(&mut d.unresolved_sideboard, name.clone(), more);
            add_unresolved(&mut d.unresolved, name, more);
        }
    }
    d
}

fn card_name<'a>(reg: &'a CardRegistry, id: CardId) -> &'a str {
    reg.get(id).and_then(|d| reg.interner().resolve(d.name)).unwrap_or("Unknown Card")
}

/// Serialize a deck to the Arena list format (the `About`/`Deck`/`Sideboard`
/// text that imports cleanly back into Arena/MTGO and [`parse_deck_text`]).
/// See [`deck_text`], which writes it.
pub fn format_deck_text(
    name: &str, main: &[(CardId, u32)], sideboard: &[(CardId, u32)], reg: &CardRegistry,
) -> String {
    let named = |part: &[(CardId, u32)]| -> Vec<(&str, u32)> {
        part.iter().map(|(id, count)| (card_name(reg, *id), *count)).collect()
    };
    deck_text(name, &named(main), &named(sideboard))
}

/// A deck as text, its cards given by name: the one writer of deck text.
/// [`format_deck_text`] is this for cards given by id, and the web pages ask
/// the server for it and write none of their own. What it writes,
/// [`parse_deck_text`] reads back with the same name, main deck and
/// sideboard, for every name it can read. A name takes one line, so a line
/// break in one is written as a space, and a deck with no name has no
/// `About` section.
pub fn deck_text(name: &str, main: &[(&str, u32)], sideboard: &[(&str, u32)]) -> String {
    let one_line = |text: &str| text.replace(['\r', '\n'], " ").trim().to_string();
    let mut s = String::new();
    let name = one_line(name);
    if !name.is_empty() {
        s.push_str("About\nName ");
        s.push_str(&name);
        s.push_str("\n\n");
    }
    s.push_str("Deck\n");
    for (card, count) in main {
        s.push_str(&format!("{count} {}\n", one_line(card)));
    }
    if !sideboard.is_empty() {
        s.push_str("\nSideboard\n");
        for (card, count) in sideboard {
            s.push_str(&format!("{count} {}\n", one_line(card)));
        }
    }
    s
}

// =============================================================================
// Formats / legality
// =============================================================================

/// A deck-construction format. Pure data — built-in and user-defined formats are
/// the same shape, so the legality engine never special-cases a format.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FormatSpec {
    pub name: String,
    /// Minimum maindeck size.
    pub min_deck: usize,
    /// Maximum maindeck size (`None` = unbounded).
    pub max_deck: Option<usize>,
    /// Maximum sideboard size.
    pub max_sideboard: usize,
    /// Max copies of a card by name across main + sideboard (basic lands exempt).
    pub max_copies: u32,
    /// Banned card names.
    pub banned: Vec<String>,
}

/// The built-in formats. `Freeform` is permissive (the prototype default);
/// `Constructed` and `Limited` apply the usual structural rules. Real card-pool
/// restrictions (Standard/Modern) need per-card legality data we don't carry yet
/// — that's a future field on [`FormatSpec`].
pub fn builtin_formats() -> Vec<FormatSpec> {
    vec![
        FormatSpec {
            name: "Freeform".into(),
            min_deck: 1, max_deck: None, max_sideboard: usize::MAX,
            max_copies: u32::MAX, banned: Vec::new(),
        },
        FormatSpec {
            name: "Constructed (60)".into(),
            min_deck: 60, max_deck: None, max_sideboard: 15,
            max_copies: 4, banned: Vec::new(),
        },
        FormatSpec {
            name: "Limited (40)".into(),
            min_deck: 40, max_deck: None, max_sideboard: usize::MAX,
            max_copies: u32::MAX, banned: Vec::new(),
        },
    ]
}

/// The verdict of checking a deck against a [`FormatSpec`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LegalityReport {
    pub format: String,
    pub legal: bool,
    pub deck_size: u32,
    pub sideboard_size: u32,
    pub violations: Vec<String>,
}

fn is_basic_land(reg: &CardRegistry, id: CardId) -> bool {
    reg.get(id).map_or(false, |d| {
        d.base_characteristics.supertypes.is_basic() && d.base_characteristics.types.is_land()
    })
}

/// Check `main`/`sideboard` against `spec`. Copy limits combine printings by name
/// and exempt basic lands (CR 100.2a). Pure over the registry.
pub fn check_legality(
    main: &[(CardId, u32)], sideboard: &[(CardId, u32)], spec: &FormatSpec, reg: &CardRegistry,
) -> LegalityReport {
    let deck_size = total(main);
    let sb_size = total(sideboard);
    let mut violations = Vec::new();

    if (deck_size as usize) < spec.min_deck {
        violations.push(format!("maindeck has {deck_size}, minimum is {}", spec.min_deck));
    }
    if let Some(max) = spec.max_deck {
        if (deck_size as usize) > max {
            violations.push(format!("maindeck has {deck_size}, maximum is {max}"));
        }
    }
    if (sb_size as usize) > spec.max_sideboard {
        violations.push(format!("sideboard has {sb_size}, maximum is {}", spec.max_sideboard));
    }

    // Copy limits + bans: combine main+sideboard counts per card name.
    use crate::collections::HashMap;
    let mut by_name: HashMap<&str, (u32, bool)> = HashMap::default(); // name -> (count, is_basic)
    for (id, count) in main.iter().chain(sideboard.iter()) {
        let name = card_name(reg, *id);
        let e = by_name.entry(name).or_insert((0, is_basic_land(reg, *id)));
        e.0 = e.0.saturating_add(*count);
    }
    let banned: crate::collections::HashSet<&str> = spec.banned.iter().map(|s| s.as_str()).collect();
    let mut names: Vec<&str> = by_name.keys().copied().collect();
    names.sort_unstable();
    for name in names {
        let (count, basic) = by_name[name];
        if !basic && count > spec.max_copies {
            violations.push(format!("{count}x {name} — limit is {}", spec.max_copies));
        }
        if banned.contains(name) {
            violations.push(format!("{name} is banned"));
        }
    }

    LegalityReport {
        format: spec.name.clone(),
        legal: violations.is_empty(),
        deck_size,
        sideboard_size: sb_size,
        violations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::Characteristics;
    use crate::registry::CardDefinition;
    use crate::types::{SupertypeSet, TypeLine};

    fn reg() -> CardRegistry {
        let mut r = CardRegistry::new();
        let bolt = Characteristics {
            mana_cost: Some(crate::mana::ManaCost::parse("{R}").unwrap()),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        let n = r.interner_mut().intern("Lightning Bolt");
        r.register(CardDefinition::new(n, bolt));
        // a basic land
        let mut mtn = Characteristics { types: TypeLine::LAND.into(), ..Default::default() };
        mtn.supertypes = SupertypeSet::new().with(SupertypeSet::BASIC);
        let n = r.interner_mut().intern("Mountain");
        r.register(CardDefinition::new(n, mtn));
        r
    }

    #[test]
    fn parse_arena_format() {
        let r = reg();
        let text = "About\nName Burn\n\nDeck\n4 Lightning Bolt\n20 Mountain\n\nSideboard\n2 Lightning Bolt (M21) 59\n1 Nonexistent Card\n";
        let d = parse_deck_text(text, &r);
        assert_eq!(d.name, "Burn");
        assert_eq!(d.main.iter().map(|(_, c)| c).sum::<u32>(), 24);
        assert_eq!(d.sideboard.iter().map(|(_, c)| c).sum::<u32>(), 2, "set annotation stripped + resolved");
        assert_eq!(d.unresolved, vec![("Nonexistent Card".to_string(), 1)]);
        // It stood in the sideboard, so the deck that is played is whole.
        assert_eq!(d.unresolved_sideboard, d.unresolved);
        assert_eq!(d.missing_main(), 0);
    }

    /// A collector number is not always digits: a promo's has a letter, others
    /// a star or a set code, a few no digit at all. Such a line kept its
    /// annotation as part of the card's name, and the card was reported missing.
    #[test]
    fn a_collector_number_that_is_not_all_digits_is_stripped() {
        for line in ["Opt", "Opt (M21)", "Opt (M21) 59", "Opt (PXLN) 65p", "Opt (PXLN) 65★", "Opt (PLST) XLN-65", "Opt (XXX) A65",
            "Opt (4ED) 107†", "Opt (SLD) SCTLR", "Opt (M21) 59 *F*"] {
            assert_eq!(strip_set_annotation(line), "Opt", "{line}");
        }
        // The control: what the parentheses hold is not a set code, so it is the name's.
        for name in ["B.F.M. (Big Furry Monster)", "Erase (Not the Urza's Legacy One)", "Fear (split card) // Loathing"] {
            assert_eq!(strip_set_annotation(name), name);
        }
        let r = reg();
        let d = parse_deck_text("4 Lightning Bolt (PM10) 146p\n20 Mountain\n", &r);
        assert_eq!((total(&d.main), d.unresolved), (24, vec![]));
    }

    /// A card's own name can end in parentheses that pass for a set code.
    /// "Hazmat Suit (Used)" lost its "(Used)" and was reported as a card the
    /// catalog lacks.
    #[test]
    fn a_name_that_ends_like_a_set_code_is_looked_up_whole_first() {
        let mut r = reg();
        let n = r.interner_mut().intern("Hazmat Suit (Used)");
        r.register(CardDefinition::new(n, Characteristics { types: TypeLine::ARTIFACT.into(), ..Default::default() }));
        let suit = r.card_id_by_name("Hazmat Suit (Used)").unwrap();
        for line in ["1 Hazmat Suit (Used)", "1 Hazmat Suit (Used) (UST) 57"] {
            let d = parse_deck_text(&format!("20 Mountain\n{line}\nSB: {line}\n"), &r);
            assert_eq!(d.unresolved, vec![], "{line}");
            assert!(d.main.contains(&(suit, 1)), "{line}: {:?}", d.main);
            assert_eq!(d.sideboard, vec![(suit, 1)], "{line}");
        }
        // A set annotation is still stripped from a name that is not a card's.
        let bolt = r.card_id_by_name("Lightning Bolt").unwrap();
        let d = parse_deck_text("4 Lightning Bolt (M21) 59\nSB: 2 Lightning Bolt (M21)\n", &r);
        assert_eq!((d.main, d.sideboard, d.unresolved), (vec![(bolt, 4)], vec![(bolt, 2)], vec![]));
        // And a card the catalog lacks is still reported without it.
        let d = parse_deck_text("4 Opt (M21) 59\nSB: 1 Opt (PXLN) 65p\n", &r);
        assert_eq!(d.unresolved, vec![("Opt".to_string(), 5)]);
        assert_eq!(d.unresolved_sideboard, vec![("Opt".to_string(), 1)]);
    }

    /// A name the catalog lacks is told apart by where it stood: only the
    /// maindeck copies leave the deck short.
    #[test]
    fn unresolved_names_are_told_apart_by_section() {
        let r = reg();
        let text = "Deck\n4 Lightning Bolt\n3 No Such Card\n20 Mountain\n\nSideboard\n2 No Such Card\n1 Another Missing\n";
        let d = parse_deck_text(text, &r);
        assert_eq!(d.unresolved, vec![("No Such Card".to_string(), 5), ("Another Missing".to_string(), 1)]);
        assert_eq!(d.unresolved_sideboard, vec![("No Such Card".to_string(), 2), ("Another Missing".to_string(), 1)]);
        assert_eq!(d.missing_main(), 3);
        // Without headers the blank line starts the sideboard.
        let d = parse_deck_text("4 Lightning Bolt\n1 No Such Card\n\n2 No Such Card\n", &r);
        assert_eq!((d.missing_main(), d.unresolved_sideboard.clone()), (1, vec![("No Such Card".to_string(), 2)]));
    }

    #[test]
    fn parse_mtgo_blankline_sideboard() {
        let r = reg();
        let text = "4 Lightning Bolt\n20 Mountain\n\n3 Lightning Bolt\n";
        let d = parse_deck_text(text, &r);
        assert_eq!(d.main.iter().map(|(_, c)| c).sum::<u32>(), 24);
        assert_eq!(d.sideboard.iter().map(|(_, c)| c).sum::<u32>(), 3);
    }

    /// MTGO marks a sideboard card `SB:`; the line was dropped whole,
    /// with no record (roadmap A1.5hj).
    #[test]
    fn a_line_marked_sb_is_a_sideboard_card() {
        let r = reg();
        let d = parse_deck_text("4 Lightning Bolt\n20 Mountain\nSB: 2 Lightning Bolt\nsb: 1 Duress\n", &r);
        assert_eq!(total(&d.main), 24);
        assert_eq!(total(&d.sideboard), 2);
        assert_eq!(d.unresolved, vec![("Duress".to_string(), 1)]);
        assert!(d.skipped.is_empty(), "{:?}", d.skipped);
    }

    /// A companion is a sideboard card. Its section was read as more of
    /// the maindeck, so a 60-card list with a companion had 61.
    #[test]
    fn a_companion_is_in_the_sideboard_and_counted_once() {
        let r = reg();
        let named_twice = "Companion\n1 Lightning Bolt\n\nDeck\n20 Mountain\n\nSideboard\n1 Lightning Bolt\n3 Mountain\n";
        let d = parse_deck_text(named_twice, &r);
        assert_eq!(total(&d.main), 20, "the companion is not in the maindeck");
        assert_eq!(total(&d.sideboard), 4, "named in both sections, it is one card: {:?}", d.sideboard);
        let named_once = "Companion\n1 Lightning Bolt\n\nDeck\n20 Mountain\n";
        let d = parse_deck_text(named_once, &r);
        assert_eq!((total(&d.main), total(&d.sideboard)), (20, 1));
    }

    /// The same for a companion the catalog lacks: named in both sections
    /// it is reported as one missing card, beside any copies in the
    /// maindeck.
    #[test]
    fn a_companion_the_catalog_lacks_is_reported_once() {
        let r = reg();
        let lurrus = |n: u32| vec![("Lurrus of the Dream-Den".to_string(), n)];
        let named_twice = "Companion\n1 Lurrus of the Dream-Den\n\nDeck\n20 Mountain\n\nSideboard\n1 Lurrus of the Dream-Den\n";
        assert_eq!(parse_deck_text(named_twice, &r).unresolved, lurrus(1));
        let named_once = "Companion\n1 Lurrus of the Dream-Den\n\nDeck\n20 Mountain\n";
        assert_eq!(parse_deck_text(named_once, &r).unresolved, lurrus(1));
        let and_in_the_deck = "Companion\n1 Lurrus of the Dream-Den\n\nDeck\n2 Lurrus of the Dream-Den\n\nSideboard\nSB: 1 Lurrus of the Dream-Den\n";
        assert_eq!(parse_deck_text(and_in_the_deck, &r).unresolved, lurrus(3));
    }

    /// A line the parser cannot read is reported, not dropped.
    #[test]
    fn a_line_that_cannot_be_read_is_reported() {
        let r = reg();
        let d = parse_deck_text("Deck\n4 Lightning Bolt\nLightning Bolt\nfour Mountain\n20 Mountain\n", &r);
        assert_eq!(total(&d.main), 24);
        assert_eq!(d.skipped, vec!["Lightning Bolt".to_string(), "four Mountain".to_string()]);
        // The control: a list that is all cards and headers skips nothing.
        let d = parse_deck_text("About\nName Burn\n\nDeck\n4 Lightning Bolt\n\nSideboard\n2 Mountain\n", &r);
        assert!(d.skipped.is_empty(), "{:?}", d.skipped);
    }

    /// Counts from pasted text are added without overflow: in a debug
    /// build the sum panicked, and in a release build 4294967295 and 61
    /// of one card made a legal 60 (roadmap A1.5hk).
    #[test]
    fn counts_too_large_to_add_do_not_wrap_or_panic() {
        let r = reg();
        let mtn = r.card_id_by_name("Mountain").unwrap();
        let bolt = r.card_id_by_name("Lightning Bolt").unwrap();
        let d = parse_deck_text("4294967295 Mountain\n61 Mountain\n4294967295 Nope\n2 Nope\n", &r);
        assert_eq!(d.main, vec![(mtn, u32::MAX)]);
        assert_eq!(d.unresolved, vec![("Nope".to_string(), u32::MAX)]);
        let con = builtin_formats().into_iter().find(|f| f.name.starts_with("Constructed")).unwrap();
        let rep = check_legality(&[(mtn, u32::MAX), (mtn, 61), (bolt, u32::MAX), (bolt, 5)],
            &[(mtn, u32::MAX), (bolt, 2)], &con, &r);
        assert_eq!((rep.deck_size, rep.sideboard_size), (u32::MAX, u32::MAX));
        assert!(!rep.legal);
        assert!(rep.violations.iter().any(|v| v.contains("Lightning Bolt") && v.contains("limit is 4")), "{:?}", rep.violations);
    }

    #[test]
    fn export_roundtrips() {
        let r = reg();
        let text = "About\nName Burn\n\nDeck\n4 Lightning Bolt\n20 Mountain\n";
        let d = parse_deck_text(text, &r);
        let out = format_deck_text(&d.name, &d.main, &d.sideboard, &r);
        let d2 = parse_deck_text(&out, &r);
        assert_eq!(d2.name, "Burn");
        assert_eq!(d2.main, d.main);
    }

    /// What is exported imports again with the same name, main deck and
    /// sideboard, whatever the name and whichever parts are empty.
    #[test]
    fn an_exported_deck_imports_as_it_was() {
        let r = reg();
        let bolt = r.card_id_by_name("Lightning Bolt").unwrap();
        let mtn = r.card_id_by_name("Mountain").unwrap();
        let main = vec![(bolt, 4), (mtn, 20)];
        let side = vec![(mtn, 2), (bolt, 1)];
        for name in ["Burn", "", "Deck", "Sideboard", "Name", "4 Mountain", "SB: sligh  (v2) — 100%"] {
            for (main, side) in [(&main, &side), (&main, &vec![]), (&vec![], &side), (&vec![], &vec![])] {
                let text = format_deck_text(name, main, side, &r);
                let back = parse_deck_text(&text, &r);
                assert_eq!((back.name.as_str(), &back.main, &back.sideboard), (name, main, side), "{text}");
                assert!(back.unresolved.is_empty() && back.skipped.is_empty(), "{text}");
                assert_eq!(text, format_deck_text(&back.name, &back.main, &back.sideboard, &r));
            }
        }
        // A name takes one line and is read without the spaces around it.
        let text = format_deck_text("  Red\r\nDeck Wins ", &main, &side, &r);
        let back = parse_deck_text(&text, &r);
        assert_eq!((back.name.as_str(), back.main, back.sideboard), ("Red  Deck Wins", main, side));
        assert_eq!(format_deck_text(" \n ", &[], &[], &r), "Deck\n");
    }

    #[test]
    fn legality_size_copies_basics() {
        let r = reg();
        let bolt = r.card_id_by_name("Lightning Bolt").unwrap();
        let mtn = r.card_id_by_name("Mountain").unwrap();
        let con = builtin_formats().into_iter().find(|f| f.name.starts_with("Constructed")).unwrap();

        // 5x bolt (over the 4 limit) + 20 basics, total 25 (< 60 min)
        let rep = check_legality(&[(bolt, 5), (mtn, 20)], &[], &con, &r);
        assert!(!rep.legal);
        assert!(rep.violations.iter().any(|v| v.contains("minimum is 60")));
        assert!(rep.violations.iter().any(|v| v.contains("Lightning Bolt") && v.contains("limit is 4")));

        // 40 Mountains (basic, exempt) + 20 bolt-legal? still under 60... make it 60.
        let legal = check_legality(&[(bolt, 4), (mtn, 56)], &[], &con, &r);
        assert!(legal.legal, "60 cards, 4 bolts, basics unlimited: {:?}", legal.violations);

        // 30 basics is fine under Freeform
        let free = builtin_formats().into_iter().find(|f| f.name == "Freeform").unwrap();
        assert!(check_legality(&[(mtn, 30)], &[], &free, &r).legal);
    }
}
