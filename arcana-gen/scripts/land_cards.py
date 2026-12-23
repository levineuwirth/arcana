#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Promote verify-passed candidates into the arcana-cards catalog.

This is the *landing* step of the subagent card-gen loop:

    bakeoff --dump-prompts DIR      # render prompts
    <subagents write DIR/NNN_slug.rs>
    verify_dir --dir DIR            # two-layer verify -> verify-report.jsonl
    land_cards.py --dir DIR         # <-- you are here

For every row whose verify outcome is `passed`, this copies
`DIR/<idx>_<slug>.rs` to `arcana-cards/src/<set>/<slug>.rs`, creating
the set module (`src/<set>/mod.rs`) and the `pub mod <set>;` line in
`src/lib.rs` as needed.

Deliberately conservative:

* **Dry-run by default.** Nothing is written without `--apply`.
  Landing is gated on human semantic review — layer-2 proves the
  card's *bones* match Scryfall, not that its rules text is
  correctly implemented (parametrised keywords, ability bodies, and
  non-integer P/T are not checked). Read the diff before applying.
* **Idempotent.** An existing destination is skipped unless
  `--force`; re-runs are safe.
* **Scoped re-lands.** `--only 408,1091,...` restricts landing to
  those manifest indices, so a single pass can `--force --apply`
  against the full run dir without re-landing every other passed
  card (the blast radius that necessitated minimal staging dirs).
* **Does not touch `register_seed`.** That list in `lib.rs` is a
  curated seed corpus, not the catalog. Landed cards are catalog
  modules; wiring them into a registry is a separate, intentional
  decision.

Exit status is non-zero if any selected card could not be landed
(missing source, or destination exists without `--force`).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

from spdx_headers import header, with_header

REPO = Path(__file__).resolve().parents[2]
CARDS_SRC = REPO / "arcana-cards" / "src"
LIB_RS = CARDS_SRC / "lib.rs"


def load_rows(report_path: Path, manifest_path: Path) -> list[dict]:
    """Join verify-report rows (outcome) with manifest rows (set)."""
    manifest: dict[int, dict] = {}
    for line in manifest_path.read_text().splitlines():
        if line.strip():
            r = json.loads(line)
            manifest[r["idx"]] = r
    rows = []
    for line in report_path.read_text().splitlines():
        if not line.strip():
            continue
        rep = json.loads(line)
        m = manifest.get(rep["idx"])
        if m is None:
            print(f"warn: report idx {rep['idx']} not in manifest", file=sys.stderr)
            continue
        rows.append({**rep, "set": m["set"], "manifest": m})
    return rows


def mod_ident(set_code: str) -> str:
    """Rust module identifier for a Scryfall set code.

    Scryfall codes are 3-5 chars and some are digit-leading
    (`10e`, `9ed`, `6ed`) — invalid Rust identifiers. Prefix those
    with `s` (`s10e`, `s9ed`); alpha-leading codes (`lea`, `m20`,
    `me3`) are valid idents and pass through unchanged. The set
    directory, the `pub mod` line, and the module path all use this
    sanitized form; the true code is preserved in the mod.rs doc.
    """
    return set_code if (set_code[:1].isalpha() or set_code[:1] == "_") \
        else f"s{set_code}"


# Rust reserved + reserved-for-future keywords that can collide with a
# Scryfall card slug (e.g. the card "Override" → mrd/override.rs). A
# slug equal to one of these is emitted as a raw identifier in the
# `pub mod` line (`pub mod r#override;`); the file on disk stays
# `<slug>.rs` since Rust maps the raw ident's name to that path.
RUST_KEYWORDS = {
    "as", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop",
    "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
    "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
    "where", "while", "async", "await", "abstract", "become", "box", "do",
    "final", "macro", "override", "priv", "typeof", "unsized", "virtual",
    "yield", "try", "union", "gen",
}


def mod_slug(slug: str) -> str:
    """`pub mod` identifier for a card slug — raw-escapes Rust
    keywords so the catalog still compiles (the `.rs` filename is
    unchanged; `pub mod r#override;` resolves to `override.rs`).
    Digit-leading slugs ("+2 Mace" -> "2_mace") are not valid Rust
    identifiers; prefix them (the .rs file must be renamed to match,
    which land() does by writing to the prefixed name)."""
    if slug and slug[0].isdigit():
        slug = f"plus_{slug}"
    return f"r#{slug}" if slug in RUST_KEYWORDS else slug


