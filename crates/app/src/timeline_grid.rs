//! The timeline's grid: one line per group or category, one square per day,
//! week or month, shaded by how much news it has.

use std::collections::HashSet;

use iced::alignment::Vertical;
use iced::mouse;
use iced::widget::canvas::{self, Cache, Frame, Geometry, Path, Stroke, Text};
use iced::widget::text::Alignment;
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, window};
use juttusihti_core::timeline::{GridEvent, GridRow, TimelineGrid, TimelineRow};
use juttusihti_core::timeline_period::{Period, PeriodKind};

use crate::feeds_menu::shorten;
use crate::style::{SIZE_SMALL, SPACE, data_colors, tokens};
use crate::timeline_view::Msg;

const NAME_WIDTH: f32 = 170.0;
/// Room for the scrollbar.
const RIGHT: f32 = 14.0;
const LINE_HEIGHT: f32 = 29.0;
const GAP: f32 = 3.0;
/// Room one date needs in the header.
const DATE_WIDTH: f32 = 52.0;
const INDENT: f32 = 16.0;
/// Roughly how wide a digit is at the small text size.
const DIGIT: f32 = 7.5;
const ALPHAS: [f32; 5] = [0.18, 0.32, 0.5, 0.75, 1.0];

/// What a line of the grid stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Row(TimelineRow),
    Events,
}

/// What the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    Name(TimelineRow),
    Square(Mark, usize),
}

pub enum Line<'a> {
    /// `open` is None when there is nothing to open.
    Row {
        row: &'a GridRow,
        child: bool,
        open: Option<bool>,
    },
    Events(&'a [GridEvent]),
}

impl Line<'_> {
    pub fn mark(&self) -> Mark {
        match self {
            Line::Row { row, .. } => Mark::Row(row.row),
            Line::Events(_) => Mark::Events,
        }
    }

    pub fn count(&self, slot: usize) -> u64 {
        match self {
            Line::Row { row, .. } => row.counts.get(slot).copied().unwrap_or(0),
            Line::Events(events) => events.iter().filter(|e| e.slots.contains(&slot)).count() as u64,
        }
    }
}

/// The lines shown: All news, Events when there are any, then the groups, each followed by its
/// categories when open.
pub fn lines<'a>(grid: &'a TimelineGrid, open: &HashSet<TimelineRow>) -> Vec<Line<'a>> {
    let mut out = Vec::new();
    for row in &grid.rows {
        let is_open = open.contains(&row.row);
        out.push(Line::Row { row, child: false, open: (!row.children.is_empty()).then_some(is_open) });
        if is_open {
            out.extend(row.children.iter().map(|row| Line::Row { row, child: true, open: None }));
        }
        if row.row == TimelineRow::All && grid.events.iter().any(|e| !e.slots.is_empty()) {
            out.push(Line::Events(&grid.events));
        }
    }
    out
}

/// The colour step, 0 (none) to 5 (darkest), on a square-root scale.
pub fn shade(count: u64, max: u64) -> usize {
    if count == 0 {
        return 0;
    }
    ((count as f64 / max.max(1) as f64).sqrt() * 5.0).ceil().clamp(1.0, 5.0) as usize
}

fn largest(row: &GridRow) -> u64 {
    row.counts.iter().copied().max().unwrap_or(0)
}

/// The largest count of any group or category, opened or not.
pub fn category_max(rows: &[GridRow]) -> u64 {
    let rows = rows.iter().filter(|r| r.row != TimelineRow::All);
    rows.flat_map(|r| std::iter::once(r).chain(&r.children)).map(largest).max().unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Name(usize),
    Square(usize, usize),
}

fn slot_width(width: f32, slots: usize) -> f32 {
    ((width - NAME_WIDTH - RIGHT) / slots.max(1) as f32).max(1.0)
}

/// The line, and the square of it, at a point of the grid.
pub fn hit(p: Point, width: f32, line_count: usize, slots: usize) -> Option<Hit> {
    if p.x < 0.0 || p.y < 0.0 {
        return None;
    }
    let line = (p.y / LINE_HEIGHT) as usize;
    if line >= line_count {
        return None;
    }
    if p.x < NAME_WIDTH {
        return Some(Hit::Name(line));
    }
    let slot = ((p.x - NAME_WIDTH) / slot_width(width, slots)) as usize;
    (slot < slots).then_some(Hit::Square(line, slot))
}

