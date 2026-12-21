// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A2.3's teacher corpus: `vmc-material` games labeled by PIMC.
//!
//! Plays `vmc-material` 6/25/10 in both seats (arm F's policy; with
//! `CT_PILOT=sampled`, the same search from sampled worlds, arm I's honest
//! mode, instead of the true state) and, at every
//! `CT_STRIDE`-th decision with more than one legal action, asks a separate
//! PIMC teacher (`CT_PIMC` as `samples/cap`, 16/160 when unset, 10
//! candidates) to score the position for the player to move. The teacher has
//! its own stream and never chooses, so the games are the ones `vmc-material`
//! plays without it. Run on `baa3c402` with `ARCANA_EXACT=on`, D46's target.
//!
//! Rows, tab-separated:
//! - `cfg`, the set and every setting;
//! - `game`, the key, the two seats' deck indices, the engine seed and the
//!   two pilots' seeds;
//! - `lab`, the key, the decision index, the player to move, the turn, the
//!   legal list's length, the index `vmc-material` chose, the teacher's best
//!   score (the mover's value, in [-1, 1]) and every evaluated candidate as
//!   `i:score` (`i` its index in the legal list, or `p<n>` for a play of `n`
//!   actions that tapping out makes legal);
//! - `end`, the key, the decision count, the ending (`win`, `draw`, `cap` at
//!   4,000 decisions, `wall` at `CT_GAME_SECS` seconds, or `stuck` with no
//!   legal action), the winner or `-`, the seconds, and every decision's
//!   chosen index in order, comma-separated.
//!
//! The chosen indices make every state reconstructible: [`replay`] starts
//! the game from its seed and steps them, and `teacher_corpus_replay` checks
//! a file that way.
//!
//! Sets (`CT_SET`), each a list of games split by `CT_SHARD` (`k/K`: the
//! games whose list index q has q mod K = k):
//! - `field`: every `gauntlet_pairs` pair (i, j) of the 64-deck PI field,
//!   games r = `CT_REP_FROM` (0 when unset) to `CT_REPS - 1` each; game r seats deck i first when r is even, j when
//!   odd; engine seed `mix4(CT_BASE, i, j, r)`;
//! - `capsule`: each of the five capsule decks in the mirror, games r as for
//!   `field`; engine seed `mix4(CT_BASE, 100 + k, 100 + k, r)`.
//!
//! The pilots' seeds are the engine seed xor `0xA5A5…` (seat 0) and `0x5A5A…`
//! (seat 1), the teacher's xor `0x7EAC_4E50_C0DE_0001`. `KAGGLE_DECKS` and
//! `CORPUS_MANIFEST` (field) or `CAPSULE_DIR` (capsule) name the decks. Run
//! with `--ignored --exact search::teacher_corpus::teacher_corpus --nocapture`.

use super::*;
use crate::deck_corpus::{decks_from_dir, field_decks, playable_decks};
use crate::deckeval_runner::gauntlet_pairs;
use std::io::BufRead;
use std::time::Instant;

const MAX_DECISIONS: u32 = 4000;
const SEAT0: u64 = 0xA5A5_A5A5_A5A5_A5A5;
const SEAT1: u64 = 0x5A5A_5A5A_5A5A_5A5A;
const TEACHER: u64 = 0x7EAC_4E50_C0DE_0001;
const BURST_START_SALT: u64 = 0xB057_57A2_7000_0001;
const BURST_RNG_SALT: u64 = 0xB057_4E60_0000_0002;

/// `deckeval_runner`'s private `mix4`, copied as `decision_trace` copies it.
fn mix4(a: u64, b: u64, c: u64, d: u64) -> u64 {
    let mut x = a.wrapping_add(0x9E37_79B9_7F4A_7C15);
    for v in [b, c, d] {
        x ^= v.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
    }
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    x
}

fn env_u64(k: &str) -> u64 {
    std::env::var(k).unwrap_or_else(|_| panic!("set {k}")).parse().unwrap_or_else(|_| panic!("{k} is a number"))
}

fn env_or(k: &str, d: u64) -> u64 {
    std::env::var(k).map(|v| v.parse().unwrap_or_else(|_| panic!("{k} is a number"))).unwrap_or(d)
}

