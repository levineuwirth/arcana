// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The inspector's screen: the board, the decision with the teacher's scores,
//! and the value curve across the game.

use anyhow::Result;
use arcana_ai::information_set::project;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::types::PlayerId;
use arcana_core::zones::Zone;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph, Wrap};
use ratatui::Frame;

use super::corpus::{Candidate, Game, Label, Verdict};
use arcana_ai::review::taps_attackers;
use super::decisions::{brief, describe};
use super::rank::{collect, Choice};
use super::timeline::{install_quiet_hook, Position, Timeline};
use super::DeckBook;

const MIN_SIZE: (u16, u16) = (80, 24);
/// Gap thresholds the `t` key steps through. The teacher's score is a mean of
/// a few rollouts, so most gaps are noise: over 504 field games (base 20000)
/// labeled at both budgets, the line PIMC 16/160 preferred by 0.1 or more beat
/// the move made at 32/320 in 54% of decisions, and by 0.4 or more in 68%.
const THRESHOLDS: [f32; 5] = [0.0, 0.05, 0.1, 0.2, 0.4];
const DEFAULT_THRESHOLD: usize = 4;
/// With a second labeling, 0.1 at both budgets: about 3 decisions a game in
/// the same 504, against 11 at the first alone.
const BOTH_THRESHOLD: usize = 2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    /// Everything, both hands included.
    True,
    /// What the player to move can see.
    Mover,
}

pub struct App<'a> {
    games: &'a [Game],
    book: &'a DeckBook,
    reg: &'a CardRegistry,
    game: usize,
    names: [String; 2],
    timeline: Timeline,
    pos: usize,
    /// The position at `pos`; `None` when the replay matched nothing.
    here: Option<Position>,
    view: View,
    threshold: usize,
    /// Count a gap only when both labelings have it.
    both: bool,
    scroll: u16,
    /// The list of disagreements, and its cursor, when open.
    list: Option<usize>,
    /// Every game's disagreements at both budgets, widest first, once asked
    /// for, and that list's cursor when it is open.
    ranked_all: Option<Vec<Choice>>,
    all: Option<usize>,
    /// Where that list was left.
    last_all: usize,
    jobs: usize,
    help: bool,
    message: Option<String>,
}

impl<'a> App<'a> {
    pub fn new(games: &'a [Game], first: usize, book: &'a DeckBook, reg: &'a CardRegistry, jobs: usize) -> Result<Self> {
        let (names, decks) = book.seats(&games[first].decks)?;
        let timeline = Timeline::replay(&games[first], decks, reg, true);
        let mut app = App {
            games, book, reg, game: first, names, timeline, pos: 0, here: None, view: View::True,
            threshold: if games.iter().any(|g| g.second.is_some()) { BOTH_THRESHOLD } else { DEFAULT_THRESHOLD },
            both: true, scroll: 0, list: None, ranked_all: None, all: None, last_all: 0, jobs, help: false, message: None,
        };
        app.go(0);
        Ok(app)
    }

    fn open(&mut self, game: usize) -> Result<()> {
        let (names, decks) = self.book.seats(&self.games[game].decks)?;
        self.timeline = Timeline::replay(&self.games[game], decks, self.reg, true);
        (self.game, self.names, self.list) = (game, names, None);
        self.go(0);
        Ok(())
    }

    fn go(&mut self, n: usize) {
        self.pos = n.min(self.timeline.len().saturating_sub(1));
        self.here = (self.timeline.len() > 0).then(|| self.timeline.at(self.pos, self.reg));
        self.scroll = 0;
    }

    fn label(&self) -> Option<&Label> {
        self.games[self.game].labels.get(&self.pos)
    }

    /// Whether gaps here must hold at both budgets.
    fn needs_both(&self) -> bool {
        self.both && self.games[self.game].second.is_some()
    }

    fn gap_kind(&self) -> String {
        let g = &self.games[self.game];
        let at = if self.needs_both() { " at both budgets" } else if g.second.is_some() { " at the first budget" } else { "" };
        format!("gaps of {:.2} or more{at}", THRESHOLDS[self.threshold])
    }

