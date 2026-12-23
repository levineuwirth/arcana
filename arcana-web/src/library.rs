// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The deck library: a folder of deck lists the player did not write, to play
//! with, play against, or copy into their own decks.
//!
//! The folder holds lists in the Arena or MTGO text format, as `.txt` files.
//! A folder inside it is a group, shown by its format where its name is a
//! known format's code (`PI` is Pioneer); lists at the top are in no group.
//! The lists are read once, the first time the library is asked for, and
//! each is held against this build's catalog: a list is ready to play when
//! every maindeck card is a card this build has.
//!
//! A deck is named to the server by its id, `<group>/<file name>`, and found
//! in what was read, never as a path.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arcana_core::registry::CardRegistry;
use serde::Serialize;

use crate::{resolve_import, ImportedDeck};

/// No list is this long; a longer file is something else.
const MAX_LIST_BYTES: u64 = 64 * 1024;
/// How many decks one answer holds at most.
pub const MAX_PAGE: usize = 200;

/// One list, as the library lists it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct LibraryDeck {
    pub id: String,
    /// The folder it is in, and that folder's format in words.
    pub group: String,
    pub format: String,
    pub name: String,
    /// Maindeck and sideboard cards this build has.
    pub cards: u32,
    pub sideboard: u32,
    /// Its colors, of W U B R G.
    pub colors: Vec<char>,
    /// The cards that are not lands it plays the most copies of.
    pub key: Vec<String>,
    /// Copies this build lacks, in the maindeck and in the sideboard. A deck
    /// with none missing from its maindeck is ready to play.
    pub missing: u32,
    pub missing_sideboard: u32,
}

impl LibraryDeck {
    pub fn ready(&self) -> bool { self.missing == 0 && self.cards > 0 }
}

/// A group of the library and how much of it is ready.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub lists: usize,
    pub ready: usize,
}

/// What to list: one group or all, lists whose name or cards hold `q`, lists
/// with all of `colors`, and with `all` those not ready too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub group: Option<String>,
    pub q: String,
    pub colors: String,
    pub all: bool,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Found {
    /// The folder, or none when this server keeps no library.
    pub dir: Option<String>,
    pub groups: Vec<Group>,
    /// Files that could not be read as lists.
    pub unreadable: usize,
    /// How many lists the query finds, and the ones asked for.
    pub total: usize,
    pub decks: Vec<LibraryDeck>,
}

/// A list in full.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Opened {
    pub deck: LibraryDeck,
    pub list: ImportedDeck,
}

struct Entry {
    deck: LibraryDeck,
    path: PathBuf,
    /// Its name and its cards' names, in lower case, to search.
    words: String,
}

#[derive(Default)]
struct Index {
    entries: Vec<Entry>,
    unreadable: usize,
}

pub struct Library {
    dir: Option<PathBuf>,
    index: OnceLock<Index>,
}

/// A folder's format in words, and its place among the formats.
fn format_of(group: &str) -> (usize, String) {
    const KNOWN: [(&str, &str); 10] = [
        ("ST", "Standard"), ("PI", "Pioneer"), ("MO", "Modern"), ("LE", "Legacy"), ("VI", "Vintage"),
        ("PAU", "Pauper"), ("PREM", "Premodern"), ("EX", "Explorer"), ("HI", "Historic"), ("EDH", "Commander"),
    ];
    match KNOWN.iter().position(|(code, name)| group.eq_ignore_ascii_case(code) || group.eq_ignore_ascii_case(name)) {
        Some(k) => (k, KNOWN[k].1.to_string()),
        None if group.is_empty() => (KNOWN.len() + 1, "Other".to_string()),
        None => (KNOWN.len(), group.to_string()),
    }
}

