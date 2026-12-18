//! The inspector's screen: the board, the decision with the teacher's scores,
//! and the value curve across the game.

use anyhow::Result;
use arcana_ai::information_set::project;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::render::{render_action, render_object_brief};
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
use super::timeline::{install_quiet_hook, Position, Timeline};
use super::DeckBook;

const MIN_SIZE: (u16, u16) = (80, 24);
/// Gap thresholds the `t` key steps through. The teacher's score is a mean of
/// a few rollouts, so most gaps are noise: over 504 field games (base 20000)
/// labeled at both budgets, the line PIMC 16/160 preferred by 0.1 or more beat
/// the move made at 32/320 in 53% of decisions, and by 0.4 or more in 69%.
const THRESHOLDS: [f32; 5] = [0.0, 0.05, 0.1, 0.2, 0.4];
const DEFAULT_THRESHOLD: usize = 4;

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
    scroll: u16,
    /// The list of disagreements, and its cursor, when open.
    list: Option<usize>,
    help: bool,
    message: Option<String>,
}

impl<'a> App<'a> {
    pub fn new(games: &'a [Game], first: usize, book: &'a DeckBook, reg: &'a CardRegistry) -> Result<Self> {
        let (names, decks) = book.seats(&games[first].decks)?;
        let timeline = Timeline::replay(&games[first], decks, reg);
        let mut app = App {
            games, book, reg, game: first, names, timeline, pos: 0, here: None, view: View::True,
            threshold: DEFAULT_THRESHOLD, scroll: 0, list: None, help: false, message: None,
        };
        app.go(0);
        Ok(app)
    }

