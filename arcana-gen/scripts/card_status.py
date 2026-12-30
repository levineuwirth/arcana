#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Levi Neuwirth
# SPDX-License-Identifier: MIT
"""Which cards are not done, read from the repository as it stands.

    python3 arcana-gen/scripts/card_status.py summary
    python3 arcana-gen/scripts/card_status.py tag static-anthem
    python3 arcana-gen/scripts/card_status.py card "Bark-Knuckle Boxer"
    python3 arcana-gen/scripts/card_status.py next 20
    python3 arcana-gen/scripts/card_status.py list > target/card-status.tsv

Nothing is stored: every command reads

  * arcana-cards/tests/printed_faces.tsv   every card there is
  * arcana-cards/src/<set>/<card>.rs       the registered ones and their GAP notes
  * arcana-oracle/expected.tsv             the scenarios that do not pass
  * arcana-core/src                        what the engine has by now

and gives each card one status:

  not started         no card file
  unfinished          its file has a GAP note
  failing a scenario  no GAP note, but a scenario of its own does not pass
  no known gap        none of the above. Nobody has checked the card: it only
                      has no note and no failing scenario of its own
  out of scope        its type, name or notes name a joke or digital-only
                      mechanic (OUT_OF_SCOPE below)

A scenario counts against a card when it is one of scenarios/cards/<card>.yaml
and its outcome is fail, prompt, panic or timeout in a class other than adapter
or oracle. Scenarios elsewhere name no single card and are not counted.

An unfinished card gets a tag for each thing its notes say is in the way
(TAGS below). A tag has landed when the engine has what the tag's probe looks
for; a tag that names a whole area of the rules never lands, it "varies".
A card whose tags have all landed is READY TO WRITE: its notes are probably
stale. A probe finds a name in the engine's source, so "ready" is a
lead to follow and not a proof: read the note against the engine before you
believe it. docs/card-status.md says how to work from this.
"""

from __future__ import annotations

import argparse
import collections
import dataclasses
import functools
import pathlib
import re
import sys
import unicodedata

REPO = pathlib.Path(__file__).resolve().parents[2]

NOT_STARTED, UNFINISHED, FAILING, NO_KNOWN_GAP, OUT = (
    "not started", "unfinished", "failing a scenario", "no known gap", "out of scope")
STATUSES = [NOT_STARTED, UNFINISHED, FAILING, NO_KNOWN_GAP, OUT]
NOT_CHECKED = ('"no known gap" is not "checked": the card has no GAP note and no failing '
               "scenario of its own, and nobody has compared it with its printed text.")

# ---------------------------------------------------------------------------
# "Echo {3} is not a usable keyword": the keyword a note says is missing.
NAMED_KEYWORD = (r"\b([A-Z][a-z]+(?: [a-z]+)?)(?: \{[^}]*\}| \d+| [A-Z])* (?:is|are|—|-) (?:not|no)\b"
                 r".{0,40}\b(?:keyword|KeywordAbility|mechanic)")

# Out of scope: joke and digital-only mechanics. (reason, where, pattern);
# `where` is "type" (the printed type line), "name" or "note" (a GAP note).
# A registered card with no GAP note is never out of scope: it is written.
# ---------------------------------------------------------------------------
OUT_OF_SCOPE = [(reason, where, re.compile(pattern, re.I)) for reason, where, pattern in [
    # Joke (Un-set, playtest and holiday cards).
    ("joke: attractions", "type", r"\bAttraction\b"),
    ("joke: attractions", "note", r"\battractions?\b|\bopen an attraction|\broll to visit"),
    ("joke: contraptions", "type", r"\bContraption\b"),
    ("joke: contraptions", "note", r"\bcontraptions?\b|\bassembl(e|es|ing) "),
    ("joke: stickers", "type", r"\bStickers\b"),
    ("joke: stickers", "note", r"\bstickers?\b|\btickets? counters?\b|\{TK\}"),
    ("joke: host and augment", "type", r"\bHost\b"),
    ("joke: host and augment", "note", r"\baugment\b|\bhost creature\b"),
    ("joke: half numbers", "note", r"½|\bhalf (a |an )?(point|mana|damage|life)\b|\bone-half\b"),
    ("joke: Un-set rules (dexterity, art, watermarks, the real world)", "note",
     r"\bun-?set\b|\bsilver[- ]border|\bacorn\b|\bunfinity\b|\bunhinged\b|\bunglued\b|\bunsanctioned\b|\bdexterity\b"
     r"|\bphysical(ly)?\b|\bwatermarks?\b|\bflavor text\b|\bcollector number\b|\bart box\b|\bin (its|their) art\b"
     r"|\bout loud\b|\bhigh[- ]five\b|\bwearing\b|\bclothing\b|\breal[- ]world\b|\bjoke (card|keyword|mechanic)"),
    ("joke: playtest cards as a card type", "note", r"\bplaytest cards?\b"),
    # Digital only (Arena and Alchemy).
    ("digital: rebalanced Alchemy card", "name", r"^A-"),
    ("digital: conjure", "note", r"\bconjur(e|es|ed|ing)\b"),
    ("digital: seek", "note", r"\bseeks? (a|an|two|three|four|five|x|\d+)\b|\bseek (is|mechanic|effect|has)\b|\"seek\"|\bno seek\b"),
    ("digital: perpetual changes", "note", r"\bperpetual(ly)?\b"),
    ("digital: spellbook and draft from it", "note", r"\bspellbooks?\b|\bdraft(s|ed)? a card\b"),
    ("digital: intensity", "note", r"\bintensity\b|\bintensif"),
    ("digital: specialize", "note", r"\bspecializ(e|es|ed|ing)\b"),
    ("digital: boons", "note", r"\bone-time boon\b|\bboon (emblem|effect|ability)\b"),
    ("digital: double team", "note", r"\bdouble team\b"),
    ("digital: heist", "note", r"\bheist(s|ed)?\b"),
    ("digital: incorporate", "note", r"\bincorporat(e|es|ed|ing)\b"),
    ("digital: starting player and sideboard reads", "note", r"\bstarting player\b"),
]]