/// Read one list and hold it against the catalog.
fn read(path: &Path, group: &str, reg: &CardRegistry) -> Option<Entry> {
    let stem = path.file_stem()?.to_str()?;
    if std::fs::metadata(path).ok()?.len() > MAX_LIST_BYTES { return None; }
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    let list = resolve_import(reg, &text);
    let count = |cards: &[crate::DeckEntry]| cards.iter().map(|e| e.count).sum::<u32>();
    let lacking = |names: &[(String, u32)]| names.iter().map(|(_, c)| c).sum::<u32>();
    let missing_sideboard = lacking(&list.unresolved_sideboard);
    let missing = lacking(&list.unresolved) - missing_sideboard;
    // A file with no card on it is not a list.
    if count(&list.main) + missing == 0 { return None; }

    let mut colors: Vec<char> = Vec::new();
    for c in "WUBRG".chars() {
        if list.main.iter().any(|e| e.info.colors.contains(&c)) { colors.push(c); }
    }
    let mut spells: Vec<&crate::DeckEntry> = list.main.iter().filter(|e| !e.info.is_land).collect();
    spells.sort_by(|a, b| b.count.cmp(&a.count));
    let key: Vec<String> = spells.iter().take(4).map(|e| e.info.name.clone()).collect();

    let name = if list.name.trim().is_empty() { stem.to_string() } else { list.name.trim().to_string() };
    let mut words = name.to_lowercase();
    for e in list.main.iter().chain(&list.sideboard) { words.push('\n'); words.push_str(&e.info.name.to_lowercase()); }
    for (n, _) in &list.unresolved { words.push('\n'); words.push_str(&n.to_lowercase()); }
    let deck = LibraryDeck {
        id: format!("{group}/{stem}"), group: group.to_string(), format: format_of(group).1, name,
        cards: count(&list.main), sideboard: count(&list.sideboard), colors, key, missing, missing_sideboard,
    };
    Some(Entry { deck, path: path.to_path_buf(), words })
}

fn scan(dir: &Path, reg: &CardRegistry) -> Index {
    let mut index = Index::default();
    let lists = |dir: &Path| -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))).collect();
        out.sort();
        out
    };
    let is_list = |p: &Path| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt"));
    let take = |path: &Path, group: &str, index: &mut Index| match read(path, group, reg) {
        Some(e) => index.entries.push(e),
        None => index.unreadable += 1,
    };
    for path in lists(dir) {
        if is_list(&path) { take(&path, "", &mut index); continue; }
        if !path.is_dir() { continue; }
        let Some(group) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        for inner in lists(&path) {
            if is_list(&inner) { take(&inner, &group, &mut index); }
        }
    }
    index.entries.sort_by(|a, b| {
        let key = |e: &Entry| (format_of(&e.deck.group), e.deck.name.to_lowercase(), e.deck.id.clone());
        key(a).cmp(&key(b))
    });
    index
}

impl Library {
    /// The folder is made at once, so there is somewhere to put lists and a
    /// path that cannot be used is found at startup. `None` keeps no library.
    pub fn new(dir: Option<PathBuf>) -> Self {
        if let Some(d) = &dir {
            if let Err(e) = std::fs::create_dir_all(d) {
                eprintln!("[arcana-web] the deck library at {} can't be used: {e}", d.display());
            }
        }
        Library { dir, index: OnceLock::new() }
    }

    /// Everything in the folder, read the first time it is wanted. Reading a
    /// few thousand lists takes a moment: call it off the async threads.
    fn index(&self, reg: &CardRegistry) -> &Index {
        self.index.get_or_init(|| match &self.dir {
            Some(dir) => scan(dir, reg),
            None => Index::default(),
        })
    }