/// Every how many squares a date is written, so that dates never overlap.
fn label_step(slot_width: f32) -> usize {
    (DATE_WIDTH / slot_width.max(1.0)).ceil().max(1.0) as usize
}

/// How tall the grid is.
pub fn height(line_count: usize) -> f32 {
    line_count as f32 * LINE_HEIGHT + SPACE[1]
}

fn label(content: String, position: Point, color: Color, align_x: Alignment) -> Text {
    Text { content, position, color, size: SIZE_SMALL.into(), align_x, align_y: Vertical::Center, ..Text::default() }
}

fn polygon(points: &[(f32, f32)], origin: Point) -> Path {
    Path::new(|b| {
        for (i, (x, y)) in points.iter().enumerate() {
            let p = Point::new(origin.x + x, origin.y + y);
            if i == 0 { b.move_to(p) } else { b.line_to(p) }
        }
        b.close();
    })
}

/// The dates above the grid, which stay while it scrolls.
pub struct Header<'a> {
    pub period: &'a Period,
    /// The CPU renderer cuts text that is redrawn without a cache.
    pub cache: &'a Cache,
}

impl canvas::Program<Msg> for Header<'_> {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, theme: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let slots = self.period.slots();
        let w = slot_width(bounds.width, slots);
        let format = if self.period.kind == PeriodKind::Year { "%-m/%Y" } else { "%-d.%-m." };
        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            for i in (0..slots).step_by(label_step(w)) {
                frame.fill_text(label(
                    self.period.days[i].strftime(format).to_string(),
                    Point::new(NAME_WIDTH + (i as f32 + 0.5) * w - GAP / 2.0, bounds.height / 2.0),
                    tokens(theme).muted,
                    Alignment::Center,
                ));
            }
        });
        vec![geometry]
    }
}

pub struct Grid<'a> {
    pub grid: &'a TimelineGrid,
    pub slots: usize,
    pub open: &'a HashSet<TimelineRow>,
    pub selected: Option<(Mark, usize)>,
    /// What the tooltip names.
    pub hover: Option<Hover>,
    pub cache: &'a Cache,
}

impl Grid<'_> {
    /// What is at a point, and whether a click does something there.
    fn over(&self, p: Point, width: f32) -> Option<(Hover, bool)> {
        let lines = lines(self.grid, self.open);
        match hit(p, width, lines.len(), self.slots)? {
            Hit::Name(i) => match &lines[i] {
                Line::Row { row, open, .. } => Some((Hover::Name(row.row), open.is_some())),
                Line::Events(_) => None,
            },
            Hit::Square(i, slot) => (lines[i].count(slot) > 0).then(|| (Hover::Square(lines[i].mark(), slot), true)),
        }
    }

    fn draw_name(&self, frame: &mut Frame, line: &Line, middle: f32, theme: &Theme) {
        let t = tokens(theme);
        let (name, x, color) = match line {
            Line::Row { row, child: true, .. } => (shorten(&row.name, 20), INDENT * 2.0, t.body),
            Line::Row { row, .. } => (shorten(&row.name, 22), INDENT, t.text),
            Line::Events(_) => ("Events".into(), INDENT, t.text),
        };
        frame.fill_text(label(name, Point::new(x, middle), color, Alignment::Left));
        if let Line::Row { open: Some(open), .. } = line {
            let arrow =
                if *open { [(1.0, -2.0), (9.0, -2.0), (5.0, 3.0)] } else { [(3.0, -4.0), (8.0, 0.0), (3.0, 4.0)] };
            frame.fill(&polygon(&arrow, Point::new(0.0, middle)), t.muted);
        }
    }

    /// A diamond, and how many events when there are several.
    fn draw_events(&self, frame: &mut Frame, count: u64, center: Point, width: f32, theme: &Theme) {
        let half = (width / 2.0).min(5.0);
        let many = count > 1 && width >= DIGIT * 4.0;
        let c = Point::new(if many { center.x - DIGIT } else { center.x }, center.y);
        let diamond = [(0.0, -half), (half, 0.0), (0.0, half), (-half, 0.0)];
        frame.fill(&polygon(&diamond, c), data_colors(theme).clay);
        if many {
            let at = Point::new(c.x + half + DIGIT / 2.0, c.y);
            frame.fill_text(label(count.to_string(), at, tokens(theme).text, Alignment::Left));
        }
    }
}