# ---------------------------------------------------------------------------
# Tags. (tag, pattern over a GAP note, probe, what the tag means).
#
# A probe is a list of regexes: the tag has landed when every one is found in
# arcana-core/src, comments left out. `None` means the engine has nothing
# for it yet. `KW` means "a KeywordAbility variant of this name" (see
# KEYWORDS, which is turned into one tag a keyword). Every pattern is tried on
# every note; a card carries each tag that matches any of its notes, and
# "unsorted" if none does. Keep a pattern to what the rules text says is
# missing, not to how the note words it: notes word it a hundred ways.
# ---------------------------------------------------------------------------
TAGS = [
    # -- static abilities ---------------------------------------------------
    ("static-anthem",
     r"\banthem\b|\b(creatures?|permanents?|tokens?|\w+s) (you|your opponents|an opponent|they) control(s)? gets? [+-]"
     r"|\bother \w+( \w+)? creatures? (you control )?get|\bstatic (buff|pump|\+)|\bget [+-]\d+/[+-]\d+\b.{0,40}\bstatic\b"
     r"|\bstatic\b.{0,60}\bgets? [+-](\d+|x)/[+-](\d+|x)",
     [r"\bFilteredPump\b", r"\bAnthemForController\b"],
     "a static +N/+N to a group of permanents"),
    ("static-keyword-grant",
     r"\b(you control|creatures|permanents|\w+s) (have|has) (flying|first strike|double strike|deathtouch|haste|hexproof"
     r"|indestructible|lifelink|menace|reach|trample|vigilance|flash|defender|shroud|protection|ward)"
     r"|\bstatic keyword[- ]grant|\bkeyword[- ]grant(ing)? static|\bstatic\b.{0,60}\b(have|has|gain|grant)s? \w+( strike)?\b.{0,12}$",
     [r"\bFilteredGrantKeyword\b"],
     "a static keyword for a group of permanents"),
    ("static-conditional",
     r"\bas long as\b|\bconditional (static|continuous|self|anthem|pump|keyword|buff)",
     [r"\bConditionalSelf\b", r"\bWhileCondition\b"],
     "a static ability that holds only while a condition does"),
    ("attack-block-restriction",
     r"\bcan'?t (attack|block)\b|\b(attack|block)(ing)? (restriction|requirement|constraint)|\bmust (attack|block)\b"
     r"|\battacks? each (combat|turn)\b|\bmust be blocked\b|\battack tax\b|\bcan'?t be blocked (by|except|unless)\b"
     r"|\bconditional (evasion|unblockab)|\bblocks? each (combat|turn)\b|\blure\b|\bcan block (an )?(additional|any number)",
     [r"\bFilteredCantAttack\b", r"\bFilteredCantBlock\b", r"\bFilteredMustAttack\b",
      r"\bAttackTax\b", r"\bFilteredMaxBlockers\b"],
     "who can or must attack or block"),
    ("dont-untap",
     r"\b(doesn'?t|don'?t|does not|do not) untap\b|\buntap step\b|\buntaps? during\b",
     [r"\bFilteredDontUntap\b", r"\bDontUntapTarget\b", r"\bFilteredUntapInOthersUntapStep\b"],
     "untap-step changes"),
    ("cost-change",
     r"\bcosts? (\{[^}]+\}|x|\w+)* ?(less|more)\b|\bcost[- ](reduc|increas|modif|discount|tax)|\baffinity\b"
     r"|\bcosts? .{0,40}\b(less|more) to (cast|activate)\b|\breduc(e|es|ed|tion) .{0,20}\bcost",
     [r"\bSpellCostModifier\b", r"\bAbilityCostModifier\b", r"\bwith_spell_cost_reduction\b"],
     "a spell or ability costs more or less"),
    ("cast-restriction",
     r"\bcan'?t (be )?cast\b|\bcast (this spell |it )?only\b|\bcan'?t cast\b|\bcast(ing)? (restriction|timing)"
     r"|\bas though (it|they) had flash\b|\bcast .{0,30}only (during|if|before|after)\b"
     r"|\bcan'?t cast more than\b|\bonly one spell\b",
     [r"\bCastRestriction\b", r"\bSpellCastLimit\b", r"\bCastAsThoughFlash\b"],
     "when or whether a spell may be cast"),
    ("activation-restriction",
     r"\bactivate (this ability |it )?only\b|\bactivation (restriction|condition|timing|limit|gate|window)"
     r"|\bonly once each turn\b|\bonce[- ]per[- ]turn\b|\bonly as a sorcery\b|\bsorcery[- ]speed\b|\bonly during\b"
     r"|\bactivated abilities can'?t be activated\b",
     [r"\bactivation_condition\b", r"\bonce_per_turn\b"],
     "when an ability may be activated"),
    ("hand-size", r"\b(maximum )?hand size\b", [r"\bMaxHandSize\b"], "maximum hand size"),
    ("lose-abilities",
     r"\bloses? all (other )?abilities\b|\bloses? (flying|defender|\w+)\b.{0,30}\b(static|until)",
     [r"\bFilteredLoseAllAbilities\b", r"\bFilteredRemoveKeyword\b"],
     "removing abilities or keywords"),
    ("type-or-color-change",
     r"\bbecomes? an? .{0,40}\b(creature|artifact|land|enchantment)\b|\banimat(e|es|ed|ion)\b|\bman-?land\b"
     r"|\bis every creature type\b|\b(are|is|becomes?) (also |all )?(a |an )?\w+ in addition\b|\bin addition to its other types\b"
     r"|\bbecomes? (the color|colorless|white|blue|black|red|green)\b|\bset(s|ting)? (its )?(base )?(power|p/t)|\bbase power and toughness\b"
     r"|\bswitch(es)? .{0,20}power and toughness\b|\btype[- ]chang|\bcolor[- ]chang|\bland(s)? (is|are|becomes?) \w+s?\b",
     [r"\bFilteredAddType\b", r"\bSetCardTypesTarget\b", r"\bFilteredSetBasePt\b",
      r"\bSetColor\b", r"\bSetLandTypesTarget\b"],
     "changing types, colors or base power and toughness"),
    ("star-pt",
     r"\bcharacteristic[- ]defining\b|\bCDA\b|\b\*/\*|\bpower and toughness (are )?each equal\b|\bpower (is )?equal to the number",
     [r"\bSetBasePtFromCda\b"],
     "power or toughness defined by a count"),
    # -- costs --------------------------------------------------------------
    ("additional-cost",
     r"\badditional (cast(ing)? )?cost\b|\bas an additional\b",
     [r"\bSpellAdditionalCost\b", r"\bwith_additional_cost\b"],
     "an additional cost to cast"),
    ("alternative-cost",
     r"\balternat(iv)?e (cast(ing)? )?(cost|cast)|\brather than pay\b|\bwithout paying (its|their) mana cost\b.{0,40}\bif\b"
     r"|\bpitch\b|\bfree[- ]cast\b",
     [r"\bFreeCastCondition\b", r"\bwith_free_cast_from_hand\b"],
     "an alternative cost to cast"),
    ("variable-cost",
     r"\b(tap|remove|sacrifice|discard|exile|pay|reveal) (x|any number of)\b|\bvariable[- ](x|count|cost|amount|number)"
     r"|\bx[- ](cost|variable|scaled|bound)|\bX is (the|chosen)|\b(dynamic|variable)[- ]x\b|\{x\}"
     r"|\bx[- ]?(value|accessor)\b|\bspell'?s x\b|\bcast[- ]time x\b|\benters with x\b",
     None,
     "a cost paid X times, or X read by the effect"),
    ("cost-sacrifice-discard-tap",
     r"\b(sacrifice|discard|tap) (a|an|another|two|three|\d+) .{0,60}: |\b(sacrifice|discard|tap)[- ](other|another|cost)\b"
     r"|\bexile .{0,30}cards? from (your|a) graveyard: |\bpay \d+ life: |\bsac(rifice)? cost\b|\bActivationCost\b|\bactivation ?cost\b",
     [r"\bsacrifice_other\b", r"\bdiscard_other\b", r"\btap_other_count\b", r"\bexile_graveyard_other\b"],
     "an activation cost of sacrificing, discarding, tapping others, paying life or exiling from a graveyard"),
    ("cost-other",
     r"\b(return|put|exile|reveal|untap) .{0,50}(from your hand|to (its|their) owner'?s? hand|you control)\b.{0,20}: "
     r"|\bremove .{0,20}counters? from (a|another|among) .{0,40}: |\{q\}|\buntap symbol\b|\breveal .{0,40}\bas a cost\b"
     r"|\bcost component\b|\bnon-?mana cost\b|\bexile .{0,30}from your hand: |\bunattach\b|\bbehold\b",
     None,
     "an activation cost of returning, revealing, untapping, exiling from hand or removing counters from others"),
    ("optional-payment",
     r"\bmay pay\b|\bunless (you|they|that player|its controller|any player|an opponent) (pays?|sacrifices?|discards?)\b"
     r"|\bif you do\b|\boptional (cost|payment)|\bOptionalPayment",
     [r"\bOptionalPayment\b", r"\bCounterUnlessPays\b", r"\bMay\b"],
     "\"you may pay ... if you do\" and \"unless ... pays\""),
    # -- triggers -----------------------------------------------------------
    ("modal-ability",
     r"\bmodal\b|\bchoose (one|two|up to|one or (both|more))\b|\bmodes?\b",
     [r"\bwith_trigger_modes\b", r"\bwith_mode_effects\b"],
     "a triggered or activated ability with modes"),
    ("intervening-if",
     r"\bintervening[- ]?if\b|\bintervening\b|\bif[- ]clause\b|\bfires? unconditionally\b|\bgate(d)? on\b",
     [r"\bInterveningIfFn\b"],
     "a trigger's \"if\" condition"),
    ("delayed-trigger",
     r"\bdelayed\b|\bat the beginning of (the|your|its controller'?s?) next\b|\bnext (end step|upkeep|turn|untap|combat)\b"
     r"|\buntil (your|its controller'?s?) next turn\b|\bat end of turn\b",
     [r"\bScheduleDelayedEffect\b", r"\bDelayedAction\b", r"\bUntilYourNextTurn\b"],
     "something that happens later"),
    ("reflexive-trigger",
     r"\breflexive\b|\bwhen you do\b|\bwhen (that player|they) (does|do)\b",
     None,
     "\"when you do\" triggers"),
    ("end-of-combat",
     r"\bend of combat\b|\bend-of-combat\b",
     [r"\bEndCombat\b", r"ExileEoc\b"],
     "at end of combat"),
    ("trigger-event",
     r"\bno .{0,40}\b(trigger ?condition|trigger variant|triggercondition|trigger (for|on|event|word|hook))"
     r"|\btriggercondition\b|\btrigger (condition|event|word|hook)\b|\bno (such )?trigger\b|\bnot a trigger ?condition",
     [r"Custom\(fn\(&GameEvent"],
     "a trigger condition the note says has no variant"),
    ("each-instance-or-batch",
     r"\bone or more\b|\bfor the first time\b|\bfirst time each turn\b|\bsecond (card|spell|time)\b|\bNth\b|\bordinal\b"
     r"|\bonly once each turn\b.{0,30}trigger|\btriggers? only once\b",
     [r"\bdraw_ordinal\b", r"\bspell_ordinal\b", r"\bTriggerFrequency\b"],
     "\"one or more\", \"second spell each turn\" and other counting triggers"),
    ("becomes-target",
     r"\bbecomes? the target\b|\bbecomes? targeted\b|\bheroic\b|\bwhenever .{0,30}\btargets?\b",
     [r"\bSelfBecomesTarget\b"],
     "a trigger on being targeted"),
    ("leaves-battlefield",
     r"\bleaves the battlefield\b|\bLTB\b|\buntil .{0,30}\bleaves\b|\bfor as long as\b",
     [r"\bSelfLeavesBattlefield\b", r"\bExileUntilSourceLeaves\b"],
     "leaves-the-battlefield triggers and \"until this leaves\""),
    ("death-or-graveyard-trigger",
     r"\bwhenever .{0,60}\b(dies|is put into .{0,20}graveyard)\b|\bdies\b.{0,40}\btrigger|\bdeath trigger|\bmorbid\b"
     r"|\bdied this turn\b|\bwould die\b",
     [r"\bSelfDies\b", r"\bcreatures_died_this_turn\b"],
     "a trigger or count on things dying"),
    ("combat-damage-trigger",
     r"\bdeals? (combat )?damage to (a|an|that|target|one or more) (player|opponent|creature|planeswalker)s?\b"
     r"|\bcombat[- ]damage (trigger|event)|\bdamaged (player|creature)\b|\bis dealt damage\b|\bdealt damage (by|this turn)\b"
     r"|\benrage\b",
     [r"\bDamageDealt\b", r"\bSelfIsDealtDamage\b"],
     "a trigger on damage dealt, and what it knows of the damage"),
    ("attack-or-block-trigger",
     r"\bwhenever .{0,50}\b(attacks?|blocks?|becomes? blocked)\b|\battack trigger|\bblock trigger|\bdefending player\b"
     r"|\battacks? alone\b|\battacking (player|creature)s?\b.{0,30}\b(trigger|count|number)|\battack(s|ed)? with\b"
     r"|\braid\b|\battacked this turn\b|\bunblocked\b",
     [r"\bCreatureAttacks\b", r"\bSelfBlocksOrBecomesBlocked\b", r"\byou_attacked_this_turn\b"],
     "a trigger or check on attacking and blocking"),
    ("cast-trigger",
     r"\bwhenever (you|a player|an opponent|any player) casts?\b|\bcast trigger|\bwhen you cast (this|it)\b|\bspell[- ]cast\b"
     r"|\bSpellCast\b|\bmagecraft\b|\bcasts? (your|their) (first|second|third)\b|\bcopy (a|an|that|target) .{0,20}spell",
     [r"\bSpellCast\b", r"\bSpellCastFromZone\b", r"\bCopySpell\b"],
     "a trigger on a spell being cast"),
    ("phase-or-step-trigger",
     r"\bat the beginning of\b|\b(upkeep|end step|draw step|precombat|postcombat|main phase|combat) trigger"
     r"|\beach (upkeep|end step|combat)\b|\bextra (turn|combat|upkeep)\b|\badditional (combat|upkeep|turn)\b|\bskips?\b.{0,20}\b(step|phase|turn)",
     [r"\bStepBegins\b", r"\bPhaseBegins\b", r"\bAdditionalCombatPhase\b", r"\bSkipNextPhase\b"],
     "beginning-of-step triggers, extra and skipped steps"),
    ("tap-untap-trigger",
     r"\bbecomes? (un)?tapped\b|\binspired\b|\bwhenever .{0,40}\b(un)?taps?\b",
     [r"\bSelfBecomesTapped\b", r"\bBecomesTapped\b"],
     "a trigger on tapping or untapping"),
    ("life-trigger",
     r"\bwhenever (you|a player|an opponent) (gains?|loses?) life\b|\blife ?(gain|loss)(ed)? (trigger|this turn|event)"
     r"|\b(gained|lost) life this turn\b|\blife total becomes\b|\bstarting life\b|\bexchange life\b",
     [r"\bLifeGained\b", r"\blife_gained_this_turn\b", r"\blife_lost_this_turn\b", r"\bSetLifeTotal\b"],
     "life gained or lost as an event or a count"),
    ("draw-discard-trigger",
     r"\bwhenever (you|a player|an opponent) (draws?|discards?|cycles?)\b|\bdraw trigger|\bdiscard trigger|\bcards? drawn this turn\b"
     r"|\bdiscarded this turn\b|\bwhenever .{0,30}\bis discarded\b",
     [r"\bCardDrawn\b", r"\bCardDiscarded\b", r"\bcards_drawn_this_turn\b"],
     "a trigger or count on drawing and discarding"),
    ("counter-trigger",
     r"\bwhenever .{0,50}\bcounters? (is|are) (put|placed|removed)\b|\bcounter[- ]placed\b|\bcounters? (put|placed) on\b.{0,20}trigger",
     [r"\bCounterAdded\b"],
     "a trigger on counters being put on something"),
    ("sacrifice-trigger",
     r"\bwhenever (you|a player|an opponent) sacrifices?\b|\bsacrifice trigger|\bis sacrificed\b",
     [r"\bSacrificed\b"],
     "a trigger on a sacrifice"),
    # -- effects ------------------------------------------------------------
    ("token-abilities",
     r"\btoken'?s? .{0,50}\b(abilit|trigger|activated|equip|static|sacrifice this)|\bTokenDefinition\b|\btoken[- ]side\b"
     r"|\b(on|onto|to) (a|the) tokens?\b.{0,30}abilit|\btokens? with \"",
     [r"pub struct TokenDefinition[^}]*pub abilities", r"\bCreateCommodityToken\b"],
     "a token with abilities of its own"),
    ("grant-ability",
     r"\bgrant(s|ed|ing)? .{0,40}\b(triggered|activated|mana) abilit|\b(gains?|has|have) \"|\bgrant(s|ed|ing)? (a|an|the|that) .{0,30}\babilit"
     r"|\bgranted (ability|trigger)|\bability[- ]grant",
     [r"\bGrantTriggeredAbility\b", r"\bFilteredGrantsActivated\b", r"\bFilteredGrantTriggeredAbility\b",
      r"\bAttachedCreatureGrantsTriggered\b"],
     "giving a permanent a quoted ability"),
    ("copy-permanent",
     r"\btokens? that'?s? (a )?cop(y|ies)\b|\bcopy of (a|an|that|target|it|each|another)\b"
     r"|\bpopulate\b|\btoken cop(y|ies)\b|\bcopy[- ]token|\bmyriad\b|\bencore\b|\bembalm\b|\beternalize\b",
     [r"\bCopyPermanent\b", r"\bCopyPermanentFor\b"],
     "a token that is a copy of a permanent"),
    ("enter-as-copy",
     r"\benters? (the battlefield )?as a copy\b|\bbecomes? a copy\b|\bclone\b|\bETB copy\b|\bcopy[- ]on[- ]ent",
     [r"\bEnterAsCopy\b|\bEntersAsCopy\b|\bBecomeCopy\b"],
     "entering as, or becoming, a copy"),
    ("resolution-count",
     r"\b(second|third|fourth|\w+th) time (this|that) ability (has )?resolved\b|\bresolution count|\bactivation[- ]count\b"
     r"|\btimes? (this|that) ability (has )?(resolved|been activated)\b|\b(second|third) (time|activation|resolution)\b",
     [r"\btimes_resolved\b|\bresolved_this_turn\b|\bresolutions_this_turn\b"],
     "counting how often an ability has resolved this turn"),
    ("small-missing-effects",
     r"\bremoved? .{0,30}from combat\b|\bend(s)? the turn\b|\bEndTurn\b|\boutside the game\b|\bsideboard\b|\bwish\b|\bclash\b"
     r"|\bassign(s)? (its |their )?(combat )?damage as though\b|\bexchange\b|\bswap(s|ped)?\b|\bextra phase\b|\badditional beginning phase\b"
     r"|\bRole tokens?\b|\bremove(d)? from the game\b|\bante\b|\bsubgame\b|\brestart the game\b|\bbanding\b",
     None,
     "effects with no engine form yet: remove from combat, end the turn, wishes, clash, exchanges, Roles"),
    # -- single missing pieces, found by reading ready cards against the engine
    ("must-be-blocked",
     r"\bmust be blocked\b|\bable to block .{0,40}\bdo so\b|\blure\b",
     [r"\bMustBeBlocked\b|\bmust_be_blocked\b"],
     "\"must be blocked if able\" and lure"),
    ("attack-or-block-tax",
     r"\bcan'?t (attack|block)( or block)?\b.{0,60}\bunless\b.{0,40}\bpays?\b|\b(attack|block)[- ]tax\b|\bpayment-gated\b",
     [r"\bBlockTax\b"],
     "\"can't attack or block unless its controller pays\", beyond a fixed tax on attacking"),
    ("sneak",
     # Not in KEYWORDS: a name has the word too (Aarakocra Sneak).
     r"(?-i:\bSneak (\{|\(|is\b|support\b))",
     [r"\bSneak\("],
     "the keyword Sneak: cast for another cost by returning an unblocked attacker"),
    ("legendary-token",
     r"\bTokenDefinition\b.{0,40}\bsupertypes?\b|\bsupertype\b.{0,60}\bTokenDefinition\b"
     r"|\btoken\b.{0,30}\b(not|isn't|cannot be made) legendary\b",
     [r"pub struct TokenDefinition\b[^}]*\bsupertypes\b"], "a token with a supertype: \"a legendary 2/2 Wolf\""),
    ("keyword-lock", r"\bcan't have or gain\b", [r"\b(CantHave|CantGain|Forbid)\w*Keyword\b"],
     "\"can't have or gain flying\""),
    ("granted-ability-target", r"\bnone for a granted ability\b", None,
     "a granted activated ability that targets: the engine counters it as it resolves; drop this tag once it doesn't"),
    ("trigger-doubling",
     r"\btriggers? an additional time\b|\btrigger[- ]doubl|\bdoubl(e|es|ing) .{0,40}\btriggers?\b|\badditional time\b",
     [r"\bTriggerDoubl|\badditional_triggers\b"],
     "an ability that triggers an additional time"),
    ("reads-earlier-result",
     r"\bthis way\b|\bthe (discarded|exiled|sacrificed|milled|revealed|destroyed|returned|countered) (card|creature|permanent|spell)'?s?\b"
     r"|\bthat (card|creature|permanent|spell)'s (mana value|power|toughness|colors?|types?|name)\b|\bremember(s|ed)?\b|\bhistorical\b"
     r"|\b(life|damage) .{0,30}\bwhen it entered\b|\bearlier (ETB|trigger|effect)\b|\b(isn'?t|not) inspectable\b",
     [r"\blast_known_characteristics\b"],
     "an amount or a card that an earlier effect or trigger produced"),
    ("crew-power",
     r"\bcrews? .{0,40}\bas though\b|\b(saddle|crew)(/crew)?[- ]power\b|\bpower used (for|to) (crew|saddle)",
     [r"\bcrew_power\b|\bCrewPower\b"],
     "changing the power a creature crews or saddles with"),
    ("cant-activate",
     r"\bactivated abilities can'?t be activated\b|\bcan'?t activate\b|\babilities .{0,30}can'?t be activated\b",
     [r"\bCantActivate\b|\bcant_activate\b"],
     "stopping abilities from being activated"),
    ("copy-with-exception",
     r"\bcop(y|ies)\b.{0,60}\bexcept\b|\bexcept (the copy|it|the token) (isn'?t|is|has|enters)\b",
     [r"\bCopyExcept|\bcopy_except\b"],
     "a copy \"except\" something about it differs"),
    ("enters-with-if",
     r"\benters?[- ]with\b.{0,90}\bif\b|\bif\b.{0,60}\b(was|is) kicked\b.{0,60}\benters?\b|\bkicked\b.{0,80}\benters?[- ]with\b"
     r"|\bkicker-gated\b|\bconditional enters?[- ]with\b|\bkicker-was-paid\b|\bunmodeled kicker state\b",
     [r"\bCountersIf\w*\b|\bKickedCounters\b"],
     "\"enters with ... if it was kicked\", or if some other condition holds"),
    ("modified", r"\bmodified\b", [r"\bis_modified\b|\bModified\b"], "\"modified\" creatures"),
    ("unlisted-keyword",
     NAMED_KEYWORD,
     None,
     "the note says a keyword or mechanic is missing; if it has a `kw-` tag too, go by that one"),
    ("replacement",
     r"\breplacement\b|\binstead\b|\bif .{0,40}\bwould\b|\benters? with (an )?additional\b|\bskip (your|their|that)\b"
     r"|\btwice that many\b|\bdouble(s|d)? (the|that)\b",
     [r"Custom\(fn\(&ReplacementEvent", r"\bInstallReplacementEffect\b", r"\bwith_replacement\b"],
     "a replacement effect"),
    ("damage-prevention",
     r"\bprevent(s|ed|ion|ing)?\b|\bredirect(s|ed|ion|ing)?\b|\bfog\b|\bdamage can'?t be prevented\b|\bdamage shield\b",
     [r"\bPreventDamageFrom\b", r"\bRedirectDamage\b", r"\bPreventDamageUpTo\b"],
     "preventing or redirecting damage"),
    ("dynamic-amount",
     r"\b(dynamic|variable|computed|runtime) (count|amount|value|number|x|quantity|p/t|pump|magnitude)|\bfor each\b|\bequal to\b"
     r"|\bthat (much|many)\b|\bnumber of\b|\bx = |\bwhere x is\b|\bX is (the|equal)\b|\bcount (of|is)\b|\bscal(es|ed|ing)\b"
     r"|\bfixed (count|integer|amount|value|number)|\bgreatest (power|toughness|mana value)\b|\bamong\b|\bdevotion\b|\bdomain\b",
     [r"\bcount_matching\b", r"\bFilteredPumpDynamic\b", r"\bwith_trigger_dynamic_x\b"],
     "an amount worked out as the ability resolves"),
    ("target-filter",
     r"\b(target|object) ?(filter|restriction|predicate|constraint)|\bObjectFilter\b|\bfilter (can'?t|cannot|has no|lacks|isn'?t)"
     r"|\bno .{0,30}\bfilter\b|\b(subtype|keyword|color|power|toughness|mana[- ]value|cmc|name|supertype)[- ](filter|predicate|restriction|bound)"
     r"|\btarget (is|was) (widened|unrestricted|approximated)|\bwidened to\b|\bunrestricted (target|permanent|creature)"
     r"|\bwith (power|toughness|mana value) \w+ or (less|greater)\b|\bnon-?\w+ (target|filter)|\bhistoric\b|\banother target\b"
     r"|\bup to (one|two|three|x|\d+) (other )?target|\bany number of target|\btarget(s|ing)? .{0,30}\b(same|different|shares?)\b",
     [r"\bwith_pt_compare\b", r"\bwith_keyword\b", r"\bwith_subtypes_any\b",
      r"\bother_than_earlier_targets\b", r"\bwithout_supertypes\b"],
     "a target or filter the note could not narrow"),
    ("player-choice",
     r"\b(player|opponent|controller|owner|you|they)'?s? (choice|chooses?|choose|may choose|picks?|selects?|decides?)\b|\bof (your|their|its controller'?s?) choice\b"
     r"|\bchoice (is|of|between)|\bany number of\b|\bup to (one|two|three|x|\d+)\b|\bdivided as you choose\b|\bdistribut"
     r"|\bin any order\b|\bseparate(s|d)? .{0,30}piles?\b|\bpiles?\b|\bsecretly\b|\bbid(s|ding)?\b",
     [r"\bChooseNFromZone\b", r"\bChooseAnyNumberFromZone\b", r"\bDealDamageDivided\b", r"\bChoosePlayerThen\b"],
     "a choice a player makes as the ability resolves"),
    ("choose-color", r"\bchosen color\b|\bchoose a color\b|\bcolor choice\b|\bcolor of (your|their) choice\b",
     [r"\bChooseColor\b"], "choosing a color"),
    ("choose-type",
     r"\bchosen (creature |card |land )?type\b|\bchoose an? (creature|card|land|basic land|permanent|nonland|noncreature)( card)? type\b"
     r"|\b(creature|land|card) type of (your|their) choice\b|\btype choice\b",
     None,
     "choosing a creature, land or card type"),
    ("name-a-card",
     r"\b(choose|name) a (card|nonland|creature|land|noncreature)( card)? name\b|\bnamed card\b|\bchosen name\b|\bcard[- ]nam(e|ing)\b"
     r"|\bsame name\b|\bnamed \"?[A-Z]|\bby name\b|\bwith the same name\b|\bname-?match",
     [r"\bNameCardAndExile\b", r"\bname_of\b"],
     "naming a card, or matching cards by name"),
    ("vote", r"\bvot(e|es|ed|ing)\b|\bcouncil'?s dilemma\b|\bwill of the council\b", None, "voting"),
    ("counter-kinds",
     r"\bCounterKind\b|\bonly PlusOnePlusOne\b|\b(no|not a|not in|unsupported|unmodeled|missing) .{0,30}\bcounter (kind|type|variant)"
     r"|\b\w+ counters? (is|are|aren'?t|isn'?t) (not |un)?(in|modeled|supported|a gap|gap|available|expressible|representable)"
     r"|\b(?:COUNTER_NAMES) counters?\b",
     [r"\bNamed\b", r"\bMinusOneMinusOne\b"],
     "a kind of counter the note says the engine has no name for"),
    ("keyword-counters",
     r"\b(flying|first strike|double strike|deathtouch|haste|hexproof|indestructible|lifelink|menace|reach|trample|vigilance) counters?\b"
     r"|\bkeyword counters?\b",
     None,
     "counters that give a keyword"),
    ("counter-moves",
     r"\b(move|double|remove all|remove (x|any number of)|transfer)s? .{0,30}\bcounters?\b|\bproliferate\b|\bcounters? (of each kind|on each)\b"
     r"|\bcan'?t have counters\b|\bcounters? can'?t be\b|\bwith an additional .{0,20}counter\b",
     [r"\bMoveCounter\b", r"\bProliferate\b", r"\bAddAdditionalCounters\b", r"\bMultiplyCounters\b"],
     "moving, doubling and adding to counters"),
    ("player-counters",
     r"\b(poison|energy|experience|rad|ticket) counters?\b|\{e\}|\benergy\b|\bpoisoned\b|\bcorrupted\b",
     [r"\bGainEnergy\b", r"\bGivePlayerCounters\b"],
     "counters a player has"),
    ("mana",
     r"\bmana of any\b|\bany (one )?color\b|\bmana abilit|\badds? .{0,40}\bmana\b|\b(restricted|spend (this|that) mana only|spend only)\b"
     r"|\bmana (spent|was spent|pool|burn|type|restriction|doubl|produc|source)|\bunspent mana\b|\btreasure (was )?spent\b|\bspent to cast\b"
     r"|\bfor mana\b|\bcolors? of mana\b|\bcommander'?s color identity\b|\bcolor identity\b|\bmana as though\b|\bsnow mana\b|\{s\}|\{c\}",
     [r"\bAddMana\b", r"\bMultiplyMana\b"],
     "making, restricting or reading mana"),
    ("library-look",
     r"\b(look at|reveal|exile) the top\b|\btop (card|\w+ cards?) of\b|\btop[- ]of[- ]library\b|\bDigTopN\b|\bRevealUntil\b|\breveal(s|ed|ing)? (cards )?until\b"
     r"|\bdig\b|\bmulti-?(take|card)\b|\bscry\b|\bsurveil\b|\bmill(s|ed|ing)?\b|\bbottom of\b|\bon top of\b|\bput .{0,30}\bon top\b"
     r"|\bfrom the top\b|\blibrary order\b|\bplay with the top card\b",
     [r"\bDigTopNTo\b", r"\bRevealUntil\b", r"\bPutOnTopOfLibrary\b", r"\bPutOnBottomOfLibrary\b"],
     "looking at, revealing or reordering the top of a library"),
    ("search-library",
     r"\bsearch(es|ed|ing)? (your|their|that player'?s?|target player'?s?|its controller'?s?) library\b|\btutor(s|ed|ing)?\b|\bsearch .{0,30}\bfor\b"
     r"|\bfetch(es|ed|ing)?\b|\bpartner with\b|\bSearch(For|Library)\b",
     [r"\bSearchLibrary\b", r"\bTutorToBattlefield\b", r"\bSearchFor\b"],
     "searching a library"),
    ("play-from-elsewhere",
     r"\b(play|cast) .{0,50}\bfrom (your|their|a|an opponent'?s?|any|its owner'?s?|among)? ?(graveyard|exile|library|the top)\b|\bmay (play|cast) (it|that card|them|those cards|the exiled|cards? exiled)\b"
     r"|\bimpulse\b|\bcast[- ]from[- ](graveyard|exile)\b|\bplay (permission|lands? from)|\b(cast|play)[- ]permission\b|\bfrom exile\b"
     r"|\buntil end of turn, you may (play|cast)\b|\bexiled (with|this way)\b|\bcast .{0,30}\bwithout paying\b|\bfor as long as (it|they) remains? exiled\b",
     [r"\bImpulseExile\b", r"\bCastFromGraveyard\b", r"\bExileTopMayCast\b", r"\bPlayFromTopOfLibrary\b",
      r"\bCastFromExileFree\b"],
     "playing or casting cards from exile, a graveyard or a library"),
    ("exile-and-return",
     r"\bexile(s|d)? .{0,60}\b(then )?return(s|ed)?\b|\bflicker\b|\bblink\b|\breturn(s|ed)? .{0,40}\bunder (its|their) owner'?s? control\b",
     [r"\bExileAndSchedule\b", r"\bReturnFromExileToBattlefield\b"],
     "exile, then return"),
    ("phasing", r"\bphas(e|es|ed|ing) (out|in)\b|\bphasing\b|\bPhaseOut\b", [r"\bPhaseOut\b|\bPhasedOut\b"], "phasing"),
    ("graveyard-return",
     r"\breturn(s|ed|ing)? .{0,60}\bfrom (your|a|their|any|its owner'?s?|an opponent'?s?) graveyard\b|\breanimat|\brecursion\b|\bregrowth\b"
     r"|\breturn(s|ed|ing)? (it|this card|that card|them) (from .{0,20}graveyard )?to (the battlefield|your hand|its owner'?s? hand)\b"
     r"|\breturns? .{0,20}\btapped\b|\bfrom (your |a )?graveyard to\b",
     [r"\bReturnFromGraveyardToBattlefield\b", r"\bReturnFromGraveyardToHand\b", r"\bReanimate\b",
      r"\bReturnFromGraveyardAs\b"],
     "returning cards from a graveyard"),
    ("graveyard-read",
     r"\b(cards?|creature cards?|instants?|sorcer(y|ies)|lands?) in (your|a|their|all|each|any|target player'?s?|an opponent'?s?) graveyards?\b|\bthreshold\b|\bdelirium\b"
     r"|\bgraveyard (count|size|order)|\bexile (target|a|all|any number of|x|up to \w+) .{0,20}cards? from .{0,30}graveyards?\b"
     r"|\bexile (your|their|target player'?s?|all) graveyards?\b|\bexiled card'?s? (type|mana value|power)\b|\bwas a (creature|land|nonland) card\b"
     r"|\bif (a|an) \w+ card (was|is) (exiled|milled|discarded|revealed)|\bundergrowth\b|\bescape\b|\bdescended?\b",
     [r"\bgraveyard_matching\b", r"\bdelirium\b", r"\bExileFromGraveyard\b"],
     "counting or exiling cards in graveyards, and reading what was moved"),
    ("hand-reveal-discard",
     r"\breveal(s|ed|ing)? .{0,30}\b(your|their|his or her|that player'?s?|target player'?s?|an opponent'?s?) hand\b|\blook at .{0,30}\bhand\b"
     r"|\bdiscards? .{0,40}\b(at random|of (your|their) choice|unless)\b|\bdiscard(s|ed)? (a|that|x|two|three) .{0,30}card|\b(from|in) (your|their|its owner'?s?) hand\b"
     r"|\bhellbent\b|\bcards? in (your |their |a player'?s? )?hand\b|\bhand[- ]size\b|\bput .{0,40}\bfrom (your|their) hand onto\b|\bdiscards? (their|your) hand\b",
     [r"\bDiscardChoice\b", r"\bPutFromHandOntoBattlefield\b", r"\bhand_size\b"],
     "revealing, reading or discarding from a hand"),
    ("control-change",
     r"\bgains? control\b|\bexchange control\b|\bcontrol[- ](chang|exchang|magic)|\bunder (your|an opponent'?s?|that player'?s?|target \w+'?s?) control\b"
     r"|\bsteal\b|\bthreaten\b|\bdonate\b|\bcontrol (target|that|enchanted) (player|creature|permanent)\b|\byou control (that|target) player\b",
     [r"\bChangeControl\b", r"\bChangeControlEot\b", r"\bAttachedControl\b"],
     "changing who controls a permanent"),
    ("sacrifice-effect",
     r"\beach (player|opponent) sacrifices?\b|\bsacrifices? (a|an|another|x|two|three|that|all|any number of|the rest) \b|\bedict\b|\bsacrifice unless\b"
     r"|\bsacrifice it\b|\bsacrifice (this|them|those)\b|\bsacrificed (creature|permanent)'?s? (power|toughness|mana value)\b|\bsac(rifice)?[- ]other\b",
     [r"\bSacrificePermanent\b", r"\bsacrifice_other\b", r"\bCreateTokenSacEot\b"],
     "sacrifice as an effect or a cost"),
    ("destroy-exile-bounce",
     r"\bdestroy(s|ed)? (all|each|target|that|it|up to)\b|\bexile(s|d)? (all|each|target|that|it|up to)\b|\breturn(s|ed)? (all|each|target|that|it|up to) .{0,40}\bto (its|their) owners?'? hands?\b"
     r"|\bwrath\b|\bboard ?wipe\b|\bmass (removal|bounce|exile|destroy)|\bcan'?t be regenerated\b|\bregenerat|\bbur(y|ied)\b|\bshuffle(s|d)? .{0,40}\binto\b"
     r"|\binto (its|their) owner'?s? library\b|\bbounce\b|\bto (its|their) owner'?s? hand\b",
     [r"\bDestroyPermanent\b", r"\bForEach\b", r"\bRegenerate\b", r"\bPutOnBottomOfLibrary\b"],
     "destroying, exiling, bouncing or shuffling away"),
    ("counterspell",
     r"\bcounter(s|ed)? (target|that|it|the) (spell|ability|activated|triggered)\b|\bcounter target\b|\bcan'?t be countered\b|\buncounterable\b|\bcounterspell\b"
     r"|\bchange the target\b|\bnew targets?\b|\bretarget|\bon the stack\b|\bspell on the stack\b|\bcounter (that )?(spell|ability)\b",
     [r"\bCounterTo\b", r"\bCounterUnlessPays\b"],
     "countering, retargeting and reading spells on the stack"),
    ("fight-or-bite",
     r"\bfights?\b|\bdeals damage equal to its power\b|\bbite\b|\bdamage (to|among) (any number|each|divided)\b|\bexcess damage\b"
     r"|\bdeals? damage to (itself|each|any target|target)\b|\bdamage[- ]source\b|\bsource of (the|that) damage\b",
     [r"\bFight\b", r"\bDealDamageDivided\b"],
     "fights, divided and excess damage, damage sources"),
    ("player-effect",
     r"\b(wins?|loses?) the game\b|\bcan'?t (win|lose|gain life)\b|\blife total can'?t\b|\beach player\b|\beach opponent\b|\btarget (player|opponent)\b"
     r"|\bextra land\b|\badditional land\b|\bthree or more players\b|\bmultiplayer\b|\bteammate\b|\bplayer to (your|the) (left|right)\b|\bAPNAP\b",
     [r"\bPlayExtraLand\b", r"\ball_players\b", r"\bopponents\b"],
     "effects on players, each player or opponent, and multiplayer wording"),
    ("coin-or-die", r"\bcoin\b|\bflip(s|ped)?\b|\bdice?\b|\broll(s|ed|ing)?\b|\bd20\b|\bd6\b",
     [r"\bFlipCoin\b", r"\bRollDie\b", r"\bDiceRolled\b"], "coin flips and die rolls"),
    ("random", r"\b(at )?random(ly)?\b", [r"\bdiscard_random\b"], "choosing at random"),
    # -- card kinds and subsystems -------------------------------------------
    ("aura-or-equipment",
     r"\b(aura|equipment|equip|enchant|attach(es|ed|ing|ment)?|unattach|bestow|reconfigure|fortif|living weapon|for mirrodin|job select|host creature|enchanted|equipped)\b",
     [r"\bwith_enchant\b", r"\bwith_equip\b", r"\bAttachedCreatureGetsPt\b", r"\bCreateTokenAndAttach\b"],
     "Auras, Equipment and what they give the permanent they are on"),
    ("vehicle", r"\b(crew|vehicles?|saddle|mounts?|station|spacecraft)\b", [r"pub crew\b"], "Vehicles, Mounts, crew and saddle"),
    ("back-face",
     r"\bback[- ]?(face|side)\b|\btransform(s|ed|ing)?\b|\bDFC\b|\bMDFC\b|\bdaybound\b|\bnightbound\b|\bdisturb\b|\bflip card\b|\bflipped\b"
     r"|\bmeld\b|\bcraft\b|\bconvert(s|ed)?\b|\bfront[- ]face\b|\bday and night\b|\bbecomes? (day|night)\b|\bsiege\b|\bdefeated\b|\bbattle\b",
     [r"\bwith_transform_back\b", r"\bwith_trigger_face_gate\b", r"\bSetDayNight\b"],
     "double-faced cards: back-face abilities, transforming, day and night, battles"),
    ("face-down",
     r"\bface[- ]down\b|\bmorph\b|\bmegamorph\b|\bmanifest\b|\bdisguise\b|\bcloak\b|\bturned face up\b|\bface[- ]up\b|\bforetell\b|\bforetold\b|\bhideaway\b",
     [r"\bManifest\b", r"\bMorph\b", r"\bExileTopFaceDownLinked\b", r"\bForetell\b"],
     "face-down cards"),
    ("saga-or-class",
     r"\bsagas?\b|\bchapter\b|\blore counter|\bread ahead\b|\bclass\b.{0,20}\blevel\b|\blevel (up|\d)\b|\bleveler\b|\bcase\b.{0,20}\bsolved\b|\broom\b|\bunlock",
     [r"\bLore\b", r"\bLevel\b"],
     "Sagas, Classes, levelers, Cases and Rooms"),
    ("planeswalker", r"\bplaneswalkers?\b|\bloyalty\b|\bemblem\b|\bcompanion\b|\bcommander\b|\bcommand zone\b",
     [r"\bCreateEmblem\b", r"\bremove_loyalty_x\b", r"\bcommander_only\b"],
     "planeswalkers, emblems and the command zone"),
    ("split-or-adventure", r"\bsplit\b|\bfuse\b|\baftermath\b|\badventure\b|\bomen\b|\bprepare\b",
     [r"\bwith_split_right\b", r"\bwith_adventure\b"], "split cards and Adventures"),
    ("designations",
     r"\bmonarch\b|\binitiative\b|\bring[- ]bearer\b|\bthe ring tempts\b|\bcity'?s blessing\b|\bascend\b|\bparty\b|\bspeed\b"
     r"|\bstart your engines\b|\bsolved\b|\bcoven\b|\brevolt\b|\bformidable\b|\bferocious\b",
     [r"\bMonarch\b", r"\bInitiative\b", r"\bRingTempts\b|\bRingBearer\b"],
     "the monarch, the initiative, the Ring, the city's blessing, party and speed"),
    ("goad-exert-venture-suspect",
     r"\bgoad(ed|s)?\b|\bexert(ed|s)?\b|\bdungeon\b|\bventure\b|\bsuspect(ed)?\b",
     [r"\bGoad\b", r"\bExert", r"\bVenture\b", r"\bSuspect\b"],
     "goad, exert, venturing and suspecting"),
    ("landwalk-or-protection",
     r"\b\w+walk\b|\bprotection from\b|\bprotection\b|\bhexproof from\b|\bward\b|\bshroud\b",
     [r"\bProtectionQuality\b", r"\bLandwalk\b", r"\bWardPrompt\b"],
     "landwalk, protection, ward and hexproof variants"),
]