    pub fn find(&self, reg: &CardRegistry, query: &Query) -> Found {
        let index = self.index(reg);
        let mut groups: Vec<Group> = Vec::new();
        for e in &index.entries {
            if groups.last().map(|g| g.key.as_str()) != Some(e.deck.group.as_str()) {
                groups.push(Group { key: e.deck.group.clone(), name: e.deck.format.clone(), lists: 0, ready: 0 });
            }
            let g = groups.last_mut().expect("just pushed");
            g.lists += 1;
            g.ready += e.deck.ready() as usize;
        }
        let q = query.q.trim().to_lowercase();
        let colors: Vec<char> = query.colors.to_uppercase().chars().filter(|c| "WUBRG".contains(*c)).collect();
        let mut hits: Vec<&Entry> = index.entries.iter().filter(|e| {
            query.group.as_ref().is_none_or(|g| *g == e.deck.group)
                && (query.all || e.deck.ready())
                && (q.is_empty() || e.words.contains(&q))
                && colors.iter().all(|c| e.deck.colors.contains(c))
        }).collect();
        // Lists named for what was typed come before lists that only play a
        // card named for it.
        if !q.is_empty() { hits.sort_by_key(|e| !e.deck.name.to_lowercase().contains(&q)); }
        let limit = if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) };
        Found {
            dir: self.dir.as_ref().map(|d| d.display().to_string()),
            groups, unreadable: index.unreadable, total: hits.len(),
            decks: hits.iter().skip(query.offset).take(limit).map(|e| e.deck.clone()).collect(),
        }
    }

    /// One list in full, read again from its file.
    pub fn open(&self, reg: &CardRegistry, id: &str) -> Result<Opened, String> {
        let entry = self.index(reg).entries.iter().find(|e| e.deck.id == id).ok_or("there is no such list in the library")?;
        let text = std::fs::read_to_string(&entry.path).map_err(|e| format!("couldn't read the list: {e}"))?;
        Ok(Opened { deck: entry.deck.clone(), list: resolve_import(reg, &text) })
    }

    /// A ready list, of one group or of any, picked by `seed`.
    pub fn random(&self, reg: &CardRegistry, group: Option<&str>, seed: u64) -> Result<Opened, String> {
        let ready: Vec<&Entry> = self.index(reg).entries.iter()
            .filter(|e| e.deck.ready() && group.is_none_or(|g| g == e.deck.group)).collect();
        if ready.is_empty() { return Err("the library has no list ready to play there".into()); }
        let id = ready[(seed % ready.len() as u64) as usize].deck.id.clone();
        self.open(reg, &id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    fn catalog() -> &'static CardRegistry {
        static REG: OnceLock<&'static CardRegistry> = OnceLock::new();
        REG.get_or_init(|| Box::leak(Box::new(arcana_cards::build_catalog())))
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    /// Two groups and a list at the top: one deck short a maindeck card, one
    /// short only in its sideboard, and three files that are not lists.
    fn shelf(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("arcana-library-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in [
            ("PI/red.txt", "About\nName Mono-Red Burn\n\nDeck\n20 Mountain\n4 Shock\n4 Lightning Strike\n2 Goblin Guide\n\nSideboard\n2 No Such Card\n"),
            ("PI/short.txt", "About\nName Short Stack\n\nDeck\n20 Forest\n4 Llanowar Elves\n3 No Such Card\n"),
            ("PI/elves.txt", "Deck\n20 Forest\n4 Llanowar Elves\n4 Elvish Mystic\n2 Shock\n"),
            ("MO/blue.txt", "About\nName Blue Tempo\n\nDeck\n20 Island\n4 Opt\n"),
            ("loose.txt", "4 Shock\n20 Mountain\n"),
            ("PI/notes.md", "4 Shock\n"),
            ("PI/empty.txt", "nothing here\n"),
            ("PI/.hidden.txt", "4 Shock\n"),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::write(dir.join("MO/huge.txt"), "4 Shock\n".repeat(20_000)).unwrap();
        Scratch(dir)
    }

    fn names(found: &Found) -> Vec<&str> { found.decks.iter().map(|d| d.name.as_str()).collect() }

    /// The lists are grouped by folder, held against the catalog, and found
    /// by format, by a card's name, by color, and ready or not.
    #[test]
    fn the_library_lists_what_its_folder_holds() {
        let dir = shelf("lists");
        let lib = Library::new(Some(dir.0.clone()));
        let reg = catalog();
        let all = lib.find(reg, &Query { all: true, ..Default::default() });
        // Pioneer before Modern, then the list in no folder; by name within.
        assert_eq!(names(&all), ["elves", "Mono-Red Burn", "Short Stack", "Blue Tempo", "loose"]);
        assert_eq!(all.groups, [
            Group { key: "PI".into(), name: "Pioneer".into(), lists: 3, ready: 2 },
            Group { key: "MO".into(), name: "Modern".into(), lists: 1, ready: 1 },
            Group { key: "".into(), name: "Other".into(), lists: 1, ready: 1 },
        ]);
        // The file with no card on it and the one too long to be a list; the
        // hidden file and the one that is not a .txt are not looked at.
        assert_eq!((all.total, all.unreadable), (5, 2));

        let burn = all.decks.iter().find(|d| d.name == "Mono-Red Burn").unwrap();
        assert_eq!((burn.id.as_str(), burn.format.as_str(), burn.cards, burn.sideboard), ("PI/red", "Pioneer", 30, 0));
        assert_eq!((burn.colors.clone(), burn.missing, burn.missing_sideboard, burn.ready()), (vec!['R'], 0, 2, true));
        assert_eq!(burn.key, ["Shock", "Lightning Strike", "Goblin Guide"]);
        let short = all.decks.iter().find(|d| d.name == "Short Stack").unwrap();
        assert_eq!((short.cards, short.missing, short.ready()), (24, 3, false));

        // Without `all`, only what can be played.
        let ready = lib.find(reg, &Query::default());
        assert_eq!(names(&ready), ["elves", "Mono-Red Burn", "Blue Tempo", "loose"]);
        let find = |q: Query| names(&lib.find(reg, &q)).join(", ");
        assert_eq!(find(Query { group: Some("PI".into()), ..Default::default() }), "elves, Mono-Red Burn");
        assert_eq!(find(Query { group: Some("".into()), ..Default::default() }), "loose");
        // By a card it plays, by its name, and by a card it lacks.
        assert_eq!(find(Query { q: "llanowar".into(), ..Default::default() }), "elves");
        assert_eq!(find(Query { q: " BURN ".into(), ..Default::default() }), "Mono-Red Burn");
        assert_eq!(find(Query { q: "no such".into(), all: true, ..Default::default() }), "Mono-Red Burn, Short Stack");
        // A list named for the word comes before one that plays a card named
        // for it: "elves" the deck, then the short deck with Llanowar Elves.
        assert_eq!(find(Query { q: "elves".into(), all: true, ..Default::default() }), "elves, Short Stack");
        assert_eq!(find(Query { q: "s".into(), ..Default::default() }), "elves, loose, Mono-Red Burn, Blue Tempo");
        // All of the colors asked for.
        assert_eq!(find(Query { colors: "g".into(), ..Default::default() }), "elves");
        assert_eq!(find(Query { colors: "RG".into(), ..Default::default() }), "elves");
        assert_eq!(find(Query { colors: "UG".into(), ..Default::default() }), "");
        // A page of them, and how many there are in all.
        let page = lib.find(reg, &Query { offset: 1, limit: 2, ..Default::default() });
        assert_eq!((names(&page), page.total), (vec!["Mono-Red Burn", "Blue Tempo"], 4));
    }

    /// A list is opened by its id, and only one the library read.
    #[test]
    fn a_list_is_opened_by_its_id_and_never_as_a_path() {
        let dir = shelf("open");
        let lib = Library::new(Some(dir.0.clone()));
        let reg = catalog();
        let burn = lib.open(reg, "PI/red").unwrap();
        assert_eq!(burn.deck.name, "Mono-Red Burn");
        assert_eq!(burn.list.main.iter().map(|e| e.count).sum::<u32>(), 30);
        assert_eq!(burn.list.unresolved_sideboard, [("No Such Card".to_string(), 2)]);
        assert_eq!(lib.open(reg, "/loose").unwrap().deck.cards, 24);
        // A file beside the library, and files in it that are not lists.
        std::fs::write(dir.0.parent().unwrap().join(format!("arcana-library-{}-outside.txt", std::process::id())), "4 Shock\n").unwrap();
        for id in ["PI/../../x", &format!("/../arcana-library-{}-outside", std::process::id()), "PI/notes", "PI/.hidden", "MO/huge", "PI", ""] {
            assert!(lib.open(reg, id).is_err(), "{id:?} was opened");
        }
        let _ = std::fs::remove_file(dir.0.parent().unwrap().join(format!("arcana-library-{}-outside.txt", std::process::id())));
    }

    /// A random list is one that can be played, of the group asked for.
    #[test]
    fn a_random_list_is_ready_to_play() {
        let dir = shelf("random");
        let lib = Library::new(Some(dir.0.clone()));
        let reg = catalog();
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..40 {
            let got = lib.random(reg, Some("PI"), seed).unwrap();
            assert!(got.deck.ready() && got.deck.group == "PI", "{:?}", got.deck);
            seen.insert(got.deck.name);
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), ["Mono-Red Burn", "elves"]);
        assert_eq!(lib.random(reg, None, 3).unwrap().deck.name, "loose");
        assert!(lib.random(reg, Some("VI"), 0).is_err());
    }

    /// A server told to keep no library has an empty one, and says so.
    #[test]
    fn no_folder_is_an_empty_library() {
        let lib = Library::new(None);
        let found = lib.find(catalog(), &Query { all: true, ..Default::default() });
        assert_eq!((found.dir, found.total, found.groups.len()), (None, 0, 0));
        assert!(lib.open(catalog(), "PI/red").is_err() && lib.random(catalog(), None, 0).is_err());
    }
}