    /// The game's disagreements at or over the threshold, in game order. When
    /// both budgets must have one, its size is the smaller of the two.
    fn gaps(&self) -> Vec<(usize, f32)> {
        let min = THRESHOLDS[self.threshold];
        self.games[self.game].labels.range(..self.timeline.len())
            // A play's later steps were settled when it was chosen.
            .filter(|(n, _)| !self.timeline.decisions.get(n).is_some_and(|d| d.continues))
            .filter_map(|(&n, l)| match l.verdict(self.timeline.made(n, l)) {
                Verdict::Gap(g) if self.needs_both() => l.second_gap(self.timeline.made(n, l)).map(|s| (n, g.min(s))),
                Verdict::Gap(g) => Some((n, g)),
                _ => None,
            }).filter(|&(_, g)| g >= min).collect()
    }

    /// The same, widest first.
    fn ranked(&self) -> Vec<(usize, f32)> {
        let mut v = self.gaps();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }

    /// Does the next press of `D` have every game to rank first?
    fn must_rank(&self, code: KeyCode) -> bool {
        code == KeyCode::Char('D') && self.ranked_all.is_none() && self.games.iter().any(|g| g.second.is_some())
    }

    /// Open the list over every game, ranking them the first time.
    fn open_all(&mut self) -> Result<()> {
        if !self.games.iter().any(|g| g.second.is_some()) {
            self.message = Some("ranking every game needs --second: at one budget most gaps are noise".into());
            return Ok(());
        }
        if self.ranked_all.is_none() {
            self.ranked_all = Some(collect(self.games, self.book, self.reg, self.jobs)?.widest());
        }
        (self.list, self.all) = (None, Some(self.last_all));
        Ok(())
    }

    /// Handle a key; `false` quits.
    fn key(&mut self, code: KeyCode) -> Result<bool> {
        self.message = None;
        if self.help {
            self.help = false;
            return Ok(true);
        }
        if let Some(cur) = self.all {
            let rows = self.ranked_all.as_deref().unwrap_or_default();
            let last = rows.len().saturating_sub(1);
            match code {
                KeyCode::Up | KeyCode::Char('k') => self.all = Some(cur.saturating_sub(1)),
                KeyCode::Down | KeyCode::Char('j') => self.all = Some((cur + 1).min(last)),
                KeyCode::PageUp => self.all = Some(cur.saturating_sub(10)),
                KeyCode::PageDown => self.all = Some((cur + 10).min(last)),
                KeyCode::Enter => {
                    let to = rows.get(cur).map(|c| (c.game, c.decision));
                    self.last_all = cur;
                    self.all = None;
                    if let Some((g, n)) = to {
                        if g != self.game { self.open(g)?; }
                        self.go(n);
                    }
                }
                KeyCode::Char('q') | KeyCode::Char('D') | KeyCode::Esc => {
                    self.last_all = cur;
                    self.all = None;
                }
                _ => {}
            }
            return Ok(true);
        }
        if let Some(cur) = self.list {
            let rows = self.ranked();
            match code {
                KeyCode::Up | KeyCode::Char('k') => self.list = Some(cur.saturating_sub(1)),
                KeyCode::Down | KeyCode::Char('j') => self.list = Some((cur + 1).min(rows.len().saturating_sub(1))),
                KeyCode::Enter => {
                    self.list = None;
                    if let Some(r) = rows.get(cur) { self.go(r.0); }
                }
                KeyCode::Char('t') => {
                    self.threshold = (self.threshold + 1) % THRESHOLDS.len();
                    self.list = Some(0);
                }
                KeyCode::Char('b') => {
                    self.toggle_both();
                    self.list = Some(0);
                }
                KeyCode::Char('q') | KeyCode::Char('d') | KeyCode::Esc => self.list = None,
                _ => {}
            }
            return Ok(true);
        }
        match code {
            KeyCode::Char('q') => return Ok(false),
            KeyCode::Right | KeyCode::Char('l') => self.go(self.pos + 1),
            KeyCode::Left | KeyCode::Char('h') => self.go(self.pos.saturating_sub(1)),
            KeyCode::PageDown => self.go(self.pos + 10),
            KeyCode::PageUp => self.go(self.pos.saturating_sub(10)),
            KeyCode::Home => self.go(0),
            KeyCode::End => self.go(usize::MAX),
            KeyCode::Down | KeyCode::Char('j') => self.scroll = self.scroll.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Char('n') => match self.gaps().into_iter().find(|g| g.0 > self.pos) {
                Some(g) => self.go(g.0),
                None => self.message = Some("no later disagreement over the threshold".into()),
            },
            KeyCode::Char('N') | KeyCode::Char('p') => match self.gaps().into_iter().rev().find(|g| g.0 < self.pos) {
                Some(g) => self.go(g.0),
                None => self.message = Some("no earlier disagreement over the threshold".into()),
            },
            KeyCode::Char('d') => self.list = Some(0),
            KeyCode::Char('D') => self.open_all()?,
            KeyCode::Char('t') => self.threshold = (self.threshold + 1) % THRESHOLDS.len(),
            KeyCode::Char('b') => self.toggle_both(),
            KeyCode::Char('v') => self.view = if self.view == View::True { View::Mover } else { View::True },
            KeyCode::Char(']') if self.game + 1 < self.games.len() => self.open(self.game + 1)?,
            KeyCode::Char('[') if self.game > 0 => self.open(self.game - 1)?,
            KeyCode::Char(']') | KeyCode::Char('[') => self.message = Some("no more games that way".into()),
            KeyCode::Char('?') => self.help = true,
            _ => {}
        }
        Ok(true)
    }