# Keywords and keyword actions that get a tag of their own, `kw-<name>`. The
# value is a probe, or KW: the name, in CamelCase, is a KeywordAbility
# variant or an Effect variant. Evergreen keywords are left out: a note that
# mentions flying is not blocked by flying.
KW = "KW"
KEYWORDS = {
    "absorb": KW, "adapt": KW, "afflict": KW, "afterlife": KW, "amass": KW, "amplify": KW, "annihilator": KW,
    "assist": KW, "aura swap": KW, "awaken": KW, "backup": KW, "banding": KW, "bargain": KW, "battle cry": KW,
    "blitz": KW, "bloodthirst": KW, "boast": KW, "bolster": KW, "bushido": KW, "buyback": KW, "cascade": KW,
    "casualty": KW, "champion": KW, "changeling": KW, "cipher": KW, "cleave": KW, "collect evidence": KW,
    "connive": KW, "conspire": KW, "convoke": KW, "cumulative upkeep": KW, "cycling": [r"\bwith_cycling\b"],
    "dash": KW, "decayed": KW, "delve": [r"\bCountersFromDelveCount\b"], "demonstrate": KW, "dethrone": KW,
    "detain": KW, "devoid": KW, "devour": KW, "discover": KW, "dredge": KW, "echo": KW, "emerge": KW,
    "enlist": KW, "entwine": KW, "epic": KW, "evoke": KW, "evolve": KW, "exalted": KW, "exploit": KW,
    "explore": KW, "extort": KW, "fabricate": KW, "fading": KW, "flanking": KW, "flashback": KW, "forecast": KW,
    "freerunning": KW, "frenzy": KW, "gift": KW, "graft": KW, "gravestorm": KW, "harmonize": KW, "haunt": KW,
    "hidden agenda": KW, "horsemanship": KW, "impending": KW, "improvise": [r"(?i)\bimprovise\b"],
    "incubate": KW, "infect": KW, "ingest": KW, "investigate": [r"\bCommodityToken\b"], "jump-start": KW,
    "kicker": KW, "learn": KW, "madness": [r"\bwith_madness\b"], "melee": KW, "mentor": KW, "miracle": KW,
    "mobilize": KW, "modular": KW, "monstrosity": KW, "mutate": KW, "ninjutsu": KW, "offering": KW,
    "offspring": KW, "outlast": KW, "overload": KW, "persist": KW, "plot": KW, "poisonous": KW, "provoke": KW,
    "prowess": [r"(?i)\bprowess\b"], "prowl": KW, "rampage": KW, "ravenous": KW, "rebound": KW,
    "recover": KW, "reinforce": KW, "renown": KW, "replicate": KW, "retrace": KW, "riot": KW, "ripple": KW,
    "scavenge": KW, "shadow": KW, "skulk": KW, "soulbond": KW, "soulshift": KW, "spectacle": KW,
    "splice": KW, "split second": KW, "squad": KW, "storm": KW, "sunburst": KW, "surge": KW,
    "suspend": KW, "toxic": KW, "training": KW, "transfigure": KW, "transmute": KW, "tribute": KW,
    "undaunted": KW, "undying": KW, "unearth": KW, "unleash": KW, "vanishing": KW, "warp": KW, "wither": KW,
    "kinship": KW, "landfall": [r"\bZoneChange\b"], "exhaust": KW, "endure": KW, "flurry": KW,
    "forage": KW, "expend": KW, "partner": KW, "escape": KW, "encore": KW, "myriad": KW, "embalm": KW,
    "eternalize": KW, "multikicker": KW, "companion": KW, "affinity": [r"\bSpellCostModifier\b"], "bestow": KW,
    "clash": KW, "imprint": KW, "populate": KW, "proliferate": KW, "regenerate": KW, "manifest": KW, "valiant": KW, "time travel": KW, "bloodrush": KW, "channel": KW,
}

