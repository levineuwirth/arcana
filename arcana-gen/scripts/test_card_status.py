#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Checks for card_status.py on a made-up repository of seven cards.

    python3 -I arcana-gen/scripts/test_card_status.py

Nothing here reads the real catalog: the cards, the scenarios and the engine
source are written to a temporary directory.
"""

import importlib.util
import io
import os
import pathlib
import sys
import tempfile
import textwrap
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("card_status", os.path.join(HERE, "card_status.py"))
cs = importlib.util.module_from_spec(spec)
sys.modules["card_status"] = cs  # dataclasses look their module up by name
spec.loader.exec_module(cs)


def card_file(name, body=""):
    return textwrap.dedent(f"""\
        // SPDX-FileCopyrightText: 2026 Levi Neuwirth
        // SPDX-License-Identifier: MIT
        //! {name} — a card.
        {body}
        pub fn register(reg: &mut CardRegistry) -> CardId {{
            let name = reg.interner_mut().intern("{name}");
            let bear = reg.interner_mut().intern("Bear");
            reg.register(CardDefinition::new(name, chars))
        }}
        """)


CARDS = {
    # No note, no scenario.
    "plain_bear": card_file("Plain Bear"),
    # A stale note: the made-up engine has the anthem.
    "glory_bear": card_file("Glory Bear", '    // GAP: static "Other Bears you control get +1/+1" — no anthem\n'
                                          "    // primitive in the demonstrated API."),
    # A note the made-up engine does not answer.
    "echo_bear": card_file("Echo Bear", "//! GAP: Echo {2} is not a usable keyword."),
    # No note, but a scenario of its own fails.
    "broken_bear": card_file("Broken Bear"),
    # A digital-only mechanic.
    "arena_bear": card_file("Arena Bear", "    // GAP: conjure a card named Plain Bear — not modeled."),
}
PRINTED = ["Plain Bear", "Glory Bear", "Echo Bear", "Broken Bear", "Arena Bear", "Missing Bear"]
EXPECTED = textwrap.dedent("""\
    # comment
    scenarios\t10
    scenarios/cards/broken-bear.yaml\tdies-twice\tfail\tuntriaged\tstep 2 expect: 1, not 0
    scenarios/cards/plain-bear.yaml\tcannot-set-up\tunsupported\tadapter\tactivate.from
    scenarios/cards/plain-bear.yaml\tbad-scenario\tfail\toracle\tthe scenario is wrong
    scenarios/core/combat.yaml\tfirst-strike\tfail\tengine\tnames no card
    """)
ENGINE = textwrap.dedent("""\
    pub enum ContinuousEffectKind { FilteredPump, AnthemForController }
    // Echo is not here: pub enum Nothing { Echo }
    pub enum KeywordAbility { Flying, Kicker(ManaCost), Offspring(ManaCost), }
    fn uses(k: &KeywordAbility) { matches!(k, KeywordAbility::Flying | KeywordAbility::Kicker(_)); }
    const GLOSSARY: &[&str] = &["Offspring"];
    pub enum Effect { DrawCards { n: u32 }, }
    """)


def make_repo(root: pathlib.Path):
    src = root / "arcana-cards/src"
    (src / "tst").mkdir(parents=True)
    (src / "lib.rs").write_text("pub mod tst;\npub mod generated;\npub mod register_all;\n")
    (src / "tst/mod.rs").write_text("".join(f"pub mod {slug};\n" for slug in CARDS))
    for slug, source in CARDS.items():
        (src / "tst" / f"{slug}.rs").write_text(source)
    # A file no mod.rs declares is not registered.
    (src / "tst/stray_bear.rs").write_text(card_file("Stray Bear"))
    (root / "arcana-cards/tests").mkdir()
    lines = [f"{name}\t\t{{1}}{{G}}\tG\t2\t2\t\t\tCreature — Bear\n" for name in PRINTED]
    lines.append("Ferris Wheel\t\t\t\t\t\t\t\tArtifact — Attraction\n")
    (root / "arcana-cards/tests/printed_faces.tsv").write_text("".join(lines))
    (root / "arcana-oracle").mkdir()
    (root / "arcana-oracle/expected.tsv").write_text(EXPECTED)
    (root / "arcana-core/src").mkdir(parents=True)
    (root / "arcana-core/src/engine.rs").write_text(ENGINE)


class Notes(unittest.TestCase):
    def test_a_note_runs_to_the_end_of_its_comment(self):
        self.assertEqual(cs.gap_notes(CARDS["glory_bear"]),
                         ['GAP: static "Other Bears you control get +1/+1" — no anthem primitive in the '
                          "demonstrated API."])

    def test_notes_are_cut_at_bullets_and_kept_once(self):
        source = textwrap.dedent("""\
            //! Some Card.
            //! * Flying is wired.
            //! * Echo {2} — GAP: not a keyword.
            //!
            //! GAP: no anthem.
            fn f() {
                let x = 1; // GAP: no anthem.
                // An ordinary comment.
            }
            """)
        self.assertEqual(cs.gap_notes(source), ["Echo {2} — GAP: not a keyword.", "GAP: no anthem."])

    def test_a_file_without_the_word_has_no_notes(self):
        self.assertEqual(cs.gap_notes(CARDS["plain_bear"]), [])
        self.assertEqual(cs.gap_notes("// Spark Gap, a card name\n"), [])

    def test_the_name_is_the_first_face(self):
        self.assertEqual(cs.card_name(CARDS["plain_bear"]), "Plain Bear")
        self.assertEqual(cs.card_name('let front_name = reg.interner_mut().intern("Fire");\n'
                                      'let back_name = reg.interner_mut().intern("Ice");'), "Fire")
        self.assertEqual(cs.card_name(r'let name = reg.interner_mut().intern("\"Ach! Hans, Run!\"");'),
                         '"Ach! Hans, Run!"')

    def test_slug(self):
        self.assertEqual(cs.slug("Bark-Knuckle Boxer"), "bark-knuckle-boxer")
        self.assertEqual(cs.slug("Alania's Pathmaker"), "alanias-pathmaker")
        self.assertEqual(cs.slug("Lim-Dûl the Necromancer"), "lim-dul-the-necromancer")


class List(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.repo = pathlib.Path(cls.tmp.name)
        make_repo(cls.repo)
        cls.cards = {c.name: c for c in cs.build(cls.repo)}

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_command(self, *argv):
        out = io.StringIO()
        code = cs.main(list(argv), out=out, repo=self.repo)
        return code, out.getvalue()

    def test_each_card_has_one_status(self):
        self.assertEqual({name: c.status for name, c in self.cards.items()}, {
            "Plain Bear": cs.NO_KNOWN_GAP,
            "Glory Bear": cs.UNFINISHED,
            "Echo Bear": cs.UNFINISHED,
            "Broken Bear": cs.FAILING,
            "Arena Bear": cs.OUT,
            "Missing Bear": cs.NOT_STARTED,
            "Ferris Wheel": cs.OUT,
        })

    def test_an_undeclared_file_is_not_registered(self):
        self.assertNotIn("Stray Bear", self.cards)

    def test_only_a_cards_own_failures_count(self):
        self.assertEqual(self.cards["Broken Bear"].scenarios, ["dies-twice: fail, untriaged: step 2 expect: 1, not 0"])
        self.assertEqual(self.cards["Plain Bear"].scenarios, [])

    def test_out_of_scope_says_why(self):
        self.assertEqual(self.cards["Arena Bear"].scope, "digital: conjure")
        self.assertEqual(self.cards["Ferris Wheel"].scope, "joke: attractions")

    def test_a_tag_the_engine_has_makes_the_card_ready(self):
        glory = self.cards["Glory Bear"]
        self.assertEqual(glory.tags, [("static-anthem", cs.LANDED)])
        self.assertTrue(glory.ready)

    def test_a_tag_the_engine_lacks_does_not(self):
        echo = self.cards["Echo Bear"]
        self.assertIn(("kw-echo", cs.OPEN), echo.tags)
        self.assertFalse(echo.ready)

    def test_a_name_in_a_comment_is_no_evidence(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        self.assertNotIn("Echo", engine.variants())
        self.assertIn("Kicker", engine.variants())
        self.assertFalse(engine.found(r"\bEcho\b"))

    def test_an_area_tag_never_makes_a_card_ready(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        tags = cs.tag_notes(['GAP: "target creature with power 2 or less" — no target filter.'], cs.all_tags(), engine)
        self.assertIn("target-filter", [t for t, _ in tags])
        self.assertNotIn(cs.LANDED, [state for t, state in tags if t == "target-filter"])

    def test_a_single_missing_piece_keeps_a_card_from_ready(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        for note, tag in [
            ('GAP: static "This creature must be blocked if able" — no Effect.', "must-be-blocked"),
            ('GAP: "it triggers an additional time" — not expressible.', "trigger-doubling"),
            ("GAP: the Wolf is not legendary; `TokenDefinition` has no supertypes.", "legendary-token"),
            ("GAP: \"can't have or gain flying\".", "keyword-lock"),
            ("GAP: the engine finds none for a granted ability, and counters it.", "granted-ability-target"),
            ("GAP: keyword — Sneak {B} (alternative-cast keyword; no KeywordAbility variant).", "sneak"),
            ("GAP: no documented X accessor on PendingTrigger.", "variable-cost"),
            ('GAP: "if this creature was kicked, it enters with two +1/+1 counters" — not expressible.', "enters-with-if"),
            ('GAP: "its activated abilities can\'t be activated" has no builder.', "cant-activate"),
        ]:
            self.assertIn((tag, cs.OPEN), cs.tag_notes([note], cs.all_tags(), engine), note)

    def test_a_keyword_nothing_reads_is_not_there(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        self.assertIn("Kicker", engine.variants())
        self.assertNotIn("Offspring", engine.variants())

    def test_a_card_named_sneak_does_not_ask_for_the_keyword(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        note = "Aarakocra Sneak — `{3}{U}` 1/4. When this creature enters, you take the initiative (GAP)."
        self.assertNotIn("sneak", [t for t, _ in cs.tag_notes([note], cs.all_tags(), engine)])

    def test_a_note_no_tag_matches_is_unsorted(self):
        engine = cs.Engine(self.repo / "arcana-core/src")
        self.assertEqual(cs.tag_notes(["GAP: zzz."], cs.all_tags(), engine), [(cs.UNSORTED, cs.OPEN)])

    def test_summary_says_no_known_gap_is_not_checked(self):
        code, text = self.run_command("summary")
        self.assertEqual(code, 0)
        self.assertIn("7 cards", text)
        self.assertIn(cs.NOT_CHECKED, text)
        self.assertRegex(text, r"static-anthem +1 +1 +1 +landed")
        self.assertRegex(text, r"kw-echo +1 +0 +\d +open")
        self.assertIn("digital: conjure", text)

    def test_tag_lists_its_cards_with_their_notes(self):
        code, text = self.run_command("tag", "static-anthem")
        self.assertEqual(code, 0)
        self.assertIn("Glory Bear  [unfinished, ready to write]", text)
        self.assertIn("note: GAP: static", text)
        self.assertNotIn("Echo Bear", text)
        self.assertEqual(self.run_command("tag", "no-such-tag")[0], 1)

    def test_card_by_name(self):
        code, text = self.run_command("card", "plain bear")
        self.assertEqual(code, 0)
        self.assertIn("Plain Bear  [no known gap]", text)
        self.assertIn(cs.NOT_CHECKED, text)
        self.assertIn("scenario: dies-twice", self.run_command("card", "Broken Bear")[1])
        self.assertEqual(self.run_command("card", "No Such Card")[0], 1)

    def test_next_gives_only_ready_cards(self):
        code, text = self.run_command("next", "5")
        self.assertEqual(code, 0)
        self.assertIn("Glory Bear", text)
        self.assertNotIn("Echo Bear", text)

    def test_list_has_a_line_a_card(self):
        code, text = self.run_command("list")
        self.assertEqual(len(text.splitlines()), 1 + 7)


class Tables(unittest.TestCase):
    def test_tag_names_are_unique(self):
        names = [t.name for t in cs.all_tags()]
        self.assertEqual(len(names), len(set(names)))

    def test_area_tags_exist(self):
        self.assertLessEqual(cs.AREA, {t.name for t in cs.all_tags()})


if __name__ == "__main__":
    unittest.main()