    fn toggle_both(&mut self) {
        if self.games[self.game].second.is_some() {
            self.both = !self.both;
        }
        self.message = Some(match self.games[self.game].second {
            Some(_) => format!("counting {}", self.gap_kind()),
            None => "this game has one labeling; --second adds another".into(),
        });
    }

    pub fn draw(&self, f: &mut Frame) {
        let area = f.area();
        if area.width < MIN_SIZE.0 || area.height < MIN_SIZE.1 {
            f.render_widget(Paragraph::new(format!(
                "The inspector needs {}x{}; this terminal is {}x{}. q quits.",
                MIN_SIZE.0, MIN_SIZE.1, area.width, area.height)).wrap(Wrap { trim: true }), area);
            return;
        }
        if self.help {
            f.render_widget(Paragraph::new(HELP).block(Block::bordered().title(" Keys ")), area);
            return;
        }
        let curve = (area.height / 4).clamp(7, 12);
        let [head, main, chart, foot] = Layout::vertical([
            Constraint::Length(3), Constraint::Min(8), Constraint::Length(curve), Constraint::Length(1),
        ]).areas(area);
        self.draw_head(f, head);
        let [left, right] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(main);
        match &self.here {
            None => f.render_widget(Paragraph::new("No position of this game could be verified.")
                .block(Block::bordered()), main),
            Some(p) => {
                self.draw_board(f, left, p);
                if let Some(cur) = self.all { self.draw_all(f, right, cur) }
                else if let Some(cur) = self.list { self.draw_list(f, right, cur) } else { self.draw_decision(f, right, p) }
            }
        }
        self.draw_curve(f, chart);
        let foot_text = self.message.clone().unwrap_or_else(||
            "←/→ step  n/N next/prev gap  d/D gaps by size, here/all games  t threshold  b both/first  v view  [/] game  ? keys  q quit".into());
        f.render_widget(Paragraph::new(foot_text).dim(), foot);
    }