def landed_filename(slug: str) -> str:
    """The file a card with this slug is landed as. A digit-leading
    slug takes the same prefix `mod_slug` gives its module ("+2 Mace"
    -> plus_2_mace.rs); a keyword's raw escape (r#override) is in the
    `pub mod` line only and the file keeps the plain slug. Anything
    that looks for a landed card asks here."""
    return f"plus_{slug}.rs" if slug and slug[0].isdigit() else f"{slug}.rs"


def registered_name(name: str) -> str:
    """The name a card registers under, from its manifest name. The
    manifest carries the full `Front // Back` of a card with two
    faces or halves; its file registers the front name alone (no file
    in the catalog interns a name with ` // ` in it)."""
    return name.split(" // ")[0]


def name_collision(existing_names: dict[str, str], name: str,
                   rel_dst: str) -> str | None:
    """The path of a card already registered under `name`'s
    registered name at some other path, or None. `CardRegistry::
    register` panics on a second card of one name."""
    prior = existing_names.get(registered_name(name))
    return prior if prior is not None and prior != rel_dst else None


def ensure_set_module(set_code: str, apply: bool) -> list[str]:
    ident = mod_ident(set_code)
    """Ensure src/<set>/mod.rs exists and lib.rs declares the set.

    Returns a list of human-readable actions (taken if `apply`,
    otherwise the actions that *would* be taken).
    """
    actions: list[str] = []
    set_dir = CARDS_SRC / ident
    mod_rs = set_dir / "mod.rs"

    if not mod_rs.exists():
        actions.append(f"create {mod_rs.relative_to(REPO)}")
        if apply:
            set_dir.mkdir(parents=True, exist_ok=True)
            note = "" if ident == set_code else \
                f" (Scryfall set code `{set_code}`, prefixed for a valid ident)"
            mod_rs.write_text(
                header(".rs") +
                f"//! {set_code.upper()} — set module{note}. Auto-created by "
                f"land_cards.py; add a proper set summary when curating.\n"
            )

    lib = LIB_RS.read_text()
    decl = f"pub mod {ident};"
    if re.search(rf"^pub mod {re.escape(ident)};\s*$", lib, re.M) is None:
        actions.append(f"add `{decl}` to lib.rs")
        if apply:
            # Insert just before the `generated` staging module so
            # set modules stay grouped above it.
            anchor = "/// Staging area for arcana-gen card generations."
            if anchor in lib:
                lib = lib.replace(anchor, f"{decl}\n\n{anchor}", 1)
            else:  # fallback: after the last `pub mod <xxx>;`
                last = list(re.finditer(r"^pub mod \w+;\s*$", lib, re.M))[-1]
                lib = lib[: last.end()] + f"\n{decl}" + lib[last.end():]
            LIB_RS.write_text(lib)
    return actions