/// The teacher's budget, `CT_PIMC` as `samples/cap`, 16/160 when unset.
fn pimc_budget() -> (u32, u32) {
    let Ok(v) = std::env::var("CT_PIMC") else { return (16, 160) };
    let (s, c) = v.split_once('/').unwrap_or_else(|| panic!("CT_PIMC {v}: expected samples/cap"));
    let n = |x: &str| x.parse::<u32>().ok().filter(|&n| n > 0).unwrap_or_else(|| panic!("CT_PIMC {v}: expected samples/cap"));
    (n(s), n(c))
}

/// One game of a set: its key, pair/deck index, rep, seat deck indices, and engine seed.
#[derive(Clone, Debug, PartialEq)]
struct GameSpec {
    key: String,
    pair_or_deck: u64,
    rep: u64,
    seats: [usize; 2],
    engine_seed: u64,
}

/// The decks a set plays from, in index order.
fn load_decks(set: &str, reg: &CardRegistry) -> Vec<Vec<CardId>> {
    match set {
        "field" => {
            let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
            let loaded = decks_from_dir(&std::path::Path::new(&dir).join("PI"), "PI", reg).expect("read KAGGLE_DECKS");
            let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                .expect("read CORPUS_MANIFEST");
            field_decks(playable_decks(&loaded, 60, 60), &manifest)
                .unwrap_or_else(|why| panic!("the manifest's field cannot be played: {why}"))
                .into_iter().map(|d| d.cards).collect()
        }
        "capsule" => {
            let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
            let decks: Vec<_> = decks_from_dir(&dir, "PI", reg).expect("read CAPSULE_DIR")
                .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
            assert_eq!(decks.len(), 5, "the capsule has five playable decks");
            decks.into_iter().map(|d| d.cards).collect()
        }
        other => panic!("CT_SET {other}: expected field or capsule"),
    }
}

/// Every game of `set` at `base`, games `from..reps` per pair or deck, in list order.
fn game_list(set: &str, n_decks: usize, base: u64, from: u64, reps: u64) -> Vec<GameSpec> {
    let mut out = Vec::new();
    match set {
        "field" => for (p, &(i, j)) in gauntlet_pairs(n_decks).iter().enumerate() {
            for r in from..reps {
                let seats = if r % 2 == 0 { [i, j] } else { [j, i] };
                out.push(GameSpec { key: format!("field:{p}:{r}"), pair_or_deck: p as u64, rep: r, seats,
                    engine_seed: mix4(base, i as u64, j as u64, r) });
            }
        },
        "capsule" => for k in 0..n_decks {
            for r in from..reps {
                out.push(GameSpec { key: format!("capsule:{k}:{r}"), pair_or_deck: k as u64, rep: r, seats: [k, k],
                    engine_seed: mix4(base, 100 + k as u64, 100 + k as u64, r) });
            }
        },
        other => panic!("CT_SET {other}: expected field or capsule"),
    }
    out
}

