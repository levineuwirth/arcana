// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Where a card prints its abilities and modes, from the committed
//! `printed.tsv`.
//!
//! A scenario names an activated ability by the line of the card's text it is
//! on (`line: 2`). The registry has the abilities and not the lines, and
//! neither their number nor their order says which is which: one line of
//! "add {G} or {W}" is two abilities there, a file may lack an ability, and
//! Cranial Plating's file has its last line first. So the lines were read off
//! the cards, for every card where it matters.
//!
//! It names a mode of a spell by its place among the card's bullets
//! (`mode: 2`), and Kolaghan's Command has its four in another order.

use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Printed {
    /// The line of each activated ability, in the card file's order.
    pub abilities: Vec<usize>,
    /// Lines with an activated ability that the card file lacks.
    pub missing: Vec<usize>,
    /// The place among the card's bullets of each mode, in the card file's
    /// order.
    pub modes: Vec<usize>,
}

/// What the table says of `card`, if it is there.
pub fn of(card: &str) -> Option<&'static Printed> { table().get(card) }

pub fn table() -> &'static BTreeMap<String, Printed> {
    static TABLE: OnceLock<BTreeMap<String, Printed>> = OnceLock::new();
    TABLE.get_or_init(|| parse(include_str!("../printed.tsv")).expect("a well-formed printed.tsv"))
}

fn parse(text: &str) -> Result<BTreeMap<String, Printed>, String> {
    let mut out: BTreeMap<String, Printed> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let bad = |why: &str| format!("printed.tsv line {}: {why}", n + 1);
        if line.is_empty() || line.starts_with('#') { continue; }
        let cells: Vec<&str> = line.split('\t').collect();
        let [card, what, numbers] = cells[..] else { return Err(bad("not three cells")) };
        let numbers: Vec<usize> = numbers.split(' ').map(str::parse).collect::<Result<_, _>>()
            .map_err(|_| bad("not numbers"))?;
        if numbers.contains(&0) { return Err(bad("they count from 1")); }
        let row = out.entry(card.to_string()).or_default();
        let to = match what {
            "abilities" => &mut row.abilities,
            "missing" => &mut row.missing,
            "modes" => &mut row.modes,
            _ => return Err(bad("not a thing a card prints")),
        };
        if !to.is_empty() { return Err(bad("given twice")); }
        *to = numbers;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use super::*;

    /// A row speaks of a card file as it is now. One that has gained or lost
    /// an ability or a mode needs its row read again.
    #[test]
    fn every_row_fits_its_card_file() {
        let registry = arcana_cards::build_catalog();
        for (card, row) in table() {
            let def = registry.get_by_str(card).unwrap_or_else(|| panic!("{card} is not registered"));
            assert_eq!(row.abilities.len(), def.activated_abilities.len(), "{card}: a line for each ability");
            assert!(row.missing.iter().all(|l| !row.abilities.contains(l)), "{card}: missing and there");
            let modes = def.spell_ability.as_ref().and_then(|s| s.modal.as_ref())
                .map_or(0, |m| m.clauses.len());
            assert_eq!(row.modes.len(), modes, "{card}: a bullet for each mode");
            assert_eq!(row.modes.iter().collect::<BTreeSet<_>>().len(), modes, "{card}: a bullet of its own");
        }
    }

    #[test]
    fn a_malformed_table_is_refused() {
        assert!(parse("A\tabilities\t1 2\nA\tmissing\t3\nB\tmodes\t2 1\n").is_ok());
        for text in ["A\tabilities", "A\tabilities\t", "A\tabilities\t0", "A\tabilities\tone",
            "A\tlines\t1", "A\tabilities\t1\nA\tabilities\t2"]
        {
            assert!(parse(text).is_err(), "{text:?} was accepted");
        }
    }
}
