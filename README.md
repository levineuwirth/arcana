# Arcana

A *Magic: The Gathering* rules engine in Rust — a rules-accurate core, a
generated card catalog of over 20,000 cards, a playable web client, and the
research it was built for.

For current project status see the latest dated audit under
[`docs/audits/`](docs/audits/); it supersedes the status/roadmap docs
named below.

## What's here

- **`arcana-core`** — a pure-Rust MTG rules engine. Deterministic step
  function, full turn structure, priority, stack, combat, continuous-effect
  layers, zones. ~60,000 lines, zero `unsafe`. No card-specific logic.
- **`arcana-cards`** — a generated card registry: **20,590 cards**
  implemented against the engine (of ~20,700+ card files on disk), produced
  by an agentic generation pipeline and gated by a behavioral-probe test
  (cards are resolved in a populated game state, not just type-checked, to
  catch silent no-op scripts).
- **`arcana-web`** — a playable browser client (axum + a vanilla-JS
  frontend): play solo against a bot, or start a LAN match with a friend via
  a 4-character lobby code. See [Quickstart](#quickstart-web-client) below.
- **`arcana-cli`** — developer/player tools: an interactive terminal game
  (`play`), self-play recording, replay viewing, and bot-strength evaluation
  (`selfplay` / `replay` / `eval` / `arena`).
- **`arcana-session`** — a session layer wrapping the pure engine step
  function for human-play flows (used by both `arcana-cli` and
  `arcana-web`).
- **`arcana-ai`** — RL-facing utilities: legal-action enumeration,
  observation encoding, information-set projection/determinization, and
  several search policies (flat Monte Carlo, PIMC, ISMCTS, a learned-value
  leaf). Also home to the frozen research code below.
- **`arcana-py`** — PyO3 bindings exposing a Gymnasium-compatible `MtgEnv`
  for Python-side experimentation.
- **`arcana-gen`** — the agentic card-generation pipeline: Scryfall
  ingestion, prompt rendering, subagent codegen, cargo-check + behavioral
  verify, and the bake-off/regen tooling used to grow the catalog.
- **`arcana-oracle`** — tests only: runs the rules scenarios of
  [PREME Oracle](https://github.com/PASDSALT/preme-oracle), written apart
  from this engine, against a committed list of expected outcomes
  ([its README](arcana-oracle/README.md)).

| Crate            | Role                                                                 |
| ---------------- | -------------------------------------------------------------------- |
| `arcana-core`    | Pure rules engine — state, turn structure, priority, stack, combat, layers, zones. |
| `arcana-cards`   | Generated card registry (20,590 cards), behavioral-probe gated.      |
| `arcana-ai`      | Legal-action enumeration, observation encoding, information sets, search policies; frozen RL research. |
| `arcana-py`      | PyO3 bindings exposing a Gymnasium-compatible `MtgEnv`.               |
| `arcana-gen`     | Agentic card-generation pipeline (Scryfall parsing, prompting, verify, regen). |
| `arcana-cli`     | Interactive play, self-play, replay, and bot-strength evaluation.    |
| `arcana-session` | Session layer wrapping the pure step function for human-play flows.  |
| `arcana-web`     | Browser client: solo-vs-bot and LAN 2-player over HTTP/WebSocket.    |
| `arcana-oracle`  | Tests only: runs the PREME Oracle rules scenarios and compares them with a committed list. |

## Quickstart: web client

```bash
cargo run -p arcana-web
```

Opens on `http://127.0.0.1:8080` by default, at the hub: the deck and the
opponent played last, with Play, and beneath it the four places (Games,
Analysis, Decks, Deckbuilder). Solo play works immediately; "Host or join a
match" gives a 4-character code the other player enters on their machine
(same LAN, or `HOST=0.0.0.0` — see below — plus port forwarding for anything
further).

Environment variables (all optional):

| Var | Effect | Default |
|---|---|---|
| `HOST` | Bind address. Set `0.0.0.0` to expose on the LAN so a friend can join. | `127.0.0.1` (loopback only) |
| `PORT` | Bind port. | `8080` |
| `ARCANA_ART_CACHE` | Directory for cached Scryfall card-art images. | `$HOME/.cache/arcana/art` (or a temp dir if `$HOME` is unset) |
| `ARCANA_GAME_STORE` | Directory of finished solo games, shown at `/games` (about 10 KB each), each with a review of the player's choices that the server makes once the game is over (`<id>.review.gz`, a few seconds of one core) and, once asked for on the game's page, one of the opponent's (`<id>.review-opponent.gz`). Empty keeps none. | `$HOME/.local/share/arcana/games` |
| `ARCANA_DECK_LIBRARY` | Directory of deck lists to play with and against, shown under Library on `/decks`: Arena or MTGO text files (`.txt`), one folder inside it per format, named for the format or its code (`Pioneer` or `PI`). Read once, when the library is first opened. Empty keeps none. | `$HOME/.local/share/arcana/library` |
| `MATCH_STATE_DIR` | Directory to persist networked matches and open lobbies to (opt-in; unset means both are memory-only and don't survive a restart). | unset |
| `MATCH_TIMEOUT_SECS` | How long a networked match waits for a vanished peer before reaping it, and how long an open lobby outlives its host's last poll. | `60` |

Solo-game routes (`/state`, `/action`, `/new`, `/games/store`, …) are restricted to the host
machine even on a LAN bind; the `/lobby/*` and `/m/*` networked-match routes
are the ones meant to be reachable by a guest.

The deckbuilder (`/deck`) searches the catalog with one line in Scryfall's
syntax, as far as the catalog answers it: a name, `t:`, `c:`, `id:`, `mv`,
`pow`, `tou`, `loy`, `r:` and `kw:`, with `-`, `or` and brackets. Rarity,
color identity and the mana a land makes come from
`arcana-web/data/card-facts.tsv`, made from Scryfall's oracle-cards file by

    SCRYFALL_ORACLE=<oracle-cards.jsonl.gz> \
      cargo test -p arcana-web --lib -- --ignored regenerate_card_facts

A card landed since the table was made is found by everything but rarity.

`/analysis` (`/records` until the hub, and still answered from there) reads
the kept games as one row per seat per game (`/records/store`, host only; column names follow 17Lands' public game data where the two agree)
and shows each list's record, how often its land drops for turns two to five
were made, and the games in which a card was stuck in hand on colors, beside
the odds the list alone entails. A list is its cards, whatever it is called;
a person's games and the bot's at each strength are never counted together.
The mana model on both sides is one mana of any color a land can make (a land
that finds another counts for each color it can find in the list), and no
mana from anything else.

## Quickstart: terminal play

```bash
cargo run -p arcana-cli -- play
```

Defaults to a human (you) vs. a bot (`snappy`, short-rollout value-MC).
Flags: `--p0 KIND --p1 KIND --seed N`, where `KIND` is one of
`human|snappy|pimc|mc|random`. Run `cargo run -p arcana-cli` with no
arguments for the full command list (`selfplay`, `replay`, `inspect`, `luck`,
`eval`, `arena`). `inspect` steps through recorded games and teacher-corpus shards in
the terminal, with the teacher's scores beside the moves made; `--second`
adds the same games' scores at another budget, and `--rank` then reports where
the two agree that another line was better, over every game. `luck` plays
bot games between two list files and prices each game's deal and each draw
for the turn against what could have come (`arcana-ai/src/drawluck.rs`): a
row a game and a row a draw, how much of the results' variance the luck
accounts for, and what each card was worth when it came.

## Build & test

```bash
cargo build --workspace
cargo test --workspace       # every crate's tests
cargo test -p arcana-core    # a specific crate
```

Tests tagged `#[ignore]` spawn external processes (cargo, network) and are
run explicitly:

```bash
cargo test -p arcana-gen --lib -- --ignored --test-threads=1
```

## Why this exists

*Magic: The Gathering* is one of the most computationally interesting
environments still missing a serious open RL benchmark: an enormous state
space, a high-branching contextual action space, large portions of hidden
state, and rules intricate enough that off-the-shelf simulators routinely
sacrifice fidelity for speed. That's the origin of this project — `arcana-core`
was built as an RL substrate first (deterministic step function,
information-set-projected observations, a pure step boundary), with
`arcana-ai` and `arcana-py` as the research-facing layers on top of it.

Performance targets were set early (>20,000 games/sec single-threaded,
<10 μs observation encoding, <20% PyO3 overhead) but were **never formally
measured** — the project's center of gravity shifted toward building out
the engine, the card catalog, and a playable client instead.

The RL research arcs that were run (self-play value-function learning,
deck-evaluation/deckbuilding) are **frozen as closed, documented negative
results** — see [`docs/rl-status.md`](docs/rl-status.md) and
[`docs/rl-benchmark.md`](docs/rl-benchmark.md) for what was tried and why
it's parked. The one live thread for a future resumption (PIMC action
distillation) is noted in [`docs/audit-2026-08.md`](docs/audit-2026-08.md).

Research resumed in October 2026 as A2, on a field of 64 MTGTop8 Pioneer
decks that the catalog covers in full. Its registered field experiment,
A2.2, played every pair of those decks under search and random referees;
its rows and readings are checked in under
[`docs/a2-field/results/`](docs/a2-field/results/README.md). Next is A2.3,
policy learning and comparison on a pinned engine, after a round of engine
fidelity repairs.

## Status & roadmap

The most recent audit is [`docs/audits/2026-10-06.md`](docs/audits/2026-10-06.md):
what works, what is broken, and what the evidence says about each
direction. Dated audits under `docs/audits/` are the status record; the
active work plan is maintained outside the repository and cites them.
`docs/audit-2026-08.md`, `STATUS_2026-04-21.md`, `KEYWORDS.md`, and
`ROADMAP.md` are earlier snapshots kept for history.

## License

The code is released under the [MIT License](LICENSE). *Magic: The
Gathering*, its card names and its oracle text are the property of
Wizards of the Coast; Arcana is unofficial Fan Content under the
[Fan Content Policy](https://company.wizards.com/en/legal/fancontentpolicy)
and is not approved or endorsed by Wizards. The web client's fonts and
mana symbols are vendored under their own licenses (the SIL Open Font
License, and MIT for the Mana stylesheet); see [`NOTICE`](NOTICE).

Source files name their license in an SPDX header, and
[`REUSE.toml`](REUSE.toml) covers the rest. For a new file, run
`python3 arcana-gen/scripts/spdx_headers.py`; CI fails without the header.

## Author

Levi Neuwirth — [ln@levineuwirth.org](mailto:ln@levineuwirth.org) · [levineuwirth.org](https://levineuwirth.org)