/// The pilots' mode, `CT_PILOT`:
/// - `true` (the default): `vmc-material` rolling out from the true state (with PIMC teacher);
/// - `sampled`: `vmc-material` rolling out from sampled worlds (with PIMC teacher);
/// - `learned_sampled`: A2.5b self-play with `ProjectedMlpValue` (`A23_MODEL`) in sampled
///   worlds, no PIMC teacher, logging `V_search` and optional single `heuristic_pick` bursts.
fn pilot_mode() -> &'static str {
    match std::env::var("CT_PILOT").as_deref() {
        Err(_) | Ok("true") => "true",
        Ok("sampled") => "sampled",
        Ok("learned_sampled") => "learned_sampled",
        Ok(other) => panic!("CT_PILOT {other}: expected true, sampled, or learned_sampled"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BurstCfg {
    rep_from: u64,
    len: usize,
    max_start: usize,
}

impl BurstCfg {
    fn from_env() -> Option<Self> {
        let rep_from: u64 = match std::env::var("CT_BURST_REP_FROM") {
            Err(std::env::VarError::NotPresent) => return None,
            Ok(s) => s.parse().unwrap_or_else(|_| panic!("CT_BURST_REP_FROM={s:?} is not a u64")),
            Err(e) => panic!("failed reading CT_BURST_REP_FROM: {e}"),
        };
        let len = env_or("CT_BURST_LEN", 25) as usize;
        let max_start = env_or("CT_BURST_MAX_START", 1110) as usize;
        assert!(len >= 1, "CT_BURST_LEN must be >= 1");
        assert!(max_start >= 1, "CT_BURST_MAX_START must be >= 1");
        Some(Self { rep_from, len, max_start })
    }

    fn cfg_token(self) -> String {
        format!("burst rep>={}/len={}/max={}", self.rep_from, self.len, self.max_start)
    }

    /// Deterministic single burst start decision index in `[0, max_start)` for
    /// burst-eligible games (`g.rep >= rep_from`), or `None` for pure games.
    fn start_for_game(self, g: &GameSpec) -> Option<usize> {
        if g.rep < self.rep_from {
            None
        } else {
            Some((mix4(g.engine_seed ^ BURST_START_SALT, g.pair_or_deck, g.rep, 0) % (self.max_start as u64)) as usize)
        }
    }
}

struct SelfPlayCfg {
    mlp: crate::mlp::ProjectedMlpValue,
    encoder_tag: &'static str,
    model_sha: String,
    burst: Option<BurstCfg>,
    vmc_rollouts: u32,
    vmc_depth: u32,
    vmc_cands: usize,
}

impl SelfPlayCfg {
    fn from_env() -> Self {
        use crate::mlp::ProjectedMlpValue;
        use crate::observation::LeafEncoderKind;

        let model_path = std::env::var("A23_MODEL").expect("set A23_MODEL for CT_PILOT=learned_sampled");
        let expect_enc = LeafEncoderKind::from_tag(
            &std::env::var("A23_EXPECT_ENCODER").expect("set A23_EXPECT_ENCODER for CT_PILOT=learned_sampled"),
        )
        .unwrap_or_else(|e| panic!("A23_EXPECT_ENCODER: {e}"));
        let expect_sha = std::env::var("A23_EXPECT_MODEL_SHA")
            .expect("set A23_EXPECT_MODEL_SHA for CT_PILOT=learned_sampled")
            .trim()
            .to_ascii_lowercase();
        assert!(
            expect_sha.len() == 64 && expect_sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "A23_EXPECT_MODEL_SHA must be 64 hex chars, got {expect_sha:?}"
        );
        // Read bytes once, verify digest, then parse those exact bytes.
        let bytes = std::fs::read(&model_path).expect("read A23_MODEL");
        let sha = crate::corpus_export::sha256_bytes_hex(&bytes);
        assert_eq!(sha, expect_sha, "A23_MODEL sha256 {sha} != A23_EXPECT_MODEL_SHA {expect_sha}");
        let mlp = ProjectedMlpValue::from_bytes(&bytes).expect("parse A23_MODEL");
        assert_eq!(
            mlp.encoder_kind(),
            expect_enc,
            "A23_MODEL encoder {:?} != A23_EXPECT_ENCODER {:?}",
            mlp.encoder_kind(),
            expect_enc
        );
        Self {
            encoder_tag: mlp.encoder_kind().short_tag(),
            mlp,
            model_sha: sha,
            burst: BurstCfg::from_env(),
            vmc_rollouts: 6,
            vmc_depth: 25,
            vmc_cands: 10,
        }
    }
}

fn pilot(seed: u64, seat_decks: &[Vec<CardId>]) -> ValueMcPolicy {
    match pilot_mode() {
        "sampled" => ValueMcPolicy::sampled_with_budget(Box::new(MaterialValue), seed, 6, 25, 10, seat_decks.to_vec()),
        _ => ValueMcPolicy::with_budget(Box::new(MaterialValue), seed, 6, 25, 10),
    }
}

/// Play one A2.5b self-play game (`learned_sampled`, no PIMC teacher) with an
/// optional single `heuristic_pick` burst of `burst.len` all-pending decisions
/// starting at `d_start ~ Uniform[0, burst.max_start)`, writing `game`, `lab`,
/// and `end` rows to `out`.
///
/// `burst_phase` values recorded on `lab` rows:
/// - `0`: pure on-policy game (no burst scheduled)
/// - `1`: mid-burst (`heuristic_pick` active; excluded from training, descriptive only)
/// - `2`: exact burst-end handover (`decision_idx == d_start + burst.len`, always emitted)
/// - `3`: post-burst on-policy continuation (`decision_idx > d_start + burst.len`)
/// - `4`: pre-burst on-policy prefix (`decision_idx < d_start`)
#[allow(clippy::too_many_arguments)]
fn play_selfplay_to_writer<W: std::io::Write>(
    out: &mut W,
    reg: &CardRegistry,
    decks: &[Vec<CardId>],
    g: &GameSpec,
    sp: &SelfPlayCfg,
    stride: u64,
    max_decisions: u32,
    game_secs: f64,
) {
    let seat_decks: Vec<Vec<CardId>> = g.seats.iter().map(|&k| decks[k].clone()).collect();
    let (s0, s1) = (g.engine_seed ^ SEAT0, g.engine_seed ^ SEAT1);
    let mut pilots = [
        ValueMcPolicy::sampled_with_budget(
            Box::new(sp.mlp.clone()),
            s0,
            sp.vmc_rollouts,
            sp.vmc_depth,
            sp.vmc_cands,
            seat_decks.clone(),
        ),
        ValueMcPolicy::sampled_with_budget(
            Box::new(sp.mlp.clone()),
            s1,
            sp.vmc_rollouts,
            sp.vmc_depth,
            sp.vmc_cands,
            seat_decks.clone(),
        ),
    ];
    let burst_start = sp.burst.and_then(|b| b.start_for_game(g));
    let burst_len = sp.burst.map(|b| b.len).unwrap_or(0);
    let mut burst_rng = ChaCha8Rng::seed_from_u64(g.engine_seed ^ BURST_RNG_SALT);
    match burst_start {
        Some(d) => writeln!(
            out,
            "game\t{}\t{}\t{}\t{}\t{s0}\t{s1}\tburst_start={d}",
            g.key, g.seats[0], g.seats[1], g.engine_seed
        ),
        None => writeln!(
            out,
            "game\t{}\t{}\t{}\t{}\t{s0}\t{s1}\tburst_start=-",
            g.key, g.seats[0], g.seats[1], g.engine_seed
        ),
    }
    .expect("write game row");

    let t0 = Instant::now();
    let (mut state, mut yld) = new_game(seat_decks, reg, g.engine_seed);
    let mut acts: Vec<usize> = Vec::new();
    let mut multi = 0u64;
    let (ending, winner) = loop {
        let (p, legal) = match yld {
            EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
            EngineYield::GameOver(_) => break ("draw", "-".to_string()),
            EngineYield::PendingDecision { player, legal_actions, .. } => (player, legal_actions),
        };
        if legal.is_empty() { break ("stuck", "-".into()); }
        if acts.len() as u32 >= max_decisions { break ("cap", "-".into()); }
        if t0.elapsed().as_secs_f64() >= game_secs { break ("wall", "-".into()); }

        let dec_idx = acts.len();
        let phase: u8 = match burst_start {
            None => 0,
            Some(d) => {
                if dec_idx < d {
                    4
                } else if dec_idx < d + burst_len {
                    1
                } else if dec_idx == d + burst_len {
                    2
                } else {
                    3
                }
            }
        };

        let (a, v_search) = if phase == 1 {
            if Some(dec_idx) == burst_start {
                pilots[0].clear_plan();
                pilots[1].clear_plan();
            }
            let idx = heuristic_pick(&state, reg, p, &legal, &mut burst_rng);
            (legal[idx].clone(), None)
        } else {
            pilots[p as usize].choose_with_score(&state, reg, p, &legal)
        };
        let chosen = legal.iter().position(|x| *x == a)
            .unwrap_or_else(|| panic!("{} decision {dec_idx}: the pilot chose off the legal list", g.key));

        // Always emit exact burst-end handover (phase 2) regardless of stride or
        // forced-move status; otherwise emit every stride-th multi-action decision.
        let emit_lab = phase == 2 || (legal.len() > 1 && multi % stride == 0);
        if legal.len() > 1 { multi += 1; }
        if emit_lab {
            let (vs_flag, vs_val) = match v_search {
                Some(v) => (1u8, v),
                None => (0u8, 0.0f32),
            };
            writeln!(
                out,
                "lab\t{}\t{dec_idx}\t{p}\t{}\t{}\t{chosen}\t{vs_val:.4}\tvsearch={vs_flag};phase={phase}",
                g.key, state.turn.turn_number, legal.len()
            )
            .expect("write lab row");
        }
        acts.push(chosen);
        let (s, y) = step(state, a, reg);
        state = s;
        yld = y;
    };
    let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
    writeln!(
        out,
        "end\t{}\t{}\t{ending}\t{winner}\t{:.2}\t{}",
        g.key,
        acts.len(),
        t0.elapsed().as_secs_f64(),
        list.join(",")
    )
    .expect("write end row");
}

/// Play one game, printing its `game`, `lab` and `end` rows.
fn play(reg: &CardRegistry, decks: &[Vec<CardId>], g: &GameSpec, stride: u64, game_secs: f64) {
    let seat_decks: Vec<Vec<CardId>> = g.seats.iter().map(|&k| decks[k].clone()).collect();
    let (s0, s1) = (g.engine_seed ^ SEAT0, g.engine_seed ^ SEAT1);
    let mut pilots = [pilot(s0, &seat_decks), pilot(s1, &seat_decks)];
    let (samples, cap) = pimc_budget();
    let mut teacher = PimcPolicy::with_budget(g.engine_seed ^ TEACHER, seat_decks.clone(), samples, cap, 10);
    println!("game\t{}\t{}\t{}\t{}\t{s0}\t{s1}", g.key, g.seats[0], g.seats[1], g.engine_seed);
    let t0 = Instant::now();
    let (mut state, mut yld) = new_game(seat_decks, reg, g.engine_seed);
    let mut acts: Vec<usize> = Vec::new();
    let mut multi = 0u64;
    let (ending, winner) = loop {
        let (p, legal) = match yld {
            EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
            EngineYield::GameOver(_) => break ("draw", "-".to_string()),
            EngineYield::PendingDecision { player, legal_actions, .. } => (player, legal_actions),
        };
        if legal.is_empty() { break ("stuck", "-".into()); }
        if acts.len() as u32 >= MAX_DECISIONS { break ("cap", "-".into()); }
        if t0.elapsed().as_secs_f64() >= game_secs { break ("wall", "-".into()); }
        let label = legal.len() > 1 && multi % stride == 0;
        if legal.len() > 1 { multi += 1; }
        let scored = if label { teacher.score_actions(&state, reg, p, &legal) } else { Vec::new() };
        let a = pilots[p as usize].choose(&state, reg, p, &legal);
        let chosen = legal.iter().position(|x| *x == a)
            .unwrap_or_else(|| panic!("{} decision {}: the pilot chose off the legal list", g.key, acts.len()));
        if label {
            let best = scored.iter().map(|s| s.score).fold(f32::NEG_INFINITY, f32::max);
            let cands: Vec<String> = scored.iter().map(|s| {
                let i = if s.plan.len() == 1 { legal.iter().position(|x| *x == s.action) } else { None };
                match i {
                    Some(i) => format!("{i}:{:.4}", s.score),
                    None => format!("p{}:{:.4}", s.plan.len(), s.score),
                }
            }).collect();
            println!("lab\t{}\t{}\t{p}\t{}\t{}\t{chosen}\t{best:.4}\t{}",
                g.key, acts.len(), state.turn.turn_number, legal.len(), cands.join(";"));
        }
        acts.push(chosen);
        let (s, y) = step(state, a, reg);
        state = s;
        yld = y;
    };
    let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
    println!("end\t{}\t{}\t{ending}\t{winner}\t{:.2}\t{}", g.key, acts.len(), t0.elapsed().as_secs_f64(), list.join(","));
}

/// The state before decision `upto` of a game, by stepping its chosen indices
/// from its seed: the player to move, the turn and the legal list's length at
/// each decision, in order, and the engine's yield after the last one.
fn replay(reg: &CardRegistry, decks: &[Vec<CardId>], g: &GameSpec, acts: &[usize]) -> (Vec<(PlayerId, u32, usize)>, EngineYield) {
    let seat_decks: Vec<Vec<CardId>> = g.seats.iter().map(|&k| decks[k].clone()).collect();
    let (mut state, mut yld) = new_game(seat_decks, reg, g.engine_seed);
    let mut out = Vec::new();
    for (n, &i) in acts.iter().enumerate() {
        let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
            panic!("{} decision {n}: the game is over in replay", g.key);
        };
        assert!(i < legal_actions.len(), "{} decision {n}: index {i} past {} legal actions", g.key, legal_actions.len());
        out.push((player, state.turn.turn_number, legal_actions.len()));
        let (s, y) = step(state, legal_actions[i].clone(), reg);
        state = s;
        yld = y;
    }
    (out, yld)
}

#[test]
#[ignore]
fn teacher_corpus() {
    let reg = arcana_cards::build_catalog();
    let set = std::env::var("CT_SET").expect("set CT_SET to field or capsule");
    let (base, reps, from) = (env_u64("CT_BASE"), env_u64("CT_REPS"), env_or("CT_REP_FROM", 0));
    assert!(from < reps, "CT_REP_FROM {from} must be below CT_REPS {reps}");
    let (k, n) = std::env::var("CT_SHARD").expect("set CT_SHARD to k/K").split_once('/')
        .map(|(a, b)| (a.parse::<usize>().expect("CT_SHARD"), b.parse::<usize>().expect("CT_SHARD")))
        .expect("CT_SHARD is k/K");
    assert!(k < n, "CT_SHARD {k}/{n}");
    let stride = env_or("CT_STRIDE", 1).max(1);
    let game_secs = env_or("CT_GAME_SECS", 900) as f64;
    let decks = load_decks(&set, &reg);
    let games = game_list(&set, decks.len(), base, from, reps);
    let mode = pilot_mode();
    // A blank line first, so libtest's "test ... " prefix ends on it.
    println!();
    if mode == "learned_sampled" {
        let sp = SelfPlayCfg::from_env();
        let burst_tok = sp.burst.map(BurstCfg::cfg_token).unwrap_or_else(|| "burst none".to_string());
        println!(
            "cfg\tcorpus\t{set}\tbase {base}\treps {from}..{reps}\tshard {k}/{n}\tstride {stride}\tpimc none\tgame_secs {game_secs}\tvmc {}/{}/{} learned_sampled\tencoder {}\tmodel_sha {}\t{burst_tok}\tdecks {}\tgames {}",
            sp.vmc_rollouts,
            sp.vmc_depth,
            sp.vmc_cands,
            sp.encoder_tag,
            sp.model_sha,
            decks.len(),
            games.len()
        );
        let stdout = std::io::stdout();
        let mut handle = stdout.lock();
        for g in games.iter().enumerate().filter(|(q, _)| q % n == k).map(|(_, g)| g) {
            play_selfplay_to_writer(&mut handle, &reg, &decks, g, &sp, stride, MAX_DECISIONS, game_secs);
        }
        println!("done\t{set}\t{k}/{n}");
        return;
    }
    let (s, c) = pimc_budget();
    println!("cfg\tcorpus\t{set}\tbase {base}\treps {from}..{reps}\tshard {k}/{n}\tstride {stride}\tpimc {s}/{c}/10\tgame_secs {game_secs}\tvmc 6/25/10 {mode}\tdecks {}\tgames {}",
        decks.len(), games.len());
    for g in games.iter().enumerate().filter(|(q, _)| q % n == k).map(|(_, g)| g) {
        play(&reg, &decks, g, stride, game_secs);
    }
    println!("done\t{set}\t{k}/{n}");
}

/// Check a corpus file (`CT_REPLAY`): every game's chosen indices replay from
/// its seed, and every `lab` row's player, turn and legal length are the
/// replay's at that decision. `CT_SET`, `CT_BASE`, `CT_REP_FROM` and `CT_REPS`
/// as the file's.
#[test]
#[ignore]
fn teacher_corpus_replay() {
    let reg = arcana_cards::build_catalog();
    let set = std::env::var("CT_SET").expect("set CT_SET");
    let (base, reps, from) = (env_u64("CT_BASE"), env_u64("CT_REPS"), env_or("CT_REP_FROM", 0));
    let decks = load_decks(&set, &reg);
    let games: HashMap<String, GameSpec> = game_list(&set, decks.len(), base, from, reps)
        .into_iter().map(|g| (g.key.clone(), g)).collect();
    let file = std::fs::File::open(std::env::var("CT_REPLAY").expect("set CT_REPLAY")).expect("open CT_REPLAY");
    let mut labs: HashMap<String, Vec<(usize, PlayerId, u32, usize)>> = HashMap::new();
    let (mut checked_games, mut checked_labs, mut checked_ends) = (0u64, 0u64, 0u64);
    for line in std::io::BufReader::new(file).lines() {
        let line = line.expect("read CT_REPLAY");
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "game" => {
                let g = &games[f[1]];
                assert_eq!((f[2].parse::<usize>().unwrap(), f[3].parse::<usize>().unwrap()), (g.seats[0], g.seats[1]), "{}", f[1]);
                assert_eq!(f[4].parse::<u64>().unwrap(), g.engine_seed, "{}", f[1]);
            }
            "lab" => labs.entry(f[1].to_string()).or_default().push((
                f[2].parse().unwrap(), f[3].parse().unwrap(), f[4].parse().unwrap(), f[5].parse().unwrap())),
            "end" => {
                let g = &games[f[1]];
                let acts: Vec<usize> = if f[6].is_empty() { Vec::new() }
                    else { f[6].split(',').map(|x| x.parse().unwrap()).collect() };
                assert_eq!(acts.len(), f[2].parse::<usize>().unwrap(), "{}", f[1]);
                let (seen, last) = replay(&reg, &decks, g, &acts);
                // The game must end where and as it ended: a win by the
                // recorded seat, a draw, or a decision still pending when
                // the run stopped it (wall clock, decision cap, empty list).
                match (f[3], &last) {
                    ("win", EngineYield::GameOver(GameResult::Win(w))) =>
                        assert_eq!(w.to_string(), f[4], "{} winner", f[1]),
                    ("draw", EngineYield::GameOver(r)) =>
                        assert!(!matches!(r, GameResult::Win(_)), "{} ended {r:?}, recorded a draw", f[1]),
                    ("wall" | "cap", EngineYield::PendingDecision { legal_actions, .. }) =>
                        assert!(!legal_actions.is_empty(), "{} {} with an empty legal list", f[1], f[3]),
                    ("stuck", EngineYield::PendingDecision { legal_actions, .. }) =>
                        assert!(legal_actions.is_empty(), "{} recorded stuck, replay has {} legal actions", f[1], legal_actions.len()),
                    (ending, _) => panic!("{} recorded {ending}, replay ends otherwise", f[1]),
                }
                checked_ends += 1;
                for (n, p, turn, len) in labs.remove(f[1]).unwrap_or_default() {
                    assert_eq!(seen[n], (p, turn, len), "{} decision {n}", f[1]);
                    checked_labs += 1;
                }
                checked_games += 1;
            }
            _ => {}
        }
    }
    assert!(labs.is_empty(), "lab rows without an end row: {:?}", labs.keys().collect::<Vec<_>>());
    println!("replayed {checked_games} games and {checked_labs} labeled states; {checked_ends} endings match");
    assert!(checked_games > 0);
}