# Tags that name an area of the rules and not one capability. The engine has
# something for each, which says nothing of a given note, so these never make
# a card ready: their state is "varies", and the note has to be read.
AREA = {
    "target-filter", "player-choice", "library-look", "destroy-exile-bounce", "mana", "player-effect",
    "sacrifice-effect", "hand-reveal-discard", "play-from-elsewhere", "graveyard-read", "graveyard-return",
    "planeswalker", "back-face", "face-down", "saga-or-class", "aura-or-equipment", "name-a-card", "counterspell",
    "fight-or-bite", "exile-and-return", "split-or-adventure", "random", "alternative-cost", "trigger-event",
    "attack-or-block-trigger", "combat-damage-trigger", "each-instance-or-batch",
    # Read as landed at first; an audit of twenty ready cards found the
    # engine's piece was a neighbour of the one the note needed.
    "dynamic-amount", "attack-block-restriction", "replacement", "vehicle", "activation-restriction",
    # A second twenty: each of these holds only for the cases of a closed
    # list in the engine (SourceCondition, CastRestriction, the layer kinds).
    "static-conditional", "cast-restriction", "type-or-color-change",
    # Last-known information covers some of these and not others.
    "reads-earlier-result",
}
LANDED, OPEN, VARIES = "landed", "open", "varies"