    fn draw_head(&self, f: &mut Frame, area: Rect) {
        let g = &self.games[self.game];
        let status = match &self.timeline.divergence {
            None => Span::raw("replay matches the record").green(),
            Some(d) => Span::raw(format!("REPLAY DIVERGES at decision {}: {}; showing the {} before it",
                d.decision, d.why, self.timeline.len())).red().bold(),
        };
        let lines = vec![
            Line::from(vec![
                Span::raw(format!("{}  ", g.key)).bold(),
                Span::raw(format!("game {}/{}  P0 {}  vs  P1 {}", self.game + 1, self.games.len(), self.names[0], self.names[1])),
            ]),
            Line::from(match &g.second {
                Some(b) => format!("second labels pimc {b}  |  {}", g.settings),
                None => g.settings.clone(),
            }).dim(),
            Line::from(vec![Span::raw(format!("{:?}  ", g.ending)), status]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    fn draw_board(&self, f: &mut Frame, area: Rect, p: &Position) {
        let projected;
        let (state, title) = match self.view {
            View::True => (&p.state, " True state: both hands shown ".to_string()),
            View::Mover => {
                projected = project(&p.state, p.player).state;
                (&projected, format!(" What P{} can see ", p.player))
            }
        };
        let mut lines = vec![Line::from(format!("Turn {}  {:?}/{:?}  active P{}",
            state.turn.turn_number, state.turn.phase, state.turn.step, state.active_player()))];
        for seat in [1 - p.player, p.player] {
            lines.push(Line::default());
            lines.extend(self.seat_lines(state, seat, p.player));
        }
        if !state.stack.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from("Stack, top first").bold());
            for e in state.stack.iter().rev() {
                let what = if e.card_id().is_some() { "" } else { "ability of " };
                lines.push(Line::from(format!("  P{} {what}{}", e.controller, brief(state, self.reg, e.source))));
            }
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(Block::bordered().title(title)), area);
    }

    fn seat_lines(&self, state: &GameState, seat: PlayerId, mover: PlayerId) -> Vec<Line<'static>> {
        let ps = state.player(seat);
        let count = |z| state.objects.objects_in_zone(z).count();
        let poison = if ps.poison_counters > 0 { format!("  poison {}", ps.poison_counters) } else { String::new() };
        let mut out = vec![Line::from(format!("P{seat}{}  life {}  library {}  graveyard {}{poison}",
            if seat == mover { " to move" } else { "" }, ps.life,
            count(Zone::Library(seat)), count(Zone::Graveyard(seat)))).bold()];
        let hand = count(Zone::Hand(seat));
        if self.view == View::Mover && seat != mover {
            out.push(Line::from(format!("  hand: {hand} cards")));
        } else {
            let names = state.objects.objects_in_zone(Zone::Hand(seat)).map(|o| brief(state, self.reg, o.id));
            out.push(Line::from(format!("  hand ({hand}): {}", grouped(names))));
        }
        let (mut lands, mut others) = (Vec::new(), Vec::new());
        for o in state.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.controller == seat) {
            let mut s = brief(state, self.reg, o.id);
            if o.is_tapped() { s.push_str(" (T)"); }
            if o.characteristics.types.is_land() && !o.characteristics.types.is_creature() { lands.push(s) } else { others.push(s) }
        }
        out.push(Line::from(format!("  lands: {}", grouped(lands.into_iter()))));
        out.push(Line::from(format!("  board: {}", grouped(others.into_iter()))));
        out
    }

    fn draw_decision(&self, f: &mut Frame, area: Rect, p: &Position) {
        let label = self.label();
        let decision = self.timeline.decisions.get(&self.pos);
        let made = label.and_then(|l| self.timeline.made(self.pos, l));
        let judged = label.map(|l| l.verdict(made));
        let g = &self.games[self.game];
        let verdict = match judged {
            Some(_) if decision.is_some_and(|d| d.continues) => "a later step of the play already chosen".into(),
            None if p.legal.len() == 1 => "forced move".into(),
            None | Some(Verdict::NoScores) => match label.and_then(|l| l.value) {
                Some(v) => format!("no candidate scores; the search valued its move {v:+.3}"),
                None => "no candidate scores recorded".into(),
            },
            Some(Verdict::Agree) => "the move made has the teacher's best score".into(),
            Some(Verdict::Gap(d)) => match label.and_then(|l| l.second_gap(made)) {
                Some(s) => format!("gap {d:+.3}, then {s:+.3} relabeled"),
                None => format!("the teacher scored another line {d:.3} higher"),
            },
            Some(Verdict::Unscored) => "the teacher did not score the move made".to_string(),
        };
        let color = match judged { Some(Verdict::Gap(_)) => Color::Yellow, _ => Color::Reset };
        let title = format!(" Decision {} of {}: P{} ", self.pos + 1, self.timeline.len(), p.player);
        let block = Block::bordered().title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [top, body] = Layout::vertical([Constraint::Length(if g.second.is_some() { 3 } else { 2 }), Constraint::Min(1)]).areas(inner);
        f.render_widget(Paragraph::new(vec![
            Line::from(verdict).fg(color),
            if taps_attackers(&p.state, p.player, &p.legal, self.reg) && judged.is_some_and(|v| v != Verdict::NoScores) {
                Line::from("rollouts tap attackers for mana here: passing is overrated").yellow()
            } else {
                Line::from("> made   * best of its column   scores are the mover's, -1 to 1").dim()
            },
            match (&g.second, g.budget()) {
                (Some(b), Some(a)) => Line::from(format!("  {:<8} {:<8}", short(a), short(b))).dim(),
                _ => Line::default(),
            },
        ]), top);
        let state = match self.view { View::True => p.state.clone(), View::Mover => project(&p.state, p.player).state };
        let rows: Vec<Line> = rows(label, made, p).into_iter().map(|r| {
            let text = match r.what {
                Candidate::Action(i) => describe(&p.legal[i..=i], &state, self.reg),
                Candidate::Play(n) => match decision.and_then(|d| d.plans.get(r.place)) {
                    Some(plan) => describe(plan, &state, self.reg),
                    None => format!("a play of {n} actions (the corpus does not say which)"),
                },
            };
            let cell = |s: Option<f32>, best: bool| match s {
                Some(s) => format!("{s:+.3}{} ", if best { '*' } else { ' ' }),
                None => " ".repeat(8),
            };
            let mut scores = cell(r.score, r.best);
            if g.second.is_some() { scores += &format!(" {}", cell(r.second, r.second_best)); }
            let mut style = Style::default();
            if r.score.is_none() && !r.made { style = style.add_modifier(Modifier::DIM); }
            if r.made { style = style.add_modifier(Modifier::BOLD); }
            if r.best { style = style.fg(Color::Green); }
            Line::styled(format!("{} {scores} {text}", if r.made { '>' } else { ' ' }), style)
        }).collect();
        let max = (rows.len() as u16).saturating_sub(body.height);
        f.render_widget(Paragraph::new(rows).scroll((self.scroll.min(max), 0)), body);
    }

    fn draw_list(&self, f: &mut Frame, area: Rect, cur: usize) {
        let rows = self.ranked();
        let title = format!(" {} {}, widest first ", rows.len(), self.gap_kind());
        let labels = &self.games[self.game].labels;
        let lines: Vec<Line> = rows.iter().enumerate().map(|(i, (n, g))| {
            let l = &labels[n];
            let sizes = match (l.verdict(self.timeline.made(*n, l)), l.second_gap(self.timeline.made(*n, l))) {
                (Verdict::Gap(a), Some(b)) => format!("{a:.3} {b:+.3}"),
                _ => format!("{g:.3}"),
            };
            let line = Line::from(format!("{} {sizes}  decision {:>4}  turn {:>2}  P{}",
                if i == cur { '>' } else { ' ' }, n + 1, l.turn, l.player));
            if i == cur { line.reversed() } else { line }
        }).collect();
        let height = area.height.saturating_sub(2);
        let top = (cur as u16).saturating_sub(height.saturating_sub(1));
        f.render_widget(Paragraph::new(lines).scroll((top, 0)).block(Block::bordered().title(title)), area);
    }

    fn draw_all(&self, f: &mut Frame, area: Rect, cur: usize) {
        let rows = self.ranked_all.as_deref().unwrap_or_default();
        let block = Block::bordered().title(format!(" {} of {}, all games, widest first ", (cur + 1).min(rows.len()), rows.len()));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [list, words] = Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).areas(inner);
        // Only the rows on screen: the list runs to tens of thousands.
        let top = (cur + 1).saturating_sub(list.height as usize);
        let lines: Vec<Line> = rows.iter().enumerate().skip(top).take(list.height as usize).map(|(i, c)| {
            let o = c.other.as_ref().expect("ranked by its gap");
            let line = Line::from(format!("{} {:.3} {:+.3}  {:<14} {:>4}  {} -> {}", if i == cur { '>' } else { ' ' },
                o.first, o.second, self.games[c.game].key, c.decision + 1, c.made.0.words(), o.kind.words()));
            if i == cur { line.reversed() } else { line }
        }).collect();
        f.render_widget(Paragraph::new(lines), list);
        if let Some(w) = rows.get(cur).and_then(|c| c.other.as_ref()?.words.as_ref()) {
            f.render_widget(Paragraph::new(vec![
                Line::from(format!("made      {}", w[0])),
                Line::from(format!("preferred {}", w[1])),
            ]).wrap(Wrap { trim: false }).dim(), words);
        }
    }

    fn draw_curve(&self, f: &mut Frame, area: Rect) {
        let g = &self.games[self.game];
        // Labels alternate movers; P0's side of each keeps the curve one quantity.
        let p0 = |l: &Label| l.value.map(|v| if l.player == 0 { v } else { -v } as f64);
        let shown = || g.labels.range(..self.timeline.len());
        let curve: Vec<(f64, f64)> = shown().filter_map(|(&n, l)| Some((n as f64 + 1.0, p0(l)?))).collect();
        let gaps: Vec<(f64, f64)> = self.gaps().iter()
            .filter_map(|(n, _)| Some((*n as f64 + 1.0, p0(&g.labels[n])?))).collect();
        let x = self.pos as f64 + 1.0;
        let cursor = [(x, -1.0), (x, 1.0)];
        let end = self.timeline.len().max(2) as f64;
        let title = if curve.is_empty() { " No values recorded for this game ".to_string() } else {
            format!(" Recorded value for P0, by decision; dots are {} ", self.gap_kind())
        };
        let sets = vec![
            Dataset::default().marker(Marker::Braille).graph_type(GraphType::Line).style(Style::new().dark_gray()).data(&cursor),
            Dataset::default().marker(Marker::Braille).graph_type(GraphType::Line).style(Style::new().cyan()).data(&curve),
            Dataset::default().marker(Marker::Dot).graph_type(GraphType::Scatter).style(Style::new().yellow()).data(&gaps),
        ];
        f.render_widget(Chart::new(sets)
            .block(Block::bordered().title(title))
            .x_axis(Axis::default().bounds([1.0, end]).labels(["1".to_string(), format!("{end}")]))
            .y_axis(Axis::default().bounds([-1.0, 1.0]).labels(["-1", "0", "+1"])), area);
    }
}