#[test]
fn selfplay_burst_state_machine_counts_all_decisions_and_replays() {
    use crate::mlp::{Activation, ProjectedMlpValue};
    use crate::observation::LeafEncoderKind;

    let reg = arcana_cards::build_catalog();
    let decks = vec![
        crate::deckeval::sample_deck(&reg, 5),
        crate::deckeval::sample_deck(&reg, 7),
    ];
    let mlp = ProjectedMlpValue::random_dummy_with_encoder(
        16,
        Activation::Relu,
        LeafEncoderKind::BasicE3,
        20261212,
    );
    let sp = SelfPlayCfg {
        encoder_tag: mlp.encoder_kind().short_tag(),
        model_sha: "0".repeat(64),
        mlp,
        burst: Some(BurstCfg { rep_from: 1, len: 25, max_start: 10 }),
        vmc_rollouts: 2,
        vmc_depth: 5,
        vmc_cands: 4,
    };

    // Game 0 (rep=0 < rep_from=1): pure game -> burst_start=-, all labs phase=0.
    // Game 1 (rep=1 >= rep_from=1): burst game with d_start in [0, 10), len=25, max_decisions=60
    //   -> guaranteed to traverse phases 4 (if d>0), 1 (exact 25 decisions), 2 (exact d+25), 3 (>d+25).
    let g_pure = GameSpec {
        key: "field:0:0".to_string(),
        pair_or_deck: 0,
        rep: 0,
        seats: [0, 1],
        engine_seed: mix4(9997, 0, 1, 0),
    };
    let g_burst = GameSpec {
        key: "field:0:1".to_string(),
        pair_or_deck: 0,
        rep: 1,
        seats: [1, 0],
        engine_seed: mix4(9997, 0, 1, 1),
    };
    let d_start = sp.burst.unwrap().start_for_game(&g_burst).expect("burst start");
    assert!(d_start < 10);

    let mut buf1 = Vec::<u8>::new();
    let mut buf2 = Vec::<u8>::new();
    // Use stride=7 so phase=2 handover emission is tested even when multi % 7 != 0.
    for buf in [&mut buf1, &mut buf2] {
        play_selfplay_to_writer(buf, &reg, &decks, &g_pure, &sp, 7, 60, 120.0);
        play_selfplay_to_writer(buf, &reg, &decks, &g_burst, &sp, 7, 60, 120.0);
    }
    // Strip the timing column on `end` rows before asserting deterministic identity.
    let strip_secs = |bytes: &[u8]| -> Vec<String> {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .lines()
            .map(|l| {
                if l.starts_with("end\t") {
                    let mut f: Vec<&str> = l.split('\t').collect();
                    f[5] = "0.00";
                    f.join("\t")
                } else {
                    l.to_string()
                }
            })
            .collect()
    };
    let lines1 = strip_secs(&buf1);
    assert_eq!(lines1, strip_secs(&buf2), "self-play burst generation must be deterministic");

    let mut pure_phases = Vec::new();
    let mut burst_labs: Vec<(usize, u8, u8)> = Vec::new();
    let mut games_map = HashMap::new();
    games_map.insert(g_pure.key.clone(), g_pure.clone());
    games_map.insert(g_burst.key.clone(), g_burst.clone());
    let mut saw_burst_start = None;
    let mut saw_pure_start = false;
    let mut burst_n_acts = 0usize;

    for line in &lines1 {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "game" => {
                assert_eq!(f.len(), 8);
                if f[1] == "field:0:0" {
                    assert_eq!(f[7], "burst_start=-");
                    saw_pure_start = true;
                } else {
                    assert_eq!(f[7], format!("burst_start={d_start}"));
                    saw_burst_start = Some(d_start);
                }
            }
            "lab" => {
                assert_eq!(f.len(), 9);
                let dec: usize = f[2].parse().unwrap();
                let mut parts = f[8].split(';');
                let vs: u8 = parts.next().unwrap().strip_prefix("vsearch=").unwrap().parse().unwrap();
                let ph: u8 = parts.next().unwrap().strip_prefix("phase=").unwrap().parse().unwrap();
                assert!(vs <= 1 && ph <= 4);
                if f[1] == "field:0:0" {
                    pure_phases.push(ph);
                } else {
                    burst_labs.push((dec, ph, vs));
                }
            }
            "end" => {
                let g = &games_map[f[1]];
                let acts: Vec<usize> = f[6].split(',').map(|x| x.parse().unwrap()).collect();
                assert_eq!(acts.len(), f[2].parse::<usize>().unwrap());
                if f[1] == "field:0:1" {
                    burst_n_acts = acts.len();
                }
                let (seen, _) = replay(&reg, &decks, g, &acts);
                assert_eq!(seen.len(), acts.len());
            }
            _ => {}
        }
    }
    assert!(saw_pure_start && saw_burst_start == Some(d_start));
    assert!(!pure_phases.is_empty() && pure_phases.iter().all(|&p| p == 0));
    assert!(burst_n_acts > d_start + 25, "burst game must run past handover (len={burst_n_acts})");
    // Exact handover at dec == d_start + 25 must appear once with phase=2.
    let phase2: Vec<_> = burst_labs.iter().copied().filter(|&(_, ph, _)| ph == 2).collect();
    assert_eq!(phase2.len(), 1, "expected exactly 1 phase-2 handover row, got {phase2:?}");
    assert_eq!(phase2[0].0, d_start + 25);
    // Every phase-1 row must sit in [d_start, d_start + 25) and have vsearch=0.
    for &(dec, ph, vs) in &burst_labs {
        if dec < d_start {
            assert_eq!(ph, 4);
        } else if dec < d_start + 25 {
            assert_eq!(ph, 1);
            assert_eq!(vs, 0, "mid-burst heuristic_pick must record vsearch=0");
        } else if dec == d_start + 25 {
            assert_eq!(ph, 2);
        } else {
            assert_eq!(ph, 3);
        }
    }
    assert!(burst_labs.iter().any(|&(_, ph, _)| ph == 1), "expected mid-burst rows");
    assert!(burst_labs.iter().any(|&(_, ph, _)| ph == 3), "expected post-burst rows");

    // Game ending before d_start skips the burst cleanly (only phase 4 rows, no phase 1/2/3).
    let mut sp_late = sp;
    sp_late.burst = Some(BurstCfg { rep_from: 1, len: 25, max_start: 1000 });
    let mut g_skip = g_burst;
    // Pick a seed where d_start >= 60 (we cap game at 40 decisions).
    for salt in 0..100u64 {
        g_skip.engine_seed = mix4(9997, 0, 1, 10 + salt);
        if sp_late.burst.unwrap().start_for_game(&g_skip).unwrap() >= 60 {
            break;
        }
    }
    let mut skip_buf = Vec::new();
    play_selfplay_to_writer(&mut skip_buf, &reg, &decks, &g_skip, &sp_late, 1, 40, 120.0);
    let skip_txt = String::from_utf8(skip_buf).unwrap();
    let skip_phases: Vec<u8> = skip_txt
        .lines()
        .filter(|l| l.starts_with("lab\t"))
        .map(|l| l.split('\t').nth(8).unwrap().split(';').nth(1).unwrap().strip_prefix("phase=").unwrap().parse().unwrap())
        .collect();
    assert!(!skip_phases.is_empty() && skip_phases.iter().all(|&p| p == 4), "late-start game must emit only phase 4");
}