impl canvas::Program<Msg> for Grid<'_> {
    type State = ();

    fn update(
        &self,
        _: &mut (),
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Msg>> {
        let over = cursor.position_in(bounds).and_then(|p| self.over(p, bounds.width));
        match event {
            // Also on a redraw: scrolling and loading change what is under a pointer that stays put.
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
            | canvas::Event::Window(window::Event::RedrawRequested(_)) => {
                let hover = over.map(|(h, _)| h);
                (hover != self.hover).then(|| canvas::Action::publish(Msg::Hover(hover)))
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => match over? {
                (Hover::Name(row), true) => Some(canvas::Action::publish(Msg::ToggleGroup(row)).and_capture()),
                (Hover::Name(_), false) => None,
                (Hover::Square(mark, slot), _) => Some(canvas::Action::publish(Msg::Select(mark, slot)).and_capture()),
            },
            _ => None,
        }
    }

    fn draw(&self, _: &(), renderer: &Renderer, theme: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            let t = tokens(theme);
            let w = slot_width(bounds.width, self.slots);
            let square = Size::new((w - GAP).max(1.0), LINE_HEIGHT - GAP);
            let categories = category_max(&self.grid.rows);
            for (i, line) in lines(self.grid, self.open).iter().enumerate() {
                let top = i as f32 * LINE_HEIGHT;
                let middle = top + square.height / 2.0;
                self.draw_name(frame, line, middle, theme);
                let max = match line {
                    Line::Row { row, .. } if row.row == TimelineRow::All => largest(row),
                    _ => categories,
                };
                for slot in 0..self.slots {
                    let count = line.count(slot);
                    if count == 0 {
                        continue;
                    }
                    let corner = Point::new(NAME_WIDTH + slot as f32 * w, top);
                    let center = Point::new(corner.x + square.width / 2.0, middle);
                    let shape = Path::rounded_rectangle(corner, square, 3.0.into());
                    if matches!(line, Line::Events(_)) {
                        self.draw_events(frame, count, center, square.width, theme);
                    } else {
                        let step = shade(count, max);
                        frame.fill(&shape, Color { a: ALPHAS[step - 1], ..data_colors(theme).amber });
                        let digits = count.to_string();
                        if digits.len() as f32 * DIGIT + 4.0 <= square.width {
                            let color = if step >= 4 { t.background } else { t.text };
                            frame.fill_text(label(digits, center, color, Alignment::Center));
                        }
                    }
                    if self.selected == Some((line.mark(), slot)) {
                        frame.stroke(&shape, Stroke::default().with_width(2.0).with_color(t.text));
                    }
                }
            }
        });
        vec![geometry]
    }

    fn mouse_interaction(&self, _: &(), bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        match cursor.position_in(bounds).and_then(|p| self.over(p, bounds.width)) {
            Some((_, true)) => mouse::Interaction::Pointer,
            _ => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(row: TimelineRow, counts: &[u64], children: Vec<GridRow>) -> GridRow {
        GridRow { row, name: format!("{row:?}"), total: counts.iter().sum(), counts: counts.to_vec(), children }
    }

    fn grid() -> TimelineGrid {
        let categories =
            vec![row(TimelineRow::Category(1), &[9, 0], vec![]), row(TimelineRow::Category(2), &[1, 1], vec![])];
        TimelineGrid {
            rows: vec![
                row(TimelineRow::All, &[40, 2], vec![]),
                row(TimelineRow::Group(1), &[5, 1], categories),
                row(TimelineRow::Group(2), &[3, 1], vec![]),
            ],
            ..Default::default()
        }
    }

    fn event(slots: &[usize]) -> GridEvent {
        GridEvent { id: 1, title: "E".into(), starts_at: None, ends_at: None, slots: slots.to_vec(), articles: vec![] }
    }

    #[test]
    fn closed_groups_hide_their_categories() {
        let g = grid();
        let closed = lines(&g, &HashSet::new());
        assert_eq!(closed.len(), 3);
        let open_state = |l: &Line| if let Line::Row { open, .. } = l { *open } else { None };
        assert_eq!(closed.iter().map(open_state).collect::<Vec<_>>(), [None, Some(false), None]);
        let opened = lines(&g, &HashSet::from([TimelineRow::Group(1)]));
        assert_eq!(opened.len(), 5);
        assert!(matches!(&opened[2], Line::Row { row, child: true, .. } if row.row == TimelineRow::Category(1)));
    }

    #[test]
    fn events_get_a_line_only_when_one_is_in_the_period() {
        let mut g = grid();
        g.events = vec![event(&[])];
        assert_eq!(lines(&g, &HashSet::new()).len(), 3);
        g.events.push(event(&[1]));
        let l = lines(&g, &HashSet::new());
        assert_eq!(l[1].mark(), Mark::Events);
        assert_eq!((l[1].count(0), l[1].count(1)), (0, 1));
    }

    #[test]
    fn shade_steps() {
        let steps = [(0, 18), (1, 18), (5, 18), (18, 18), (1, 1), (1, 10_000)].map(|(n, max)| shade(n, max));
        assert_eq!(steps, [0, 2, 3, 5, 5, 1]);
    }

    #[test]
    fn the_darkest_colour_is_the_largest_category_open_or_not() {
        assert_eq!(category_max(&grid().rows), 9, "not All news, and not only the groups");
    }

    #[test]
    fn hit_testing() {
        let width = NAME_WIDTH + 2.0 * 100.0 + RIGHT;
        let at = |x: f32, y: f32| hit(Point::new(x, y), width, 3, 2);
        assert_eq!(at(10.0, 5.0), Some(Hit::Name(0)));
        assert_eq!(at(10.0, LINE_HEIGHT + 5.0), Some(Hit::Name(1)));
        assert_eq!(at(NAME_WIDTH + 5.0, 5.0), Some(Hit::Square(0, 0)));
        assert_eq!(at(NAME_WIDTH + 195.0, 2.0 * LINE_HEIGHT + 5.0), Some(Hit::Square(2, 1)));
        assert_eq!(at(10.0, 3.0 * LINE_HEIGHT + 1.0), None);
        assert_eq!(at(width - 2.0, 5.0), None);
    }

    #[test]
    fn the_tooltip_follows_what_is_under_the_pointer() {
        let (grid, open, cache) = (grid(), HashSet::new(), Cache::new());
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(NAME_WIDTH + 200.0 + RIGHT, 3.0 * LINE_HEIGHT));
        let told = |hover, event: canvas::Event, y: f32| {
            let g = Grid { grid: &grid, slots: 2, open: &open, selected: None, hover, cache: &cache };
            let cursor = mouse::Cursor::Available(Point::new(NAME_WIDTH + 5.0, y));
            let action = canvas::Program::update(&g, &mut Default::default(), &event, bounds, cursor);
            match action.and_then(|a| a.into_inner().0) {
                Some(Msg::Hover(h)) => Some(h),
                _ => None,
            }
        };
        let redraw = || canvas::Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        let square = |row| Some(Hover::Square(Mark::Row(row), 0));
        let (first, second) = (square(TimelineRow::All), square(TimelineRow::Group(1)));
        assert_eq!(told(first, redraw(), LINE_HEIGHT + 5.0), Some(second), "scrolled under a still pointer");
        assert_eq!(told(None, redraw(), 5.0), Some(first), "loaded again under a still pointer");
        assert_eq!(told(first, redraw(), 5.0), None, "nothing new to say, or it would redraw for ever");
        let moved = canvas::Event::Mouse(mouse::Event::CursorMoved { position: Point::ORIGIN });
        assert_eq!(told(first, moved, 9_999.0), Some(None));
    }

    #[test]
    fn dates_that_would_overlap_are_skipped() {
        assert_eq!(label_step(100.0), 1);
        assert_eq!(label_step(DATE_WIDTH / 2.0), 2);
        assert_eq!(label_step(12.0), (DATE_WIDTH / 12.0).ceil() as usize);
    }
}