/// A budget's rollouts and cap, without the candidate limit: "16/160".
fn short(budget: &str) -> &str {
    budget.rsplit_once('/').map_or(budget, |b| b.0)
}

struct Row { what: Candidate, /** Its place among the candidates. */ place: usize, score: Option<f32>, second: Option<f32>, made: bool, best: bool, second_best: bool }

/// The scored candidates, best first, then every other legal action.
fn rows(label: Option<&Label>, made: Option<usize>, p: &Position) -> Vec<Row> {
    let cands = label.map_or(&[][..], |l| &l.candidates);
    let best = cands.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
    let second = label.and_then(|l| l.second.as_ref());
    let second_max = second.into_iter().flatten().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut out: Vec<Row> = cands.iter().enumerate()
        // A candidate past the list would be a malformed row, not an action.
        .filter(|(_, (c, _))| !matches!(c, Candidate::Action(i) if *i >= p.legal.len()))
        .map(|(k, &(what, s))| {
            let second = second.map(|v| v[k]);
            Row { what, place: k, score: Some(s), second, made: made == Some(k), best: s >= best,
                second_best: second.is_some_and(|s| s >= second_max) }
        })
        .collect();
    out.sort_by(|a, b| b.score.unwrap_or(0.0).total_cmp(&a.score.unwrap_or(0.0)));
    let mut rest: Vec<Row> = (0..p.legal.len())
        .filter(|&i| !cands.iter().any(|c| c.0 == Candidate::Action(i)))
        .map(|i| Row { what: Candidate::Action(i), place: usize::MAX, score: None, second: None, made: made.is_none() && i == p.chosen, best: false, second_best: false }).collect();
    rest.sort_by_key(|r| !r.made);
    out.extend(rest);
    out
}

