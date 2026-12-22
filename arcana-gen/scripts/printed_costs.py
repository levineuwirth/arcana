#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Write arcana-cards/tests/printed_costs.tsv from Scryfall's oracle-cards file.

One line per card face: the card's name (its first face's), the face's name if
it differs, and the mana cost. Every card is listed, registered or not, so a new
card is checked as soon as it lands. Two cards that share a name have a line each.

    python3 arcana-gen/scripts/printed_costs.py target/scryfall-cache/oracle-cards.jsonl.gz
"""

import gzip
import json
import pathlib
import sys

NOT_CARDS = {"token", "double_faced_token", "art_series", "emblem", "front_card",
             "scheme", "planar", "vanguard"}
OUT = pathlib.Path(__file__).parents[2] / "arcana-cards/tests/printed_costs.tsv"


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
                lines.add(f"{name}\t{other}\t{face.get('mana_cost', '')}\n")
    OUT.write_text("".join(sorted(lines)), encoding="utf-8")
    print(f"{len(lines)} faces written to {OUT}")


if __name__ == "__main__":
    main()