COUNTER_NAMES = """
    -1/-1 acon ad age aim aow awakening bait bick blaze blood book bounty buden cedit chage coak coin
    collection component couption cube cuency cystal deam death defense delay depletion despai devotion
    discovey divinity doom echo egg ejection elixi enlightened eon epieve expeience eyeball eyestalk fade fate
    feathe filibuste finality flame flood foeshadow fungus fuse fuy gem ghostfom glyph gold gowth hamony
    hatching hatchling healing hit hone hoofpint hou houglass hunge husk ibbon ice incubation infection
    ingenuity intel intevention invitation isolation itual javelin judgment ki kick knowledge landmak level loe
    loyalty luck magnet manabond manifestation mannequin matix midway mie mine mining music muste nest net
    night oe oil omen ope paalyzation page pain pessue petal pey phylactey pin plague point polyp pop
    possession pupa quest sceam shell shield silve sleep sleight slime slumbe soot soul spite spoe stash stife
    stoage study stun supply suspect taining tap task teasue theft thought tide time tool towe unity unlock ust
    valo velocity vese vitality void votex vow voyage wage weck winch wind wish wound
""".split()

UNSORTED = "unsorted"


def camel(name: str) -> str:
    return "".join(part.capitalize() for part in re.split(r"[ -]", name))


