// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every scenario against the committed `expected.tsv`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use arcana_oracle::expected::Expected;
use arcana_oracle::suite::{self, Outcome};

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
}

#[test]
fn scenarios_come_out_as_expected() {
    let Some(dir) = std::env::var_os("PREME_ORACLE_DIR").filter(|d| !d.is_empty()) else {
        assert!(!set("PREME_ORACLE_REQUIRED"),
            "PREME_ORACLE_REQUIRED is set and PREME_ORACLE_DIR is not: nothing was checked");
        eprintln!("SKIPPED: set PREME_ORACLE_DIR to a checkout of PASDSALT/preme-oracle \
            (arcana-oracle/README.md) to run the scenarios");
        return;
    };
    let start = Instant::now();
    let all = arcana_oracle::scenario::load(&PathBuf::from(dir)).expect("readable scenarios");
    let scenarios = all.len();
    let registry = Arc::new(arcana_cards::build_catalog());
    let mut selected = suite::select(all, &registry);

    let only = std::env::var("PREME_ORACLE_ONLY").unwrap_or_default();
    if !only.is_empty() {
        selected.retain(|s| format!("{}#{}", s.file, s.id).contains(&only));
        for r in suite::run(selected, &registry) {
            println!("{}\t{}\t{}\t{}", r.outcome.name(), r.file, r.id, r.detail);
        }
        panic!("PREME_ORACLE_ONLY runs a part of the suite, so it never passes");
    }

    let ran = suite::run(selected, &registry);
    let tally: Vec<_> = Outcome::ALL.iter()
        .map(|o| format!("{} {}", ran.iter().filter(|r| r.outcome == *o).count(), o.name()))
        .collect();
    println!("{} of {scenarios} scenarios in {:.1?}: {}",
        ran.len(), start.elapsed(), tally.join(", "));

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("expected.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let expected = Expected::parse(&text).expect("a well-formed expected.tsv");
    if set("PREME_ORACLE_UPDATE") {
        assert!(!set("PREME_ORACLE_REQUIRED"), "the list is not updated where it is checked");
        std::fs::write(&path, expected.from_run(scenarios, &ran).write()).expect("written");
        println!("wrote {}", path.display());
        return;
    }
    let wrong = expected.disagreements(scenarios, &ran);
    assert!(wrong.is_empty(), "\n{wrong}");
}
