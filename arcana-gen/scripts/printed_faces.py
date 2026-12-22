#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Write arcana-cards/tests/printed_faces.tsv from Scryfall's oracle-cards file.

One line per card face: the card's name (its first face's), the face's name if
it differs, the mana cost, the colors, the power, toughness, starting loyalty
and defense as printed, each empty if the face has none, and the type line.
Every card is listed, registered or not, so a new card is checked as soon as it
lands. Two cards that share a name have a line each.

    python3 arcana-gen/scripts/printed_faces.py target/scryfall-cache/oracle-cards.jsonl.gz
"""

import gzip
import json
import pathlib
import sys

NOT_CARDS = {"token", "double_faced_token", "art_series", "emblem", "front_card",
             "scheme", "planar", "vanguard"}
OUT = pathlib.Path(__file__).parents[2] / "arcana-cards/tests/printed_faces.tsv"


def colors(card, face):
    """A face's own colors.

    Scryfall lists none for the halves of a split, adventure or prepare card:
    there a color indicator gives them, or else the half's cost. The bottom
    half of a flip card has no cost and keeps the card's colors (CR 710.1c).
    """
    if "colors" in face:
        listed = face["colors"]
    elif "color_indicator" in face:
        listed = face["color_indicator"]
    elif card["layout"] in {"split", "adventure", "prepare"}:
        listed = face.get("mana_cost", "")
    else:
        listed = card.get("colors", [])
    return "".join(c for c in "WUBRG" if c in listed)


def main():
    lines = set()
    with gzip.open(sys.argv[1], "rt", encoding="utf-8") as cards:
        for line in cards:
            line = line.strip().rstrip(",")
            if not line.startswith("{"):
                continue
            card = json.loads(line)
            if card["layout"] in NOT_CARDS or card.get("type_line") == "Card":
                continue
            faces = card.get("card_faces") or [card]
            name = faces[0]["name"]
            for face in faces:
                other = "" if face["name"] == name else face["name"]
                numbers = [face.get(k, "") for k in ("power", "toughness", "loyalty", "defense")]
                lines.add("\t".join([name, other, face.get("mana_cost", ""), colors(card, face), *numbers,
                                     face["type_line"]]) + "\n")
    OUT.write_text("".join(sorted(lines)), encoding="utf-8")
    print(f"{len(lines)} faces written to {OUT}")


if __name__ == "__main__":
    main()