@dataclasses.dataclass
class Tag:
    name: str
    pattern: re.Pattern
    probe: object  # None, (KW, name), or [regex]
    what: str


@functools.cache
def all_tags() -> tuple:
    counters = "|".join(re.escape(n) for n in COUNTER_NAMES)
    tags = [Tag(n, re.compile(p.replace("COUNTER_NAMES", counters), re.I), probe, what) for n, p, probe, what in TAGS]
    for kw, probe in KEYWORDS.items():
        tags.append(Tag("kw-" + kw.replace(" ", "-"), ANY_KEYWORD,
                        (KW, kw) if probe == KW else tuple(probe), f"the keyword {kw}"))
    return tuple(tags)


# Words a note calls a missing keyword that another tag already covers.
ANSWERED_ELSEWHERE = {"protection", "ward", "morph", "megamorph", "disguise", "threshold", "delirium", "raid", "phasing",
                      "nightbound", "daybound", "disturb", "ascend", "coven", "speed", "ferocious", "craft", "equip",
                      "crew", "enchant", "landwalk", "shroud", "hexproof", "flash", "defender", "trample", "this",
                      "it", "that", "there", "which", "the", "gap"}

# Keywords that are also plain words. A note has to capitalize these ("Escape
# {3}", not "no escape hatch") to get the tag.
PLAIN_WORDS = {"training", "gift", "plot", "channel", "learn", "recover", "shadow", "storm", "escape", "epic",
               "champion", "offering", "backup", "assist", "warp", "exploit", "explore", "adapt", "partner",
               "companion", "haunt", "tribute", "dash", "frenzy", "boast", "clash", "imprint", "echo", "surge",
               "splice", "squad", "melee", "emerge", "endure", "forage", "expend", "manifest", "regenerate"}
