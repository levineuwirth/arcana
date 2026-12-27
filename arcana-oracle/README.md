# arcana-oracle

Runs the rules scenarios of [PREME Oracle](https://github.com/PASDSALT/preme-oracle)
(Pat McGee, MIT) against Arcana. Each is a board, a list of moves and the
state the Comprehensive Rules expect, written apart from any engine. This
crate is tests only; the scenarios stay in their own repository, at the
commit `.github/workflows/ci.yml` pins.

## Running it

    git clone https://github.com/PASDSALT/preme-oracle ~/somewhere/preme-oracle
    git -C ~/somewhere/preme-oracle checkout <the commit ci.yml pins>
    PREME_ORACLE_DIR=~/somewhere/preme-oracle cargo test -p arcana-oracle -- --nocapture

Without `PREME_ORACLE_DIR` the test says it was skipped and passes. CI sets
`PREME_ORACLE_REQUIRED`, which makes that an error.

| Variable | Effect |
|---|---|
| `PREME_ORACLE_DIR` | the checkout to read |
| `PREME_ORACLE_REQUIRED=1` | fail if the checkout is not given |
| `PREME_ORACLE_ONLY=text` | run and print only the scenarios whose `file#id` contains the text |
| `PREME_ORACLE_TRACE=1` | print every action taken; use it with `ONLY` |
| `PREME_ORACLE_UPDATE=1` | rewrite `expected.tsv` from this run |

## What is checked

A scenario is selected when every card in its setup is registered. Anything
selected must pass or be listed in `expected.tsv`, with its outcome, a class
and a reason:

| Outcome | Meaning |
|---|---|
| `partial` | nothing failed, but some assertion or answer could not be checked |
| `fail` | the engine did something else |
| `prompt` | the engine asked a question the scenario does not answer |
| `unsupported` | this crate cannot set up or do what the scenario says |
| `panic`, `timeout` | the engine panicked, or ran for 60 seconds |

| Class | Whose fault |
|---|---|
| `engine` | the rules engine; the reason names the roadmap item |
| `card` | a card file; the reason names the item or the file's `GAP`, or says there is no item yet |
| `adapter` | this crate |
| `oracle` | the scenario, judged by the Comprehensive Rules |
| `untriaged` | nobody has looked; the reason is what the run said |

`adapter` is assigned by the crate only to `unsupported` scenarios and to
assertions it cannot check. The other classes are a person's judgment.

The reason of an `adapter` line on a `partial` or `unsupported` scenario is
the crate's own: what it could not do, or the keys it left unchecked. It
follows the run. To say more of such a scenario, give it another class.

The test fails when something unlisted does not pass, when something listed
passes, when an outcome is not the one listed, when the crate's own reason
for a line is not the one listed, or when fewer scenarios are selected than
before. The message prints the lines to add, remove or replace.

- **A repair** makes listed scenarios pass: remove their lines in the same
  commit.
- **New cards** make more scenarios run, and some will not pass. Read each,
  add its line with a class, and raise `selected`.
- `PREME_ORACLE_UPDATE=1` does both. It keeps the class and reason of a line
  whose outcome did not change, unless they are the crate's own. Read the
  diff before committing it.

## What to know when reading a failure

- Permanents are placed on the battlefield and do not enter it, so nothing
  that triggers on entering happens. Static abilities that a card installs
  through such a trigger are installed all the same.
- A token in a setup (`token_of: Dragon Fodder`) is the one its maker's card
  file makes, faults and all: some files make a Food that cannot be eaten.
  `tokens.rs` runs the maker's abilities in a scratch game to get it. A maker
  that makes none there, or several kinds without a `token_name`, leaves the
  scenario unsupported.
- An answer in a scenario's `choices` that the engine never asks for makes
  the scenario `partial`. That can be an engine fault.
- `trigger_order` lists abilities with the last one put on the stack first,
  as the stack is read. Arcana asks for one at a time, does not ask about
  alike ones, and with no order given takes its own. An order it had no
  question for counts as used if every ability it names went on the stack.
- `targets` follow the card's words in order, but the targets of one
  "target" ("two target creatures") have no order (601.2c, 115.3): any
  order names the same set.
- `activate` names an ability by the `line` of the card that prints it. The
  registry has no lines, so `printed.tsv` has them for each card with several
  activated abilities, and for one whose only ability is not the one asked
  for. Without a row the scenario is `which ability`. When a card file gains
  or loses an ability, or a new card needs a row, count the lines of its
  Oracle text, across faces, and write the line of each ability in the file's
  order; list a printed ability that the file lacks under `missing`.
- `cast` names a mode by its place among the card's bullets. `printed.tsv` has
  that too, under `modes`: Kolaghan's Command has its four in another order in
  its card file. A modal spell without a row, or cast without a `mode`, is
  `which mode`.
- `activate.sacrifice` is all that pays the cost, the source too when it is
  what a "sacrifice a creature" takes; "sacrifice this" is not named. If the
  scenario names nothing and there is a choice, it is `which sacrifice`.
- One printed ability can be several in the engine, one to a color. If more
  than one of them could be meant, the scenario stays `which ability`.
- The engine does not say what a pick is for, so a `sacrifice` answer fits
  any pick that offers those cards.
- "You may sacrifice a creature" is asked as yes or no and then as a pick.
  `sacrifice` answers both: names say yes, and an empty list says no.
- A cost the scenario says nothing of ("you may pay {R}", ward) is declined
  when the player has no way to pay it, and is `prompt` when they have. No
  way means that no use of the mana abilities the engine lists for them, from
  any permanent and in any order, gets the payment listed. Past 4,096 sets of
  them nothing is known and it is `prompt`.
- A scenario with `step: start` begins with the opening hands drawn and the
  chooser asked who goes first. The engine lists one set of cards for the
  bottom of a library after a mulligan and takes any legal one, so a set is
  refused when the engine's check says so.
- A scenario that starts in another step (`upkeep`, `draw`,
  `beginning_of_combat`, `end`) starts with priority there: what triggers as
  the step begins has not triggered. `pregame` is after the mulligans, with
  the hands as given. Steps inside a combat stay unsupported.
