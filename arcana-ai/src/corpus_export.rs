//! A2.3 teacher-corpus feature exporter (Rust → flat binary memmap for PyTorch).
//!
//! Reads the tab-separated shards emitted by `search::teacher_corpus` (`game`,
//! `lab`, `end` rows), replays each game deterministically from its seed and
//! recorded action indices, validates every `lab` row against the replayed
//! engine state, samples every `lab_stride`-th labeled state within each game
//! (registered default: 4, i.e., 1-in-4), projects the state to **both**
//! players' views via [`crate::information_set::project`], encodes 123
//! perspective-relative floats with [`BasicE2Encoder::encode_into`], and writes
//! flat little-endian binary arrays:
//!
//! - `X.f32`          — `(N, 123)` little-endian `f32`
//! - `y.f32`          — `(N,)` little-endian `f32` in `[0, 1]`
//!                      (mover `(v + 1) / 2`, opponent `(1 - v) / 2`)
//! - `game_idx.u32`   — `(N,)` little-endian `u32` index into `games.tsv`
//! - `is_mover.u8`    — `(N,)` `u8` (`1` = mover, `0` = opponent)
//! - `perspective.u8` — `(N,)` `u8` (`0` = seat 0, `1` = seat 1)
//! - `games.tsv`      — header + one row per exported game:
//!                      `game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows`
//!
//! Every exported feature vector passes through `information_set::project`,
//! enforcing A2.3's honesty invariant structurally before any data reaches
//! Python.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use arcana_core::engine::{new_game, step, EngineYield};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameResult;
use arcana_core::types::{CardId, PlayerId};

use crate::information_set::project;
use crate::observation::{BasicE2Encoder, Encoder, BASIC_E2_DIM_TWO_PLAYERS};

/// Metadata for a single parsed `game` row.
#[derive(Clone, Debug)]
struct ParsedGame {
    key: String,
    set: String,
    pair_or_deck: usize,
    rep: u64,
    seats: [usize; 2],
    engine_seed: u64,
}

/// Metadata for a single parsed `lab` row.
#[derive(Clone, Debug)]
struct ParsedLab {
    decision_idx: usize,
    player: PlayerId,
    turn: u32,
    legal_len: usize,
    best_score: f32,
}

/// Summary returned by [`export_corpus_files`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportStats {
    pub games: u64,
    pub total_labs: u64,
    pub sampled_labs: u64,
    pub rows: u64,
}

/// Parse a `teacher_corpus.rs` game key (`field:<pair>:<rep>` or
/// `capsule:<deck>:<rep>`).
fn parse_game_key(key: &str) -> Result<(String, usize, u64), String> {
    let mut parts = key.split(':');
    let set = parts.next().ok_or_else(|| format!("malformed game key {key:?}"))?;
    let idx: usize = parts
        .next()
        .ok_or_else(|| format!("malformed game key {key:?}"))?
        .parse()
        .map_err(|_| format!("bad pair/deck index in key {key:?}"))?;
    let rep: u64 = parts
        .next()
        .ok_or_else(|| format!("malformed game key {key:?}"))?
        .parse()
        .map_err(|_| format!("bad rep in key {key:?}"))?;
    if parts.next().is_some() {
        return Err(format!("extra fields in game key {key:?}"));
    }
    Ok((set.to_string(), idx, rep))
}