ANY_KEYWORD = re.compile(r"\b(" + "|".join(
    (k[0].upper() if k in PLAIN_WORDS else f"[{k[0].upper()}{k[0]}]") + re.escape(k[1:])
    for k in sorted(KEYWORDS, key=len, reverse=True)) + r")\b")


class Engine:
    """What arcana-core has, as far as a name in its source can tell."""

    def __init__(self, src: pathlib.Path):
        self.src = src

    @functools.cache
    def text(self) -> str:
        """The engine's source in one piece. Comments are dropped: a name in
        a comment is no evidence."""
        return "\n".join(line.split("//")[0] for path in sorted(self.src.glob("**/*.rs"))
                         for line in path.read_text(encoding="utf-8").splitlines())

    @functools.cache
    def variants(self) -> frozenset:
        """Every name in the bodies of `enum KeywordAbility` and `enum Effect`.
        A keyword that nothing else in the engine names is left out: it is a
        word that does nothing (Offspring)."""
        names = set()
        for enum in ("KeywordAbility", "Effect"):
            text = self.text()
            m = re.search(rf"^pub enum {enum}\b[^{{]*\{{", text, re.M)
            if not m:
                continue
            depth, i = 1, m.end()
            start = i
            while depth and i < len(text):
                depth += (text[i] == "{") - (text[i] == "}")
                i += 1
            found = set(re.findall(r"(?<![:\w])([A-Z]\w*)\s*(?=[,({\n])", text[start:i]))
            if enum == "KeywordAbility":
                # The glossary only says what a keyword means to a player.
                used = set(re.findall(r'(?<!")\b[A-Z]\w*\b(?!")', text[:start] + text[i:]))
                found &= used
            names |= found
        return frozenset(names)

    @functools.cache
    def found(self, regex: str) -> bool:
        return re.search(regex, self.text()) is not None

    def state(self, tag: "Tag") -> str:
        if not self.has(tag.probe):
            return OPEN
        return VARIES if tag.name in AREA else LANDED

    def has(self, probe) -> bool:
        if probe is None:
            return False
        if probe[0] == KW:
            return camel(probe[1]) in self.variants()
        return all(self.found(regex) for regex in probe)


# ---------------------------------------------------------------------------
# Reading the repository
# ---------------------------------------------------------------------------
GAP = re.compile(r"\bGAP")
TRAILING = re.compile(r"\s//\s*(.*\bGAP.*)$")
COMMENT = re.compile(r"^(//[/!]?)\s?(.*)$")
BULLET = re.compile(r"^(?:[*•-]|\d+[.)])\s+")
SENTENCE = re.compile(r"(?<=[.!?])\s+(?=[\"'(`A-Z{−+])")
MOD = re.compile(r"^\s*pub mod ((?:r#)?\w+)\s*;", re.M)
NAME = re.compile(r'let (?:\w*name\w*) = reg\.interner_mut\(\)\.intern\(\s*"((?:[^"\\]|\\.)*)"')
INTERN = re.compile(r'\.intern\(\s*"((?:[^"\\]|\\.)*)"')


def gap_notes(source: str) -> list[str]:
    """The GAP notes of a card file, each once, in the file's order.

    A note is a run of comment lines of one kind (`//`, `///` or `//!`),
    cut at blank comment lines, at list bullets and at a line that starts
    with GAP. Of a long run only the sentences around the word are kept.
    """
    notes, item, kind = [], [], None

    def flush():
        nonlocal item
        joined, item = " ".join(item), []
        if "GAP" not in joined:
            return
        text = " ".join(joined.split())
        if not GAP.search(text):
            return
        if not text.startswith("GAP") and len(text) > 240:
            sentences = SENTENCE.split(text)
            keep = set()
            for i, s in enumerate(sentences):
                if GAP.search(s):
                    keep.add(i)
                    if len(s) < 60 and i:
                        keep.add(i - 1)
            text = " ".join(sentences[i] for i in sorted(keep))
        if text not in notes:
            notes.append(text)

    for line in source.splitlines():
        if "//" not in line:
            if item:
                flush()
            kind = None
            continue
        m = COMMENT.match(line.strip())
        if not m:
            flush()
            kind = None
            trailing = TRAILING.search(line)
            if trailing:
                item = [trailing.group(1)]
                flush()
            continue
        body = m.group(2).strip()
        if m.group(1) != kind or not body:
            flush()
            kind = m.group(1)
        if not body:
            continue
        if BULLET.match(body) or body.startswith("GAP"):
            flush()
            body = BULLET.sub("", body)
        item.append(body)
    flush()
    return notes


def unescape(s: str) -> str:
    return s.replace('\\"', '"').replace("\\'", "'").replace("\\\\", "\\")


def card_name(source: str) -> str | None:
    m = NAME.search(source) or INTERN.search(source)
    return unescape(m.group(1)) if m else None


def registered(cards_src: pathlib.Path):
    """(name, path, notes) for every card file a set's mod.rs declares."""
    lib = cards_src / "lib.rs"
    sets = [s for s in MOD.findall(lib.read_text(encoding="utf-8")) if s not in ("generated", "register_all")]
    for set_ident in sets:
        set_dir = cards_src / set_ident.removeprefix("r#")
        mod_rs = set_dir / "mod.rs"
        if not mod_rs.exists():
            continue
        for slug in MOD.findall(mod_rs.read_text(encoding="utf-8")):
            path = set_dir / (slug.removeprefix("r#") + ".rs")
            if not path.exists():
                continue
            source = path.read_text(encoding="utf-8")
            yield card_name(source), path, gap_notes(source) if "GAP" in source else []


def printed(tsv: pathlib.Path) -> dict[str, list[str]]:
    """Card name -> the type lines of its faces."""
    cards: dict[str, list[str]] = {}
    for line in tsv.read_text(encoding="utf-8").splitlines():
        cols = line.split("\t")
        if len(cols) >= 9:
            cards.setdefault(cols[0], []).append(cols[8])
    return cards


def slug(name: str) -> str:
    """A card's scenario file name: `Bark-Knuckle Boxer` -> `bark-knuckle-boxer`."""
    plain = unicodedata.normalize("NFKD", name).encode("ascii", "ignore").decode()
    return re.sub(r"[^a-z0-9]+", "-", plain.lower().replace("'", "")).strip("-")


BAD_OUTCOMES = {"fail", "prompt", "panic", "timeout"}
NOT_THE_CARD = {"adapter", "oracle"}


def failing(expected: pathlib.Path) -> dict[str, list[str]]:
    """Scenario slug -> "id: reason (class)" of its scenarios that fail."""
    out: dict[str, list[str]] = {}
    if not expected.exists():
        return out
    for line in expected.read_text(encoding="utf-8").splitlines():
        cols = line.split("\t")
        m = re.fullmatch(r"scenarios/cards/([^/]+)\.ya?ml", cols[0])
        if not m or len(cols) < 4 or cols[2] not in BAD_OUTCOMES or cols[3] in NOT_THE_CARD:
            continue
        reason = cols[4] if len(cols) > 4 else ""
        out.setdefault(m.group(1), []).append(f"{cols[1]}: {cols[2]}, {cols[3]}: {reason}")
    return out