/// "Island x3, Opt", in first-seen order.
fn grouped(names: impl Iterator<Item = String>) -> String {
    let mut seen: Vec<(String, usize)> = Vec::new();
    for n in names {
        match seen.iter_mut().find(|s| s.0 == n) {
            Some(s) => s.1 += 1,
            None => seen.push((n, 1)),
        }
    }
    if seen.is_empty() { return "none".into(); }
    seen.into_iter().map(|(n, k)| if k > 1 { format!("{n} x{k}") } else { n }).collect::<Vec<_>>().join(", ")
}

const HELP: &str = "\
←/→ or h/l     one decision back or on
PgUp/PgDn      ten decisions
Home/End       first or last decision
n / N          next or previous disagreement over the threshold
d              this game's disagreements, widest first; Enter jumps
D              with --second: the same over every game loaded
t              change the threshold (0, 0.05, 0.1, 0.2, 0.4)
b              with --second: gaps at both budgets, or at the first alone
v              true state, or only what the mover can see
↑/↓ or k/j     scroll the actions
[ / ]          previous or next game
q              quit

A gap is not a proven mistake: scores are means of a few rollouts. Relabeled
at 32/320, 54% of 16/160's gaps of 0.1 or more still favored the same line,
and 68% of those of 0.4 or more. --second loads such a relabeling, and gaps
then count only when both budgets have them.
Any key closes this.";