    fn open(&mut self, game: usize) -> Result<()> {
        let (names, decks) = self.book.seats(&self.games[game].decks)?;
        self.timeline = Timeline::replay(&self.games[game], decks, self.reg);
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

    /// The game's disagreements at or over the threshold, in game order.
    fn gaps(&self) -> Vec<(usize, f32)> {
        let min = THRESHOLDS[self.threshold];
        self.games[self.game].labels.range(..self.timeline.len())
            .filter_map(|(&n, l)| match l.verdict() {
                Verdict::Gap(g) if g >= min => Some((n, g)),
                _ => None,
            }).collect()
    }

    /// The same, widest first.
    fn ranked(&self) -> Vec<(usize, f32)> {
        let mut v = self.gaps();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }

    /// Handle a key; `false` quits.
    fn key(&mut self, code: KeyCode) -> Result<bool> {
        self.message = None;
        if self.help {
            self.help = false;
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
            KeyCode::Char('t') => self.threshold = (self.threshold + 1) % THRESHOLDS.len(),
            KeyCode::Char('v') => self.view = if self.view == View::True { View::Mover } else { View::True },
            KeyCode::Char(']') if self.game + 1 < self.games.len() => self.open(self.game + 1)?,
            KeyCode::Char('[') if self.game > 0 => self.open(self.game - 1)?,
            KeyCode::Char(']') | KeyCode::Char('[') => self.message = Some("no more games that way".into()),
            KeyCode::Char('?') => self.help = true,
            _ => {}
        }
        Ok(true)
    }

    pub fn draw(&self, f: &mut Frame) {
        let area = f.area();
        if area.width < MIN_SIZE.0 || area.height < MIN_SIZE.1 {
            f.render_widget(Paragraph::new(format!(
                "The inspector needs {}x{}; this terminal is {}x{}. q quits.",
                MIN_SIZE.0, MIN_SIZE.1, area.width, area.height)).wrap(Wrap { trim: true }), area);
            return;
        }
        let curve = (area.height / 4).clamp(7, 12);
        let [head, main, chart, foot] = Layout::vertical([
            Constraint::Length(3), Constraint::Min(8), Constraint::Length(curve), Constraint::Length(1),
        ]).areas(area);
        self.draw_head(f, head);
        let [left, right] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(main);
        if self.help {
            f.render_widget(Paragraph::new(HELP).block(Block::bordered().title(" Keys ")), main);
        } else {
            match &self.here {
                None => f.render_widget(Paragraph::new("No position of this game could be verified.")
                    .block(Block::bordered()), main),
                Some(p) => {
                    self.draw_board(f, left, p);
                    if let Some(cur) = self.list { self.draw_list(f, right, cur) } else { self.draw_decision(f, right, p) }
                }
            }
        }
        self.draw_curve(f, chart);
        let foot_text = self.message.clone().unwrap_or_else(||
            "←/→ step  n/N next/prev gap  d gaps by size  t threshold  v view  [/] game  ? keys  q quit".into());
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
            Line::from(g.settings.as_str()).dim(),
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
        let verdict = match label.map(Label::verdict) {
            None if p.legal.len() == 1 => "forced move".into(),
            None | Some(Verdict::NoScores) => match label.and_then(|l| l.value) {
                Some(v) => format!("no candidate scores; the search valued its move {v:+.3}"),
                None => "no candidate scores recorded".into(),
            },
            Some(Verdict::Agree) => "the move made has the teacher's best score".into(),
            Some(Verdict::Gap(g)) => format!("the teacher scored another line {g:.3} higher"),
            Some(Verdict::Unscored) => "the teacher did not score the move made".to_string(),
        };
        let color = match label.map(Label::verdict) { Some(Verdict::Gap(_)) => Color::Yellow, _ => Color::Reset };
        let title = format!(" Decision {} of {}: P{} ", self.pos + 1, self.timeline.len(), p.player);
        let block = Block::bordered().title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [top, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
        f.render_widget(Paragraph::new(vec![
            Line::from(verdict).fg(color),
            Line::from("> made   * teacher's best   score is the mover's, -1 to 1").dim(),
        ]), top);
        let state = match self.view { View::True => p.state.clone(), View::Mover => project(&p.state, p.player).state };
        let rows: Vec<Line> = rows(label, p).into_iter().map(|r| {
            let text = match r.what {
                Candidate::Action(i) => render_action(&p.legal[i], &state, self.reg),
                Candidate::Play(n) => format!("a play of {n} actions (the corpus does not say which)"),
            };
            let score = r.score.map_or("      ".into(), |s| format!("{s:+.3}"));
            let mut style = Style::default();
            if r.score.is_none() && !r.made { style = style.add_modifier(Modifier::DIM); }
            if r.made { style = style.add_modifier(Modifier::BOLD); }
            if r.best { style = style.fg(Color::Green); }
            Line::styled(format!("{}{} {score}  {text}", if r.made { '>' } else { ' ' }, if r.best { '*' } else { ' ' }), style)
        }).collect();
        let max = (rows.len() as u16).saturating_sub(body.height);
        f.render_widget(Paragraph::new(rows).scroll((self.scroll.min(max), 0)), body);
    }

    fn draw_list(&self, f: &mut Frame, area: Rect, cur: usize) {
        let rows = self.ranked();
        let title = format!(" {} disagreements of {:.2} or more, widest first ", rows.len(), THRESHOLDS[self.threshold]);
        let labels = &self.games[self.game].labels;
        let lines: Vec<Line> = rows.iter().enumerate().map(|(i, (n, g))| {
            let l = &labels[n];
            let line = Line::from(format!("{} {g:.3}  decision {:>4}  turn {:>2}  P{}",
                if i == cur { '>' } else { ' ' }, n + 1, l.turn, l.player));
            if i == cur { line.reversed() } else { line }
        }).collect();
        let height = area.height.saturating_sub(2);
        let top = (cur as u16).saturating_sub(height.saturating_sub(1));
        f.render_widget(Paragraph::new(lines).scroll((top, 0)).block(Block::bordered().title(title)), area);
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
            format!(" Recorded value for P0, by decision; dots are gaps of {:.2} or more ", THRESHOLDS[self.threshold])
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

/// An object's name and P/T. The engine mints Clues, Treasures and the like
/// without a name, so those are called by their kind.
fn brief(state: &GameState, reg: &CardRegistry, id: ObjectId) -> String {
    match state.objects.get(id).and_then(|o| o.commodity) {
        Some(kind) => format!("{kind:?} token"),
        None => render_object_brief(state, reg, id),
    }
}

struct Row { what: Candidate, score: Option<f32>, made: bool, best: bool }

/// The scored candidates, best first, then every other legal action.
fn rows(label: Option<&Label>, p: &Position) -> Vec<Row> {
    let cands = label.map_or(&[][..], |l| &l.candidates);
    let best = cands.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
    let mut out: Vec<Row> = cands.iter()
        // A candidate past the list would be a malformed row, not an action.
        .filter(|(c, _)| !matches!(c, Candidate::Action(i) if *i >= p.legal.len()))
        .map(|&(what, s)| Row { what, score: Some(s), made: what == Candidate::Action(p.chosen), best: s >= best })
        .collect();
    out.sort_by(|a, b| b.score.unwrap_or(0.0).total_cmp(&a.score.unwrap_or(0.0)));
    let mut rest: Vec<Row> = (0..p.legal.len())
        .filter(|&i| !cands.iter().any(|c| c.0 == Candidate::Action(i)))
        .map(|i| Row { what: Candidate::Action(i), score: None, made: i == p.chosen, best: false }).collect();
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
t              change the threshold (0, 0.05, 0.1, 0.2, 0.4)
v              true state, or only what the mover can see
↑/↓ or k/j     scroll the actions
[ / ]          previous or next game
q              quit

A gap is not a proven mistake: scores are means of a few rollouts. Relabeled
at 32/320, 53% of 16/160's gaps of 0.1 or more still favored the same line,
and 69% of those of 0.4 or more.
Any key closes this.";

pub fn run(games: &[Game], first: usize, book: &DeckBook, reg: &CardRegistry) -> Result<()> {
    let mut terminal = ratatui::init();
    install_quiet_hook();
    let r = (|| -> Result<()> {
        let mut app = App::new(games, first, book, reg)?;
        loop {
            terminal.draw(|f| app.draw(f))?;
            // Any event redraws, a resize included.
            if let Event::Key(k) = event::read()? {
                if k.kind != KeyEventKind::Press { continue; }
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) { return Ok(()); }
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
        let mut app = App::new(&games, 0, &book, &reg).unwrap();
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
        let mut app = App::new(&games, 0, &book, &reg).unwrap();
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
    }

    #[test]
    fn a_diverged_game_says_so_and_stops_before_the_mismatch() {
        let reg = arcana_cards::build_catalog();
        let mut g = labeled_game(&reg, 5);
        let at = *g.labels.keys().nth(20).unwrap();
        g.labels.get_mut(&at).unwrap().legal_len += 1;
        let games = [g];
        let book = DeckBook { field: Decks(Vec::new()), capsule: Decks(Vec::new()) };
        let mut app = App::new(&games, 0, &book, &reg).unwrap();
        assert!(screen(&app, 200, 40).contains(&format!("REPLAY DIVERGES at decision {at}")));
        app.key(KeyCode::End).unwrap();
        assert_eq!(app.pos, at - 1);
    }
}
