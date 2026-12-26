// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Settings the research harnesses read from the environment.
//!
//! One rule for all of them: a setting that is not set takes its default,
//! and a setting that is set to something that cannot be read stops the run
//! before a game is played. A harness that turned an unreadable value into
//! its default played a different experiment than the one asked for and
//! said nothing: `CORPUS_BASE_SEED=1000x` played seed 0, and an unknown
//! `CORPUS_REFEREE` played `vmc`.
//!
//! The functions that take the value as an argument are the rule; the ones
//! that take only the key read the environment and apply it.

use std::str::FromStr;

/// The value of `key`, or `None` when it is not set.
pub fn var(key: &str) -> Option<String> {
    match std::env::var(key) {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(e) => panic!("failed reading {key}: {e}"),
    }
}

/// `value` read as a `T`, `None` when there is no value. Panics, naming the
/// setting, when there is one and it is not a `T`.
pub fn parse<T: FromStr>(key: &str, value: Option<&str>) -> Option<T> {
    value.map(|v| {
        v.parse().unwrap_or_else(|_| {
            panic!("{key}={v:?} is not a valid {}", std::any::type_name::<T>())
        })
    })
}

/// The setting `key`, or `default` when it is not set.
pub fn or<T: FromStr>(key: &str, default: T) -> T {
    parse(key, var(key).as_deref()).unwrap_or(default)
}

/// The setting `key`, which has no default.
pub fn required<T: FromStr>(key: &str) -> T {
    parse(key, var(key).as_deref()).unwrap_or_else(|| panic!("set {key}"))
}

/// `value` as one of the named `choices`, `None` when there is no value.
/// Panics, naming the setting and the choices, on any other name.
pub fn choose<T: Copy>(key: &str, value: Option<&str>, choices: &[(&str, T)]) -> Option<T> {
    value.map(|v| {
        choices.iter().find(|(name, _)| *name == v).map(|(_, t)| *t).unwrap_or_else(|| {
            let names: Vec<&str> = choices.iter().map(|(name, _)| *name).collect();
            panic!("{key}={v:?} is not one of: {}", names.join(", "))
        })
    })
}

/// The setting `key` as one of the named `choices`, or `default` when it is
/// not set.
pub fn choice<T: Copy>(key: &str, choices: &[(&str, T)], default: T) -> T {
    choose(key, var(key).as_deref(), choices).unwrap_or(default)
}

/// The base seeds whose results are registered: a diagnostic or a pilot
/// must not play at one, or read its results. The harnesses that check
/// each kept a copy of this list, and one copy had the first four only.
pub const REGISTERED_SEEDS: [u64; 16] = [
    1000, 2000, 3000, 4000, 20000, 21000, 22000, 23000, 24000, 25000, 26000, 27000, 28000,
    29000, 30000, 31000,
];

pub fn is_registered_seed(seed: u64) -> bool {
    REGISTERED_SEEDS.contains(&seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_that_is_not_set_has_no_value() {
        assert_eq!(parse::<u64>("CORPUS_BASE_SEED", None), None);
        assert_eq!(choose("CORPUS_REFEREE", None, &[("vmc", 1)]), None);
    }

    #[test]
    fn a_setting_that_can_be_read_is_read() {
        assert_eq!(parse::<u64>("CORPUS_BASE_SEED", Some("1000")), Some(1000));
        assert_eq!(parse::<u32>("CORPUS_DUELS", Some("0")), Some(0));
        assert_eq!(choose("CORPUS_REFEREE", Some("pimc"), &[("vmc", 1), ("pimc", 2)]), Some(2));
    }

    #[test]
    #[should_panic(expected = "CORPUS_BASE_SEED=\"1000x\" is not a valid u64")]
    fn a_number_that_cannot_be_read_stops_the_run() {
        parse::<u64>("CORPUS_BASE_SEED", Some("1000x"));
    }

    #[test]
    #[should_panic(expected = "CORPUS_DUELS=\"\" is not a valid u32")]
    fn an_empty_value_is_not_the_default() {
        parse::<u32>("CORPUS_DUELS", Some(""));
    }

    #[test]
    #[should_panic(expected = "CORPUS_REFEREE=\"pmc\" is not one of: vmc, pimc")]
    fn a_name_that_is_not_a_choice_stops_the_run() {
        choose("CORPUS_REFEREE", Some("pmc"), &[("vmc", 1), ("pimc", 2)]);
    }

    #[test]
    fn the_registered_seeds_are_sixteen_and_distinct() {
        let mut seeds = REGISTERED_SEEDS.to_vec();
        seeds.sort_unstable();
        seeds.dedup();
        assert_eq!(seeds.len(), 16);
        assert!(is_registered_seed(1000) && is_registered_seed(31000));
        assert!(!is_registered_seed(9999) && !is_registered_seed(0));
    }

    /// No harness in this crate reads a number from the environment and
    /// lets a value it cannot parse become something else: after
    /// `env::var(`, nothing before the end of the statement discards a
    /// parse error, and no `if let Ok(..) = value.parse()` opens what
    /// follows (`CAP_DECK=1x` played every deck that way). This file is the
    /// one place that reads and parses.
    #[test]
    fn no_harness_turns_an_unreadable_setting_into_a_default() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read src") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push(path);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        assert!(files.len() > 20, "found the crate's sources");
        let mut lenient = Vec::new();
        for path in files {
            if path.file_name().is_some_and(|n| n == "settings.rs") {
                continue;
            }
            let text: String = std::fs::read_to_string(&path).expect("read source")
                .chars().filter(|c| !c.is_whitespace()).collect();
            for (at, _) in text.match_indices("env::var(") {
                let statement = text[at..].split(';').next().unwrap_or("");
                // `env::var("K"){ifletOk(i)=value.parse::<T>(){`: read, then skipped.
                let skipped = statement.split_once("{ifletOk(")
                    .is_some_and(|(_, rest)| rest.split('{').next().unwrap_or("").contains(".parse"));
                if skipped || statement.contains(".parse().ok()") {
                    lenient.push(format!("{}: {}", path.display(),
                        statement.chars().take(60).collect::<String>()));
                }
            }
        }
        assert!(lenient.is_empty(), "settings read leniently:\n{}", lenient.join("\n"));
    }
}