pub fn run(games: &[Game], first: usize, book: &DeckBook, reg: &CardRegistry, jobs: usize) -> Result<()> {
    let mut terminal = ratatui::init();
    install_quiet_hook();
    let r = (|| -> Result<()> {
        let mut app = App::new(games, first, book, reg, jobs)?;
        loop {
            terminal.draw(|f| app.draw(f))?;
            // Any event redraws, a resize included.
            if let Event::Key(k) = event::read()? {
                if k.kind != KeyEventKind::Press { continue; }
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) { return Ok(()); }
                if app.must_rank(k.code) {
                    app.message = Some(format!("ranking {} games...", games.len()));
                    terminal.draw(|f| app.draw(f))?;
                }
                if !app.key(k.code)? { return Ok(()); }
            }
        }
    })();
    ratatui::restore();
    r
}

#[cfg(test)]
mod tests {
    use super::super::{Decks, DeckBook};
    use super::super::timeline::tests::labeled_game;
    use super::*;
    use arcana_core::render::render_object_brief;
    use ratatui::{backend::TestBackend, Terminal};

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| app.draw(f)).unwrap();
        let b = t.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n").collect()
    }

    #[test]
    fn the_movers_view_hides_the_other_hand_and_the_true_view_shows_it() {
        let reg = arcana_cards::build_catalog();
        let games = [labeled_game(&reg, 5)];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg, 1).unwrap();
        let mover = app.here.as_ref().unwrap().player;
        let state = app.here.as_ref().unwrap().state.clone();
        let hand = |p| state.objects.objects_in_zone(Zone::Hand(p))
            .map(|o| render_object_brief(&state, &reg, o.id)).collect::<Vec<_>>();
        // A name in the other hand and not in the mover's, short enough not to wrap.
        let secret = hand(1 - mover).into_iter().find(|n| !hand(mover).contains(n)).expect("the hands differ");
        assert!(screen(&app, 400, 50).contains(&secret), "the true view shows {secret}");
        app.key(KeyCode::Char('v')).unwrap();
        let s = screen(&app, 400, 50);
        assert!(!s.contains(&secret), "the mover's view leaks {secret}");
        assert!(s.contains("hand: 7 cards") && s.contains(&hand(mover)[0]));
    }

    #[test]
    fn gap_keys_visit_exactly_the_gaps_and_every_decision_draws() {
        let reg = arcana_cards::build_catalog();
        let games = [labeled_game(&reg, 5)];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg, 1).unwrap();
        app.threshold = 0;
        let want: Vec<usize> = app.gaps().iter().map(|g| g.0).collect();
        assert!(want.len() >= 2, "the fixture has gaps: {want:?}");
        let mut seen: Vec<usize> = want.iter().copied().filter(|&n| n == 0).collect();
        loop {
            app.key(KeyCode::Char('n')).unwrap();
            if app.message.is_some() { break; }
            seen.push(app.pos);
        }
        assert_eq!(seen, want);
        // The widest is first in the list, and Enter goes there.
        let widest = app.ranked()[0];
        assert!(app.gaps().iter().all(|g| g.1 <= widest.1));
        app.key(KeyCode::Char('d')).unwrap();
        app.key(KeyCode::Enter).unwrap();
        assert_eq!(app.pos, widest.0);
        for n in 0..app.timeline.len() {
            app.go(n);
            for v in [View::True, View::Mover] { app.view = v; screen(&app, 100, 30); }
        }
        assert!(screen(&app, 60, 10).contains("needs 80x24"));
        app.help = true;
        assert!(screen(&app, 80, 24).contains("Any key closes this"), "the help fits the smallest screen");
    }

    #[test]
    fn with_a_second_labeling_only_gaps_both_have_are_visited() {
        let reg = arcana_cards::build_catalog();
        let mut g = labeled_game(&reg, 5);
        g.settings = "pimc 16/160/10".into();
        g.second = Some("32/320/10".into());
        // Gaps of 0.2 at the first; the second keeps every other one, at 0.15.
        let wide: Vec<usize> = g.labels.iter().filter(|(_, l)| l.verdict(l.made_in_file()) == Verdict::Gap(0.2)).map(|l| *l.0).collect();
        assert!(wide.len() >= 4);
        for l in g.labels.values_mut() { l.second = Some(vec![0.0, -0.3]); }
        let kept: Vec<usize> = wide.iter().copied().step_by(2).collect();
        for n in &kept { g.labels.get_mut(n).unwrap().second = Some(vec![0.0, 0.15]); }
        let games = [g];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg, 1).unwrap();
        assert_eq!(app.gaps(), kept.iter().map(|&n| (n, 0.15)).collect::<Vec<_>>());
        app.go(kept[0]);
        let s = screen(&app, 200, 40);
        assert!(s.contains("16/160") && s.contains("32/320") && s.contains("+0.200*  +0.150*"), "{s}");
        assert!(s.contains("gap +0.200, then +0.150 relabeled"), "{s}");
        app.go(wide[1]);
        assert!(screen(&app, 200, 40).contains("then -0.300 relabeled"));
        // The first alone has them all, at 0.1 and up.
        app.key(KeyCode::Char('b')).unwrap();
        assert!(wide.iter().all(|n| app.gaps().contains(&(*n, 0.2))));
    }

    #[test]
    fn a_diverged_game_says_so_and_stops_before_the_mismatch() {
        let reg = arcana_cards::build_catalog();
        let mut g = labeled_game(&reg, 5);
        let at = *g.labels.keys().nth(20).unwrap();
        g.labels.get_mut(&at).unwrap().legal_len += 1;
        let games = [g];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg, 1).unwrap();
        assert!(screen(&app, 200, 40).contains(&format!("REPLAY DIVERGES at decision {at}")));
        app.key(KeyCode::End).unwrap();
        assert_eq!(app.pos, at - 1);
    }

    #[test]
    fn the_list_over_every_game_opens_the_one_chosen() {
        let reg = arcana_cards::build_catalog();
        // The same game twice, the first without gaps: every row is the other's.
        let mut labeled = super::super::rank::tests::pimc_game(&reg);
        for (n, l) in labeled.labels.iter_mut() {
            // Its own gaps are tiny; make one of each choice the file names.
            let Some(made) = l.made_in_file() else { continue };
            let (other, gap) = ((made + 1) % l.candidates.len(), 0.1 + (n % 7) as f32 / 10.0);
            for c in &mut l.candidates { c.1 = 0.0; }
            l.candidates[other].1 = gap;
            l.second = Some(l.candidates.iter().map(|c| c.1).collect());
        }
        let mut quiet = labeled.clone();
        for l in quiet.labels.values_mut() { l.second = Some(vec![0.0; l.candidates.len()]); }
        let games = [quiet, labeled];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg, 1).unwrap();
        assert!(app.must_rank(KeyCode::Char('D')));
        app.key(KeyCode::Char('D')).unwrap();
        let rows = app.ranked_all.as_ref().unwrap();
        let seen: Vec<_> = rows.iter().map(|c| (c.game, c.decision, c.both(), c.taps)).collect();
        assert!(rows.len() >= 2 && rows.iter().all(|c| c.game == 1 && !c.taps), "{seen:?}");
        assert!(rows.windows(2).all(|w| w[0].both() >= w[1].both()));
        let want = rows[1].decision;
        assert!(screen(&app, 160, 40).contains("preferred "));
        app.key(KeyCode::Down).unwrap();
        app.key(KeyCode::Enter).unwrap();
        assert_eq!((app.game, app.pos), (1, want));
        // Reopening keeps the place, and ranks nothing again.
        assert!(!app.must_rank(KeyCode::Char('D')));
        app.key(KeyCode::Char('D')).unwrap();
        assert_eq!(app.all, Some(1));
    }
}