# ---------------------------------------------------------------------------
# The list
# ---------------------------------------------------------------------------
@dataclasses.dataclass
class Card:
    name: str
    status: str
    file: str = ""
    notes: list = dataclasses.field(default_factory=list)
    tags: list = dataclasses.field(default_factory=list)     # (tag, LANDED | OPEN | VARIES)
    scenarios: list = dataclasses.field(default_factory=list)
    scope: str = ""                                           # why it is out of scope
    types: str = ""

    @property
    def ready(self) -> bool:
        return self.status == UNFINISHED and bool(self.tags) and all(state == LANDED for _, state in self.tags)

    @property
    def open_tags(self) -> list:
        return [t for t, state in self.tags if state != LANDED]


def out_of_scope(name: str, types: list[str], notes: list[str]) -> str:
    texts = {"type": " // ".join(types), "name": name, "note": " ".join(notes)}
    for reason, where, pattern in OUT_OF_SCOPE:
        if pattern.search(texts[where]):
            return reason
    return ""




def tag_notes(notes: list[str], tags: list[Tag], engine: Engine) -> list:
    text = "\n".join(notes)
    keywords = {"kw-" + k.lower().replace(" ", "-") for k in ANY_KEYWORD.findall(text)}
    found = [(t.name, engine.state(t)) for t in tags
             if (t.name in keywords if t.name.startswith("kw-") else t.pattern.search(text))]
    if any(name == "unlisted-keyword" for name, _ in found):
        # "Kicker is not a usable keyword" is answered by the engine having
        # Kicker, or by the tag that keyword has of its own.
        named = [n for n in re.findall(NAMED_KEYWORD, text)
                 if n.lower() not in KEYWORDS and n.split()[0].lower() not in KEYWORDS.keys() | ANSWERED_ELSEWHERE]
        if all(camel(n) in engine.variants() or camel(n.split()[0]) in engine.variants() for n in named):
            found = [(name, state) for name, state in found if name != "unlisted-keyword"]
    return found or [(UNSORTED, OPEN)]


def build(repo: pathlib.Path = REPO) -> list[Card]:
    engine = Engine(repo / "arcana-core/src")
    tags = all_tags()
    cards_src = repo / "arcana-cards/src"
    faces = printed(repo / "arcana-cards/tests/printed_faces.tsv")
    fails = failing(repo / "arcana-oracle/expected.tsv")
    files: dict[str, tuple] = {}
    for name, path, notes in registered(cards_src):
        if name is not None:
            files[name] = (str(path.relative_to(repo)), notes)
    cards = []
    for name in sorted(set(faces) | set(files)):
        types = faces.get(name, [])
        card = Card(name, NOT_STARTED, types=" // ".join(types), scenarios=fails.get(slug(name), []))
        if name in files:
            card.file, card.notes = files[name]
        card.scope = out_of_scope(name, types, card.notes)
        if card.file and not card.notes:
            card.status, card.scope = (FAILING if card.scenarios else NO_KNOWN_GAP), ""
        elif card.scope:
            card.status = OUT
        elif card.file:
            card.status = UNFINISHED
            card.tags = tag_notes(card.notes, tags, engine)
        cards.append(card)
    return cards


# ---------------------------------------------------------------------------
# Commands
# ---------------------------------------------------------------------------
def what_of(tag: str) -> str:
    for t in all_tags():
        if t.name == tag:
            return t.what
    return "notes no tag matches; read them and add a pattern to TAGS" if tag == UNSORTED else ""


def by_tag(cards: list[Card]) -> dict[str, list[Card]]:
    groups: dict[str, list[Card]] = collections.defaultdict(list)
    for card in cards:
        for tag, _ in card.tags:
            groups[tag].append(card)
    return groups


def summary(cards: list[Card], out) -> None:
    counts = collections.Counter(c.status for c in cards)
    print(f"{len(cards)} cards", file=out)
    for status in STATUSES:
        print(f"  {counts[status]:6}  {status}", file=out)
    print(f"\n{NOT_CHECKED}\n", file=out)
    unfinished = [c for c in cards if c.status == UNFINISHED]
    ready = sum(c.ready for c in unfinished)
    print(f"Of the {len(unfinished)} unfinished cards, {ready} are ready to write: the engine now has a name\n"
          "for everything their notes say is missing. That is a lead and not a proof.\n", file=out)
    states = {tag: state for c in unfinished for tag, state in c.tags}
    print(f"{'tag':32} {'cards':>6} {'ready':>6} {'only':>6}  engine", file=out)
    groups = by_tag(unfinished)
    for tag, group in sorted(groups.items(), key=lambda kv: (-len(kv[1]), kv[0])):
        only = sum(len(c.tags) == 1 for c in group)
        print(f"{tag:32} {len(group):6} {sum(c.ready for c in group):6} {only:6}  "
              f"{states[tag]}", file=out)
    print("\ncards: unfinished cards with the tag. ready: those whose tags have all landed.\n"
          "only: those with no other tag. A card is counted under each of its tags.\n"
          "engine: landed, the engine has what the tag names; open, it does not; varies, the\n"
          "tag names an area and each note has to be read (such a card is never ready).", file=out)
    scopes = collections.Counter(c.scope for c in cards if c.status == OUT)
    if scopes:
        print("\nOut of scope:", file=out)
        for reason, n in scopes.most_common():
            print(f"  {n:6}  {reason}", file=out)


def show(card: Card, out, notes: bool = True) -> None:
    line = f"{card.name}  [{card.status}"
    if card.ready:
        line += ", ready to write"
    print(line + "]", file=out)
    if card.file:
        print(f"  file: {card.file}", file=out)
    elif card.types:
        print(f"  type: {card.types}", file=out)
    if card.scope:
        print(f"  out of scope: {card.scope}", file=out)
    if card.tags:
        print("  tags: " + ", ".join(f"{t} ({state})" for t, state in card.tags), file=out)
    if notes:
        for note in card.notes:
            print(f"  note: {note}", file=out)
    for scenario in card.scenarios:
        print(f"  scenario: {scenario}", file=out)
    if card.status == NO_KNOWN_GAP:
        print(f"  {NOT_CHECKED}", file=out)


def tag_command(cards: list[Card], tag: str, out, limit: int | None = None) -> int:
    group = by_tag([c for c in cards if c.status == UNFINISHED]).get(tag)
    if not group:
        print(f"no unfinished card has the tag {tag!r}; `summary` lists the tags", file=sys.stderr)
        return 1
    group.sort(key=lambda c: (not c.ready, len(c.tags), c.name))
    state = dict(group[0].tags)[tag]
    print(f"{tag}: {what_of(tag)}\n{len(group)} cards, {sum(c.ready for c in group)} ready to write; "
          f"engine: {state}\n", file=out)
    for card in group[:limit]:
        show(card, out)
    return 0


def card_command(cards: list[Card], name: str, out) -> int:
    wanted = name.casefold()
    exact = [c for c in cards if c.name.casefold() == wanted]
    found = exact or [c for c in cards if wanted in c.name.casefold()]
    if not found:
        print(f"no card named {name!r}", file=sys.stderr)
        return 1
    for card in found[:20]:
        show(card, out)
    if len(found) > 20:
        print(f"... and {len(found) - 20} more", file=out)
    return 0


def next_ready(cards: list[Card], n: int) -> list[Card]:
    """The ready cards with the fewest tags first, then fewest notes."""
    ready = [c for c in cards if c.ready]
    ready.sort(key=lambda c: (len(c.tags), len(c.notes), c.name))
    return ready[:n]


def list_command(cards: list[Card], out) -> None:
    print("name\tstatus\tready\ttags\topen tags\tfile\tscope\tfailing scenarios\tnotes", file=out)
    for c in cards:
        print("\t".join([c.name, c.status, "ready" if c.ready else "", " ".join(t for t, _ in c.tags),
                         " ".join(c.open_tags), c.file, c.scope, str(len(c.scenarios)),
                         " | ".join(c.notes).replace("\t", " ")]), file=out)


def main(argv=None, out=sys.stdout, repo: pathlib.Path = REPO) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("summary", help="statuses, and the tags with their card counts")
    p = sub.add_parser("tag", help="the unfinished cards under one tag")
    p.add_argument("tag")
    p.add_argument("-n", type=int, default=None, help="show only the first N")
    p = sub.add_parser("card", help="one card by name, or every card whose name contains the text")
    p.add_argument("name")
    p = sub.add_parser("next", help="the next N cards that are ready to write")
    p.add_argument("n", type=int, nargs="?", default=10)
    sub.add_parser("list", help="every card as tab-separated lines; do not commit the output")
    args = parser.parse_args(argv)
    cards = build(repo)
    if args.command == "summary":
        summary(cards, out)
    elif args.command == "tag":
        return tag_command(cards, args.tag, out, args.n)
    elif args.command == "card":
        return card_command(cards, args.name, out)
    elif args.command == "next":
        for card in next_ready(cards, args.n):
            show(card, out)
    elif args.command == "list":
        list_command(cards, out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