def ensure_mod_line(set_code: str, slug: str, apply: bool) -> list[str]:
    mod_rs = CARDS_SRC / mod_ident(set_code) / "mod.rs"
    decl = f"pub mod {mod_slug(slug)};"
    text = mod_rs.read_text() if mod_rs.exists() else ""
    if re.search(rf"^{re.escape(decl)}\s*$", text, re.M):
        return []
    if apply:
        if text and not text.endswith("\n"):
            text += "\n"
        mod_rs.write_text(text + decl + "\n")
    return [f"add `{decl}` to {set_code}/mod.rs"]


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--dir", type=Path,
                    help="dump dir (holds manifest.jsonl + verify-report.jsonl + candidates)")
    ap.add_argument("--self-test", action="store_true",
                    help="run the internal name and path self-tests and exit")
    ap.add_argument("--report", type=Path,
                    help="verify report JSONL (default: <dir>/verify-report.jsonl)")
    ap.add_argument("--cards-dir", type=Path,
                    help="where the candidate .rs files live (default: --dir)")
    ap.add_argument("--apply", action="store_true",
                    help="actually write (default: dry-run)")
    ap.add_argument("--force", action="store_true",
                    help="overwrite an existing destination card file")
    ap.add_argument("--only", type=str, default=None,
                    help="comma/space-separated manifest indices to land "
                         "(restricts to these; everything else is ignored). "
                         "Lets you safely --force against a full run dir "
                         "without re-landing unrelated passed cards.")
    args = ap.parse_args(argv)
    if args.self_test:
        return _self_test()
    if args.dir is None:
        ap.error("--dir is required unless --self-test is passed")

    only: set[int] | None = None
    if args.only is not None:
        try:
            only = {int(tok) for tok in re.split(r"[,\s]+", args.only.strip())
                    if tok}
        except ValueError:
            print(f"error: --only must be integers, got {args.only!r}",
                  file=sys.stderr)
            return 2
        if not only:
            print("error: --only given but no indices parsed", file=sys.stderr)
            return 2

    dump_dir: Path = args.dir
    report = args.report or dump_dir / "verify-report.jsonl"
    cards_dir = args.cards_dir or dump_dir
    manifest = dump_dir / "manifest.jsonl"

    for p in (report, manifest):
        if not p.exists():
            print(f"error: {p} not found", file=sys.stderr)
            return 2

    rows = load_rows(report, manifest)
    passed = [r for r in rows if r.get("outcome") == "passed"]
    if only is not None:
        selected = [r for r in passed if r["idx"] in only]
        missing = only - {r["idx"] for r in selected}
        if missing:
            print(f"warn: --only indices not passed/in report: "
                  f"{sorted(missing)}", file=sys.stderr)
        passed = selected
        print(f"{len(rows)} report rows; --only restricts to "
              f"{len(passed)} of {len(only)} requested idx "
              f"({'APPLY' if args.apply else 'dry-run'})\n")
    else:
        print(f"{len(rows)} report rows, {len(passed)} passed verify "
              f"({'APPLY' if args.apply else 'dry-run'})\n")

    if not passed:
        print("nothing to land.")
        return 0

    # Card-name → relative path for every card already in the catalog.
    # `CardRegistry::register` panics on a duplicate name, so a
    # candidate whose name already exists under a *different* path
    # (e.g. a Scryfall-canonical printing of a curated seed card) must
    # not land — it would break the C1 register_all standing test.
    name_re = re.compile(r'\.intern\(\s*"([^"]+)"\s*\)|'
                         r'CardDefinition::new\(\s*"([^"]+)"')
    existing_names: dict[str, str] = {}
    for f in CARDS_SRC.glob("*/*.rs"):
        if f.name == "mod.rs":
            continue
        m = name_re.search(f.read_text())
        if m:
            existing_names[m.group(1) or m.group(2)] = str(
                f.relative_to(REPO))

    failures = 0
    for r in passed:
        set_code, slug, name = r["set"], r["slug"], r["name"]
        src = cards_dir / f"{r['idx']:03d}_{slug}.rs"
        dst = CARDS_SRC / mod_ident(set_code) / landed_filename(slug)
        rel_dst = dst.relative_to(REPO)

        prior = name_collision(existing_names, name, str(rel_dst))
        if prior is not None:
            print(f"  SKIP  {name}: name already in catalog as {prior} "
                  f"(would collide with the register-name invariant)")
            continue

        if not src.exists():
            print(f"  SKIP  {name}: source {src} missing")
            failures += 1
            continue
        if dst.exists() and not args.force:
            print(f"  SKIP  {name}: {rel_dst} exists (use --force)")
            failures += 1
            continue

        actions = ensure_set_module(set_code, args.apply)
        actions += ensure_mod_line(set_code, slug, args.apply)
        actions.append(f"{'write' if args.apply else 'would write'} {rel_dst}")
        if args.apply:
            dst.write_text(with_header(src.read_text(), ".rs"))
        # A later row of this run with the same name collides with this
        # one, landed or planned, as it would with one landed before.
        existing_names[registered_name(name)] = str(rel_dst)

        verb = "LAND " if args.apply else "PLAN "
        print(f"  {verb} {name}  [{set_code}]")
        for a in actions:
            print(f"         - {a}")

    if args.apply:
        # Keep the C1 standing-attestation wiring in sync with the
        # catalog: every landed card must be in register_all so the
        # full-catalog registration test exercises it.
        import subprocess
        gen = Path(__file__).with_name("gen_register_all.py")
        subprocess.run([sys.executable, str(gen)], check=True)

    print()
    if not args.apply:
        print("dry-run only. Re-run with --apply after human review of the "
              "generated sources (semantic correctness is NOT verified by "
              "layer 2).")
    if failures:
        print(f"{failures} card(s) could not be landed.", file=sys.stderr)
        return 1
    return 0


