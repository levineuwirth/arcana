#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Put the SPDX copyright and license header on every source file.

    spdx_headers.py            # add the header where it is missing
    spdx_headers.py --check    # list the files that lack it; exit 1 if any

Works on the files git tracks, by extension. A file that names a license
already is left alone, so running it again changes nothing. Files that cannot
carry a comment, the research records under docs/, and third-party files are
described in REUSE.toml instead. `land_cards.py` and `gen_register_all.py`
take the header for the files they write from here.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
# REUSE-IgnoreStart
TAGS = (
    "SPDX-FileCopyrightText: 2026 Levi Neuwirth",
    "SPDX-License-Identifier: MIT",
)
# REUSE-IgnoreEnd
# Comment opener and closer for each kind of source file.
COMMENTS = {
    ".rs": ("// ", ""),
    ".js": ("// ", ""),
    ".mjs": ("// ", ""),
    ".py": ("# ", ""),
    ".sh": ("# ", ""),
    ".lsf": ("# ", ""),
    ".css": ("/* ", " */"),
    ".html": ("<!-- ", " -->"),
}
# Records that are not edited, and third-party files under their own licenses.
EXCLUDED = ("docs/", "arcana-web/static/assets/")
# What has to stay ahead of the header: a `#!` line, or the doctype.
FIRST_LINE = re.compile(r"(#!(?!\[)|<!doctype )[^\n]*\n", re.I)


def header(suffix: str) -> str:
    opener, closer = COMMENTS[suffix]
    return "".join(f"{opener}{tag}{closer}\n" for tag in TAGS)


def has_header(text: str) -> bool:
    # REUSE-IgnoreStart
    return "SPDX-License-Identifier:" in "\n".join(text.split("\n", 5)[:5])
    # REUSE-IgnoreEnd


def with_header(text: str, suffix: str) -> str:
    """`text` with the header, or as it is if it has one."""
    if has_header(text):
        return text
    first = FIRST_LINE.match(text)
    at = first.end() if first else 0
    return text[:at] + header(suffix) + text[at:]


def source_files() -> list[Path]:
    out = subprocess.run(["git", "ls-files", "-z"], cwd=REPO, check=True, capture_output=True)
    names = [n for n in out.stdout.decode().split("\0") if n and not n.startswith(EXCLUDED)]
    return [REPO / n for n in names if Path(n).suffix in COMMENTS and (REPO / n).is_file()]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--check", action="store_true", help="change nothing; exit 1 if any file lacks the header")
    args = ap.parse_args()
    files = source_files()
    missing = 0
    for path in files:
        # Bytes, so that line endings stay as they are.
        text = path.read_bytes().decode()
        if has_header(text):
            continue
        missing += 1
        if args.check:
            print(path.relative_to(REPO))
        else:
            path.write_bytes(with_header(text, path.suffix).encode())
    print(f"{len(files)} source files, {missing} {'without the header' if args.check else 'given the header'}",
          file=sys.stderr)
    return 1 if args.check and missing else 0


if __name__ == "__main__":
    raise SystemExit(main())
