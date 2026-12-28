# Which cards are not done

`arcana-gen/scripts/card_status.py` answers this from the repository as it
stands. It stores nothing, and its output is not committed: every card PR
would conflict on it. Run it when you want the answer.

    python3 arcana-gen/scripts/card_status.py summary        # statuses, tags and their card counts
    python3 arcana-gen/scripts/card_status.py tag dont-untap  # the unfinished cards under one tag
    python3 arcana-gen/scripts/card_status.py card "Bark-Knuckle Boxer"
    python3 arcana-gen/scripts/card_status.py next 20         # the next 20 cards that are ready to write
    python3 arcana-gen/scripts/card_status.py list > target/card-status.tsv

It reads `arcana-cards/tests/printed_faces.tsv` for every card there is, the
card files for what is registered and their `GAP` notes,
`arcana-oracle/expected.tsv` for the scenarios that fail, and `arcana-core/src`
for what the engine has. A run takes about twenty seconds.

## The statuses

| Status | Meaning |
|---|---|
| not started | no card file |
| unfinished | the file has a `GAP` note |
| failing a scenario | no note, but one of the card's own scenarios (`scenarios/cards/<card>.yaml`) fails, prompts, panics or times out, in a class other than `adapter` and `oracle` |
| no known gap | none of the above |
| out of scope | its type, name or notes name a joke or digital-only mechanic (`OUT_OF_SCOPE` in the script) |

**"No known gap" does not mean checked.** It means the file has no note and
no scenario of the card's own fails. Nobody has compared the card with its
printed text, and most cards have no scenario.

A card with a note and a failing scenario is unfinished; `card` shows both.
Scenarios under `core`, `interactions` and `templates` name no single card and
are not counted against any.

## Tags, and "ready to write"

Each unfinished card gets a tag for every thing its notes say is in the way.
The tags are patterns over the notes (`TAGS` and `KEYWORDS` in the script); a
card whose notes match none is `unsorted`. Each tag has a probe, a name to
look for in the engine's source, and so one of three states:

| State | Meaning |
|---|---|
| landed | the engine has what the tag names |
| open | it does not |
| varies | the tag names an area of the rules (`target-filter`, `mana`); the engine has something there, and that says nothing of a given note |

A card is **ready to write** when all its tags have landed: its notes say the
engine lacks things it now has. This is a lead, not a proof. The probe finds a
name; whether that name does what this card needs is for you to read.

## Picking a group

1. Run `summary`. Take a tag whose state is `landed` and whose `ready` count
   is high; the `only` column says how many cards have no other tag.
2. Run `tag <name>`. Ready cards come first, those with fewest tags before
   the rest. Read a few notes against the engine. If the engine does not do
   what they need, the probe is wrong: fix it in `TAGS` and pick again.
3. Write the cards in one PR per tag, or per part of one. Remove each `GAP`
   note you close, and the card's lines in `arcana-oracle/expected.tsv` if its
   scenarios now pass.
4. For an `open` tag the work is in the engine first. Its card count is the
   yield; put it in the PR that lands the feature, and give the tag its probe.

`next N` skips the choosing: it lists ready cards across all tags, simplest
first.

## Writing a GAP note

The script reads these notes, and so does whoever picks the card up.

- Start a comment line with `GAP:` where the missing piece would go. One note
  for each missing thing.
- Quote the printed text that is not done, then say what the card does
  in its place.
- Name what you looked for in the engine and did not find: the enum variant,
  builder or helper. "No `Effect` to phase a permanent out" can be checked.
  "Not expressible in the demonstrated API" can not.
- Write the word only for a gap that is there. A comment such as "an earlier
  GAP said this was missing" makes the card unfinished again. When a gap is
  closed, delete the note.
- Don't call a mechanic Arena-only or a joke unless it is one: the script
  takes the card out of scope on those words.

```rust
// GAP: "Whenever you expend 4, this creature gains indestructible until end
// of turn." No trigger for mana spent in a turn (no `GameEvent` carries it);
// the ability is left out.
```

## When the tags are wrong

Notes word one gap a hundred ways, and the tags follow the notes as they
stand. If `summary` shows many `unsorted` cards, or a tag gathers notes that
are about something else, change the pattern in `TAGS`. Add a small case to
`arcana-gen/scripts/test_card_status.py` and run it:

    python3 -I arcana-gen/scripts/test_card_status.py