def _self_test() -> int:
    # A digit-leading slug is landed under the prefix its module has.
    assert landed_filename("2_mace") == "plus_2_mace.rs"
    assert landed_filename("grizzly_bears") == "grizzly_bears.rs"
    assert landed_filename("override") == "override.rs"
    assert mod_slug("2_mace") == "plus_2_mace"

    # A card with two faces registers its front name.
    assert registered_name("Bonecrusher Giant // Stomp") == "Bonecrusher Giant"
    assert registered_name("Grizzly Bears") == "Grizzly Bears"

    names = {"Bonecrusher Giant": "arcana-cards/src/eld/bonecrusher_giant.rs"}
    # The same card from a later set collides, by its manifest name.
    assert name_collision(
        names, "Bonecrusher Giant // Stomp",
        "arcana-cards/src/woc/bonecrusher_giant_stomp.rs",
    ) == "arcana-cards/src/eld/bonecrusher_giant.rs"
    # Landing over its own file does not.
    assert name_collision(
        names, "Bonecrusher Giant // Stomp",
        "arcana-cards/src/eld/bonecrusher_giant.rs") is None
    assert name_collision(names, "Grizzly Bears", "x.rs") is None

    # Two cards of one name in one run: the second collides once the
    # first is recorded, as main() records each row it lands or plans.
    first = "arcana-cards/src/cmb2/pick_your_poison.rs"
    second = "arcana-cards/src/mkm/pick_your_poison.rs"
    assert name_collision(names, "Pick Your Poison", first) is None
    names[registered_name("Pick Your Poison")] = first
    assert name_collision(names, "Pick Your Poison", second) == first

    # The same two cases through main(), as a dry run over the catalog
    # as it stands: nothing is written. Three passed rows; the first is
    # a card the catalog holds under its front name, the other two share
    # a name no card has.
    import contextlib
    import io
    import tempfile
    assert (CARDS_SRC / "eld" / "bonecrusher_giant.rs").exists()
    rows = [
        (0, "woc", "bonecrusher_giant_stomp", "Bonecrusher Giant // Stomp"),
        (1, "zz1", "land_cards_self_test", "Land Cards Self Test"),
        (2, "zz2", "land_cards_self_test", "Land Cards Self Test"),
    ]
    with tempfile.TemporaryDirectory(prefix="land_cards_") as td:
        dump = Path(td)
        (dump / "manifest.jsonl").write_text("".join(
            json.dumps({"idx": i, "set": st, "slug": sl, "name": nm}) + "\n"
            for i, st, sl, nm in rows))
        (dump / "verify-report.jsonl").write_text("".join(
            json.dumps({"idx": i, "slug": sl, "name": nm,
                        "outcome": "passed"}) + "\n"
            for i, st, sl, nm in rows))
        for i, _, sl, _ in rows:
            (dump / f"{i:03d}_{sl}.rs").write_text("// self-test\n")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = main(["--dir", td])
    lines = [l.strip() for l in out.getvalue().splitlines()]
    assert code == 0, out.getvalue()
    assert any(l.startswith("SKIP  Bonecrusher Giant // Stomp: name already "
                            "in catalog as arcana-cards/src/eld/"
                            "bonecrusher_giant.rs") for l in lines), lines
    assert "PLAN  Land Cards Self Test  [zz1]" in lines, lines
    assert any(l.startswith("SKIP  Land Cards Self Test: name already in "
                            "catalog as arcana-cards/src/zz1/"
                            "land_cards_self_test.rs") for l in lines), lines
    assert not any("[zz2]" in l for l in lines), lines

    print("land_cards.py self-test OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