/// Export one or more `teacher_corpus.rs` TSV shards to flat binary memmap
/// files inside `out_dir`.
///
/// * `decks`: decklists indexed by the seat indices recorded in the `game` rows.
/// * `lab_stride`: sample every `lab_stride`-th `lab` row within each game
///   (`1` keeps all; `4` is A2.3's registered 1-in-4 sampling).
/// * `both_perspectives`: if `true` (A2.3 registered), emits both the mover
///   row `(v + 1) / 2` and the opponent row `(1 - v) / 2`, each encoded from
///   its own `information_set::project`.
pub fn export_corpus_files(
    tsv_paths: &[impl AsRef<Path>],
    out_dir: impl AsRef<Path>,
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    lab_stride: usize,
    both_perspectives: bool,
) -> Result<ExportStats, String> {
    if lab_stride == 0 {
        return Err("lab_stride must be >= 1".to_string());
    }
    let out_dir = out_dir.as_ref();
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let mut x_w = BufWriter::new(
        File::create(out_dir.join("X.f32")).map_err(|e| format!("create X.f32: {e}"))?,
    );
    let mut y_w = BufWriter::new(
        File::create(out_dir.join("y.f32")).map_err(|e| format!("create y.f32: {e}"))?,
    );
    let mut g_w = BufWriter::new(
        File::create(out_dir.join("game_idx.u32")).map_err(|e| format!("create game_idx.u32: {e}"))?,
    );
    let mut m_w = BufWriter::new(
        File::create(out_dir.join("is_mover.u8")).map_err(|e| format!("create is_mover.u8: {e}"))?,
    );
    let mut p_w = BufWriter::new(
        File::create(out_dir.join("perspective.u8")).map_err(|e| format!("create perspective.u8: {e}"))?,
    );
    let mut games_w = BufWriter::new(
        File::create(out_dir.join("games.tsv")).map_err(|e| format!("create games.tsv: {e}"))?,
    );
    writeln!(games_w, "game_idx\tkey\tset\tpair_or_deck\trep\tseat0\tseat1\tending\twinner\tn_rows")
        .map_err(|e| format!("write games.tsv header: {e}"))?;

    let encoder = BasicE2Encoder::for_two_players();
    let mut stats = ExportStats::default();
    let mut feat_buf = [0.0f32; BASIC_E2_DIM_TWO_PLAYERS];

    for path in tsv_paths {
        let path = path.as_ref();
        let file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let reader = BufReader::new(file);

        let mut pending_games: HashMap<String, ParsedGame> = HashMap::new();
        let mut pending_labs: HashMap<String, Vec<ParsedLab>> = HashMap::new();

        for (lineno, line) in reader.lines().enumerate() {
            let line = line.map_err(|e| format!("{}:{}: read error: {e}", path.display(), lineno + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            match f[0] {
                "game" => {
                    if f.len() < 5 {
                        return Err(format!("{}:{}: malformed game row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    let (set, pair_or_deck, rep) = parse_game_key(&key)?;
                    let s0: usize = f[2].parse().map_err(|_| format!("{}:{}: bad seat0", path.display(), lineno + 1))?;
                    let s1: usize = f[3].parse().map_err(|_| format!("{}:{}: bad seat1", path.display(), lineno + 1))?;
                    let engine_seed: u64 = f[4].parse().map_err(|_| format!("{}:{}: bad seed", path.display(), lineno + 1))?;
                    if s0 >= decks.len() || s1 >= decks.len() {
                        return Err(format!("{}:{}: seat deck index out of bounds ({s0}, {s1} >= {})", path.display(), lineno + 1, decks.len()));
                    }
                    pending_games.insert(
                        key.clone(),
                        ParsedGame { key, set, pair_or_deck, rep, seats: [s0, s1], engine_seed },
                    );
                }
                "lab" => {
                    if f.len() < 8 {
                        return Err(format!("{}:{}: malformed lab row", path.display(), lineno + 1));
                    }
                    let key = f[1].to_string();
                    let decision_idx: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision idx", path.display(), lineno + 1))?;
                    let player: PlayerId = f[3].parse().map_err(|_| format!("{}:{}: bad player", path.display(), lineno + 1))?;
                    let turn: u32 = f[4].parse().map_err(|_| format!("{}:{}: bad turn", path.display(), lineno + 1))?;
                    let legal_len: usize = f[5].parse().map_err(|_| format!("{}:{}: bad legal_len", path.display(), lineno + 1))?;
                    let best_score: f32 = f[7].parse().map_err(|_| format!("{}:{}: bad best_score", path.display(), lineno + 1))?;
                    if !best_score.is_finite() {
                        return Err(format!("{}:{}: non-finite best_score {best_score}", path.display(), lineno + 1));
                    }
                    pending_labs.entry(key).or_default().push(ParsedLab {
                        decision_idx,
                        player,
                        turn,
                        legal_len,
                        best_score,
                    });
                }
                "end" => {
                    if f.len() < 7 {
                        return Err(format!("{}:{}: malformed end row", path.display(), lineno + 1));
                    }
                    let key = f[1];
                    let g = pending_games.remove(key).ok_or_else(|| {
                        format!("{}:{}: end row for unknown game {key}", path.display(), lineno + 1)
                    })?;
                    let n_acts: usize = f[2].parse().map_err(|_| format!("{}:{}: bad decision count", path.display(), lineno + 1))?;
                    let ending = f[3];
                    let winner = f[4];
                    let acts: Vec<usize> = if f[6].is_empty() {
                        Vec::new()
                    } else {
                        f[6].split(',')
                            .map(|x| x.parse::<usize>().map_err(|_| format!("{}:{}: bad action index {x:?}", path.display(), lineno + 1)))
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    if acts.len() != n_acts {
                        return Err(format!("{}:{}: {} action count {} != {}", path.display(), lineno + 1, g.key, acts.len(), n_acts));
                    }
                    let labs = pending_labs.remove(key).unwrap_or_default();
                    let game_idx = stats.games as u32;
                    let game_rows = replay_and_export_game(
                        &g,
                        ending,
                        winner,
                        &acts,
                        &labs,
                        decks,
                        registry,
                        &encoder,
                        lab_stride,
                        both_perspectives,
                        game_idx,
                        &mut feat_buf,
                        &mut x_w,
                        &mut y_w,
                        &mut g_w,
                        &mut m_w,
                        &mut p_w,
                        &mut stats,
                    )?;
                    writeln!(
                        games_w,
                        "{game_idx}\t{}\t{}\t{}\t{}\t{}\t{}\t{ending}\t{winner}\t{game_rows}",
                        g.key, g.set, g.pair_or_deck, g.rep, g.seats[0], g.seats[1]
                    )
                    .map_err(|e| format!("write games.tsv: {e}"))?;
                    stats.games += 1;
                }
                _ => {}
            }
        }

        if !pending_games.is_empty() || !pending_labs.is_empty() {
            return Err(format!(
                "{}: unfinished games without end row ({} games, {} lab buckets)",
                path.display(),
                pending_games.len(),
                pending_labs.len()
            ));
        }
    }

    x_w.flush().map_err(|e| format!("flush X.f32: {e}"))?;
    y_w.flush().map_err(|e| format!("flush y.f32: {e}"))?;
    g_w.flush().map_err(|e| format!("flush game_idx.u32: {e}"))?;
    m_w.flush().map_err(|e| format!("flush is_mover.u8: {e}"))?;
    p_w.flush().map_err(|e| format!("flush perspective.u8: {e}"))?;
    games_w.flush().map_err(|e| format!("flush games.tsv: {e}"))?;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn replay_and_export_game(
    g: &ParsedGame,
    ending: &str,
    winner: &str,
    acts: &[usize],
    labs: &[ParsedLab],
    decks: &[Vec<CardId>],
    registry: &CardRegistry,
    encoder: &BasicE2Encoder,
    lab_stride: usize,
    both_perspectives: bool,
    game_idx: u32,
    feat_buf: &mut [f32; BASIC_E2_DIM_TWO_PLAYERS],
    x_w: &mut BufWriter<File>,
    y_w: &mut BufWriter<File>,
    g_w: &mut BufWriter<File>,
    m_w: &mut BufWriter<File>,
    p_w: &mut BufWriter<File>,
    stats: &mut ExportStats,
) -> Result<u64, String> {
    let seat_decks = vec![decks[g.seats[0]].clone(), decks[g.seats[1]].clone()];
    let (mut state, mut yld) = new_game(seat_decks, registry, g.engine_seed);

    let mut lab_cursor = 0usize;
    let mut game_rows = 0u64;

    for (n, &act_idx) in acts.iter().enumerate() {
        let EngineYield::PendingDecision { player, legal_actions, .. } = yld else {
            return Err(format!("{} decision {n}: game ended early during replay", g.key));
        };
        if act_idx >= legal_actions.len() {
            return Err(format!("{} decision {n}: action index {act_idx} >= {}", g.key, legal_actions.len()));
        }

        if lab_cursor < labs.len() && labs[lab_cursor].decision_idx == n {
            let lab = &labs[lab_cursor];
            if lab.player != player || lab.turn != state.turn.turn_number || lab.legal_len != legal_actions.len() {
                return Err(format!(
                    "{} decision {n}: lab mismatch (file p={} t={} len={} vs replay p={} t={} len={})",
                    g.key, lab.player, lab.turn, lab.legal_len, player, state.turn.turn_number, legal_actions.len()
                ));
            }
            stats.total_labs += 1;
            if lab_cursor % lab_stride == 0 {
                stats.sampled_labs += 1;
                let v = lab.best_score.clamp(-1.0, 1.0);
                let mover_y = ((v + 1.0) / 2.0).clamp(0.0, 1.0);
                write_projected_row(
                    &state, player, mover_y, 1, game_idx, encoder, feat_buf, x_w, y_w, g_w, m_w, p_w,
                )?;
                game_rows += 1;
                stats.rows += 1;

                if both_perspectives {
                    let opp: PlayerId = 1 - player;
                    let opp_y = ((1.0 - v) / 2.0).clamp(0.0, 1.0);
                    write_projected_row(
                        &state, opp, opp_y, 0, game_idx, encoder, feat_buf, x_w, y_w, g_w, m_w, p_w,
                    )?;
                    game_rows += 1;
                    stats.rows += 1;
                }
            }
            lab_cursor += 1;
        }

        let (s, y) = step(state, legal_actions[act_idx].clone(), registry);
        state = s;
        yld = y;
    }

    if lab_cursor != labs.len() {
        return Err(format!("{}: {} unconsumed lab rows after replay", g.key, labs.len() - lab_cursor));
    }

    // Verify terminal ending matches the recorded end row.
    match (ending, &yld) {
        ("win", EngineYield::GameOver(GameResult::Win(w))) if w.to_string() == winner => {}
        ("draw", EngineYield::GameOver(r)) if !matches!(r, GameResult::Win(_)) => {}
        ("wall" | "cap", EngineYield::PendingDecision { legal_actions, .. }) if !legal_actions.is_empty() => {}
        ("stuck", EngineYield::PendingDecision { legal_actions, .. }) if legal_actions.is_empty() => {}
        _ => return Err(format!("{}: recorded ending {ending}/{winner} disagrees with replay {yld:?}", g.key)),
    }

    Ok(game_rows)
}

#[allow(clippy::too_many_arguments)]
fn write_projected_row(
    state: &arcana_core::state::GameState,
    perspective: PlayerId,
    target: f32,
    is_mover: u8,
    game_idx: u32,
    encoder: &BasicE2Encoder,
    feat_buf: &mut [f32; BASIC_E2_DIM_TWO_PLAYERS],
    x_w: &mut BufWriter<File>,
    y_w: &mut BufWriter<File>,
    g_w: &mut BufWriter<File>,
    m_w: &mut BufWriter<File>,
    p_w: &mut BufWriter<File>,
) -> Result<(), String> {
    let obs = project(state, perspective);
    encoder.encode_into(&obs.state, Some(perspective), feat_buf);
    for &v in feat_buf.iter() {
        x_w.write_all(&v.to_le_bytes()).map_err(|e| format!("write X.f32: {e}"))?;
    }
    y_w.write_all(&target.to_le_bytes()).map_err(|e| format!("write y.f32: {e}"))?;
    g_w.write_all(&game_idx.to_le_bytes()).map_err(|e| format!("write game_idx.u32: {e}"))?;
    m_w.write_all(&[is_mover]).map_err(|e| format!("write is_mover.u8: {e}"))?;
    p_w.write_all(&[perspective]).map_err(|e| format!("write perspective.u8: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{RandomStatePolicy, StatePolicy};

    /// Build a synthetic `teacher_corpus.rs`-format TSV shard by playing two
    /// real games with `RandomStatePolicy` and recording deterministic `lab`
    /// scores at every multi-action decision.
    fn make_synthetic_tsv(
        reg: &CardRegistry,
        decks: &[Vec<CardId>],
        path: &Path,
    ) -> Vec<(u64, usize, PlayerId, f32)> {
        let mut f = File::create(path).unwrap();
        writeln!(f, "cfg\tcorpus\tfield\tbase 9999\treps 0..2").unwrap();
        let mut recorded_labs = Vec::new();
        for rep in 0..2u64 {
            let seed = 90_000 + rep;
            let key = format!("field:0:{rep}");
            writeln!(f, "game\t{key}\t0\t1\t{seed}\t1\t2").unwrap();
            let mut p0 = RandomStatePolicy::new(seed ^ 1);
            let mut p1 = RandomStatePolicy::new(seed ^ 2);
            let (mut state, mut yld) = new_game(vec![decks[0].clone(), decks[1].clone()], reg, seed);
            let mut acts = Vec::new();
            let (ending, winner) = loop {
                match yld {
                    EngineYield::GameOver(GameResult::Win(w)) => break ("win", w.to_string()),
                    EngineYield::GameOver(_) => break ("draw", "-".to_string()),
                    EngineYield::PendingDecision { player, legal_actions, .. } => {
                        if legal_actions.is_empty() {
                            break ("stuck", "-".to_string());
                        }
                        if acts.len() >= 120 {
                            break ("cap", "-".to_string());
                        }
                        let a = if player == 0 {
                            p0.choose(&state, reg, player, &legal_actions)
                        } else {
                            p1.choose(&state, reg, player, &legal_actions)
                        };
                        let idx = legal_actions.iter().position(|x| *x == a).unwrap();
                        if legal_actions.len() > 1 {
                            let score = (((acts.len() % 11) as f32) - 5.0) / 5.0;
                            writeln!(
                                f,
                                "lab\t{key}\t{}\t{player}\t{}\t{}\t{idx}\t{score:.4}\t{idx}:{score:.4}",
                                acts.len(),
                                state.turn.turn_number,
                                legal_actions.len()
                            )
                            .unwrap();
                            recorded_labs.push((rep, acts.len(), player, score));
                        }
                        acts.push(idx);
                        let (s, y) = step(state, a, reg);
                        state = s;
                        yld = y;
                    }
                }
            };
            let list: Vec<String> = acts.iter().map(|i| i.to_string()).collect();
            writeln!(f, "end\t{key}\t{}\t{ending}\t{winner}\t0.01\t{}", acts.len(), list.join(",")).unwrap();
        }
        recorded_labs
    }

    #[test]
    fn export_corpus_replays_projects_samples_and_validates() {
        let reg = arcana_cards::build_catalog();
        let deck = arcana_cards::sample_deck(&reg, 7);
        let decks = vec![deck.clone(), deck];

        let tmp = std::env::temp_dir().join(format!("arcana_corpus_export_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tsv = tmp.join("shard0.tsv");
        let out = tmp.join("out");

        let labs = make_synthetic_tsv(&reg, &decks, &tsv);
        assert!(labs.len() >= 8, "need enough labeled states for stride=4 test");

        let stats = export_corpus_files(&[&tsv], &out, &decks, &reg, 4, true).expect("export succeeds");
        assert_eq!(stats.games, 2);
        assert_eq!(stats.total_labs, labs.len() as u64);
        assert_eq!(stats.rows, stats.sampled_labs * 2);

        // Verify binary file sizes match exact shapes.
        let x_bytes = std::fs::read(out.join("X.f32")).unwrap();
        let y_bytes = std::fs::read(out.join("y.f32")).unwrap();
        let g_bytes = std::fs::read(out.join("game_idx.u32")).unwrap();
        let m_bytes = std::fs::read(out.join("is_mover.u8")).unwrap();
        let p_bytes = std::fs::read(out.join("perspective.u8")).unwrap();
        assert_eq!(x_bytes.len(), stats.rows as usize * BASIC_E2_DIM_TWO_PLAYERS * 4);
        assert_eq!(y_bytes.len(), stats.rows as usize * 4);
        assert_eq!(g_bytes.len(), stats.rows as usize * 4);
        assert_eq!(m_bytes.len(), stats.rows as usize);
        assert_eq!(p_bytes.len(), stats.rows as usize);
        for pair in 0..(stats.sampled_labs as usize) {
            assert_eq!(p_bytes[2 * pair] + p_bytes[2 * pair + 1], 1);
        }

        // Every mover/opponent pair sums to 1.0 and alternates mover=1, opp=0.
        let ys: Vec<f32> = y_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        for pair in 0..(stats.sampled_labs as usize) {
            assert_eq!(m_bytes[2 * pair], 1);
            assert_eq!(m_bytes[2 * pair + 1], 0);
            assert!((ys[2 * pair] + ys[2 * pair + 1] - 1.0).abs() < 1e-6);
        }

        // Verify row 0 matches a fresh replay's projected encoding bit-for-bit.
        let first_decision = labs[0].1;
        let first_player = labs[0].2;
        let (mut s, mut yld) = new_game(decks.clone(), &reg, 90_000);
        let mut p0 = RandomStatePolicy::new(90_000 ^ 1);
        let mut p1 = RandomStatePolicy::new(90_000 ^ 2);
        for _ in 0..first_decision {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { panic!() };
            let a = if player == 0 {
                p0.choose(&s, &reg, player, &legal_actions)
            } else {
                p1.choose(&s, &reg, player, &legal_actions)
            };
            (s, yld) = step(s, a, &reg);
        }
        let expected_x = BasicE2Encoder::for_two_players().encode(&project(&s, first_player).state, Some(first_player));
        let got_x: Vec<f32> = x_bytes[..BASIC_E2_DIM_TWO_PLAYERS * 4]
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(got_x, expected_x, "exported feature vector must match projected encoding bit-for-bit");

        // Corrupt a lab row's player and confirm export refuses it.
        let bad_tsv = tmp.join("bad.tsv");
        let text = std::fs::read_to_string(&tsv).unwrap();
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        let first_lab = lines.iter().position(|l| l.starts_with("lab\t")).unwrap();
        let mut parts: Vec<&str> = lines[first_lab].split('\t').collect();
        let flipped = if parts[3] == "0" { "1" } else { "0" };
        parts[3] = flipped;
        lines[first_lab] = parts.join("\t");
        std::fs::write(&bad_tsv, lines.join("\n")).unwrap();
        assert!(export_corpus_files(&[&bad_tsv], tmp.join("bad_out"), &decks, &reg, 4, true).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// CLI-style runner for exporting real teacher-corpus TSV shards once R36
    /// is ruled.
    ///
    /// Env vars:
    /// - `EX_SET`: `field` or `capsule`
    /// - `EX_IN_DIR`: directory containing `.tsv` shards (sorted lexicographically)
    /// - `EX_OUT_DIR`: output directory for `X.f32`, `y.f32`, `game_idx.u32`, `is_mover.u8`, `games.tsv`
    /// - `EX_STRIDE`: lab stride per game (default `4`, A2.3's 1-in-4 sampling)
    /// - `KAGGLE_DECKS` + `CORPUS_MANIFEST` (for `field`) or `CAPSULE_DIR` (for `capsule`)
    #[test]
    #[ignore]
    fn export_teacher_corpus_features() {
        use crate::deck_corpus::{decks_from_dir, field_manifest_mismatch, playable_decks};

        let set = std::env::var("EX_SET").expect("set EX_SET to field or capsule");
        let in_dir = std::env::var("EX_IN_DIR").expect("set EX_IN_DIR");
        let out_dir = std::env::var("EX_OUT_DIR").expect("set EX_OUT_DIR");
        let stride: usize = std::env::var("EX_STRIDE")
            .ok().and_then(|s| s.parse().ok()).unwrap_or(4);

        let reg = arcana_cards::build_catalog();
        let decks: Vec<Vec<CardId>> = match set.as_str() {
            "field" => {
                let dir = std::env::var("KAGGLE_DECKS").expect("set KAGGLE_DECKS");
                let loaded = decks_from_dir(&Path::new(&dir).join("PI"), "PI", &reg).expect("read KAGGLE_DECKS");
                let playable = playable_decks(&loaded, 60, 60);
                let manifest = std::fs::read_to_string(std::env::var("CORPUS_MANIFEST").expect("set CORPUS_MANIFEST"))
                    .expect("read CORPUS_MANIFEST");
                if let Some(why) = field_manifest_mismatch(&playable, &manifest) {
                    panic!("decks do not match manifest: {why}");
                }
                playable.into_iter().map(|d| d.cards).collect()
            }
            "capsule" => {
                let dir = std::env::var("CAPSULE_DIR").expect("set CAPSULE_DIR");
                let playable: Vec<_> = decks_from_dir(&dir, "PI", &reg).expect("read CAPSULE_DIR")
                    .into_iter().filter(|d| d.is_playable(60, 60)).map(|d| d.to_deck()).collect();
                assert_eq!(playable.len(), 5, "expected 5 capsule decks");
                playable.into_iter().map(|d| d.cards).collect()
            }
            other => panic!("EX_SET {other}: expected field or capsule"),
        };

        let mut files: Vec<_> = std::fs::read_dir(&in_dir)
            .expect("read EX_IN_DIR")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no shard files found in {in_dir}");

        let stats = export_corpus_files(&files, &out_dir, &decks, &reg, stride, true)
            .expect("export failed");
        println!(
            "exported set={set} files={} games={} total_labs={} sampled_labs={} rows={} out={out_dir}",
            files.len(), stats.games, stats.total_labs, stats.sampled_labs, stats.rows
        );
    }
}
