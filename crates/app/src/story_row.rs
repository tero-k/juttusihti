//! One story of the relationship map: which of its cards fit, how tall it is, and how it is drawn.

use std::ops::Range;

use iced::widget::canvas::{self, LineDash, Path, Stroke};
use iced::widget::{Space, button, canvas as canvas_widget, column, container, row, scrollable, text, tooltip};
use iced::{Border, Center, Color, Element, Fill, Point, Rectangle, Renderer, Size, Theme, mouse};
use juttusihti_core::normalize::normalize_text;
use juttusihti_core::stories::{Card, StoryLink};
use juttusihti_core::{ArticleId, FeedId, Status};

use crate::feeds_menu::shorten;
use crate::format;
use crate::review::kind_label;
use crate::story_view::{Msg, Row, Why};
use crate::style::{self, SIZE_SMALL, SPACE};
use crate::timeline_view::article_count;

/// Every part has a fixed height, so that a row's place on the page is known without drawing it.
pub const CARD: Size = Size::new(236.0, 92.0);
/// The line after a card, with its text.
pub const LINE_WIDTH: f32 = 96.0;
/// The narrow card in place of those folded away.
const MORE_WIDTH: f32 = 90.0;
/// Between two lines of cards.
pub const CARD_GAP: f32 = SPACE[2];
const HEADING: f32 = 30.0;
/// A related story, or another link, under the cards.
pub const TEXT_LINE: f32 = 26.0;
/// Why two articles are linked.
pub const REASON: f32 = 140.0;
/// Between two rows.
pub const RULE: f32 = 1.0;
/// Above and below a row's content.
const EDGES: f32 = 2.0 * SPACE[2] + RULE;
/// As many characters as fill three lines of a card.
const CARD_TITLE: usize = 84;
const LINE_TITLE: usize = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Card(usize),
    /// This many cards are folded away.
    More(usize),
}

/// The first card and those folded away, with a line between them.
const FOLDED_MIN: f32 = CARD.width + LINE_WIDTH + MORE_WIDTH;

/// How many cards, each with its line, fit beside each other: at least 1.
pub fn fit(width: f32) -> usize {
    ((width / (CARD.width + LINE_WIDTH)) as usize).max(1)
}

/// The cards of a folded row: the first, and as many of the last as fit on its line.
pub fn fold(cards: usize, width: f32) -> Vec<Slot> {
    if cards <= fit(width) {
        return (0..cards).map(Slot::Card).collect();
    }
    let last = ((width - FOLDED_MIN).max(0.0) / (LINE_WIDTH + CARD.width)) as usize;
    let mut slots = vec![Slot::Card(0), Slot::More(cards - 1 - last)];
    slots.extend((cards - last..cards).map(Slot::Card));
    slots
}

/// How many slots of a row go on one line.
fn per_line(cards: usize, open: bool, width: f32) -> usize {
    let fit = fit(width);
    // A folded row is one line, unless not even its first card and the folded ones fit.
    if open || cards <= fit || width < FOLDED_MIN { fit } else { cards }
}

/// How many characters of a title fit when `other` pixels are kept for what follows it.
fn room(width: f32, other: f32, per_character: f32) -> usize {
    (((width - other) / per_character).max(0.0) as usize).clamp(10, LINE_TITLE)
}

/// What a row shows, as far as its height goes.
#[derive(Debug, Clone, Copy)]
pub struct RowShape {
    pub cards: usize,
    pub open: bool,
    pub text_lines: usize,
    pub reason: bool,
}

pub fn height(shape: &RowShape, width: f32) -> f32 {
    let slots = if shape.open { shape.cards } else { fold(shape.cards, width).len() };
    let lines = slots.div_ceil(per_line(shape.cards, shape.open, width)) as f32;
    let cards = lines * CARD.height + (lines - 1.0).max(0.0) * CARD_GAP;
    let reason = if shape.reason { REASON } else { 0.0 };
    EDGES + HEADING + cards + shape.text_lines as f32 * TEXT_LINE + reason
}

/// The rows that meet `view` pixels from `top` on, with one more on each side.
pub fn visible(heights: &[f32], top: f32, view: f32) -> Range<usize> {
    let (mut start, mut end, mut y) = (heights.len(), 0, 0.0);
    for (i, h) in heights.iter().enumerate() {
        if y + h > top {
            start = start.min(i);
            if y >= top + view {
                break;
            }
        }
        end = i + 1;
        y += h;
    }
    start.saturating_sub(1)..(end + 1).min(heights.len())
}

/// The line between two cards.
struct Line {
    /// None when the cards are not linked, only next to each other in time.
    status: Option<Status>,
}

impl canvas::Program<Msg> for Line {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let y = bounds.height / 2.0;
        let path = Path::line(Point::new(SPACE[0], y), Point::new(bounds.width - SPACE[0], y));
        let (color, width) = match self.status {
            Some(_) => (style::data_colors(theme).sage, 2.0),
            None => (style::tokens(theme).faint, 1.0),
        };
        let line_dash = match self.status {
            Some(s) if s != Status::Confirmed => LineDash { segments: &[6.0, 4.0], offset: 0 },
            _ => LineDash::default(),
        };
        frame.stroke(&path, Stroke { line_dash, ..Stroke::default().with_color(color).with_width(width) });
        vec![frame.into_geometry()]
    }
}

/// How two neighbouring cards are linked, and how much later the second one came.
/// A click on a link shows why it is there.
fn view_line<'a>(r: &Row, links: &[&StoryLink], later: Option<String>) -> Element<'a, Msg> {
    let link = links.first();
    let kind = link.map_or("", |l| kind_label(l.kind));
    let line = canvas_widget(Line { status: link.map(|l| l.status) }).width(Fill).height(8.0);
    let content = column![style::note(kind), line, style::note(later.unwrap_or_default())].align_x(Center);
    let content = container(content).width(Fill).height(Fill).align_y(Center);
    if links.is_empty() {
        return content.width(LINE_WIDTH).height(CARD.height).into();
    }
    let line = button(content).padding(0).width(LINE_WIDTH).height(CARD.height).style(style::row);
    tooltip(line.on_press(why(r, links)), style::tip("Why are these linked?"), tooltip::Position::Bottom).into()
}

fn why(r: &Row, links: &[&StoryLink]) -> Msg {
    Msg::Why(Why { story: r.key(), links: links.iter().map(|l| l.id).collect() })
}

fn why_button<'a>(r: &Row, links: &[&StoryLink]) -> Element<'a, Msg> {
    button(text("Why?").size(SIZE_SMALL)).padding([2.0, SPACE[0]]).style(style::quiet).on_press(why(r, links)).into()
}

/// Why articles are linked, with the decision on each link.
fn view_reasons<'a>(links: &[&'a StoryLink]) -> Element<'a, Msg> {
    let mut col = column![].spacing(SPACE[2]).width(Fill);
    for l in links {
        let confirmed = l.status == Status::Confirmed;
        let said = if confirmed { "Confirmed" } else { "AI suggestion" };
        let correct = (!confirmed).then_some(Msg::Decide(l.id, Status::Confirmed));
        let quote = l.evidence.as_deref().filter(|e| !e.trim().is_empty());
        let quote = quote.map_or("The AI gave no quote.".into(), |e| e.replace('\u{ad}', ""));
        col = col.push(column![
            row![
                style::note(format!("{} · {said}", kind_label(l.kind))),
                style::quiet_button(None, "Correct", style::quiet, correct),
                style::quiet_button(None, "Wrong", style::quiet, Some(Msg::Decide(l.id, Status::Rejected))),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
            text(quote).size(SIZE_SMALL).style(style::body),
        ]);
    }
    let panel = container(scrollable(col).height(Fill)).padding(SPACE[2]).width(Fill).height(Fill).style(style::card);
    container(panel).padding(iced::Padding::ZERO.top(SPACE[1])).height(REASON).into()
}

/// The colour of a source: its place among the row's sources.
fn source_color(theme: &Theme, source: usize) -> Color {
    let c = style::data_colors(theme);
    [c.amber, c.slate, c.sage, c.clay][source % 4]
}

fn card_button(marked: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = style::tokens(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(if hovered || marked { t.selection } else { t.pane }.into()),
            text_color: t.text,
            border: Border { color: if marked { t.accent } else { t.line }, width: 1.0, radius: 6.0.into() },
            ..button::Style::default()
        }
    }
}

fn plain(title: &str) -> String {
    let title = title.replace('\u{ad}', "");
    if title.trim().is_empty() { "Untitled".into() } else { title }
}

/// A headline without the prefix that its story is named after.
fn card_title(title: &str, story: &str) -> String {
    let title = plain(title);
    match title.split_once(" | ") {
        Some((prefix, rest)) if !rest.trim().is_empty() && normalize_text(prefix) == normalize_text(story) => {
            rest.trim().to_string()
        }
        _ => title,
    }
}

fn view_card<'a>(r: &'a Row, card: &Card, sources: &[FeedId], marked: Option<ArticleId>) -> Element<'a, Msg> {
    let first = &r.story.articles[card[0]];
    let time = format::day_time(first.at);
    let time = if first.dated { time } else { format!("fetched {time}") };
    let color = sources.iter().position(|f| *f == first.feed).unwrap_or(0);
    let (from, press) = if card.len() > 1 {
        let mut feeds: Vec<FeedId> = card.iter().map(|i| r.story.articles[*i].feed).collect();
        feeds.sort_unstable();
        feeds.dedup();
        (format!("{} sources", feeds.len()), Msg::Toggle(r.key()))
    } else {
        (first.feed_title.clone(), Msg::OpenArticle(first.id))
    };
    let title = plain(&first.title);
    let content = column![
        style::note(shorten(&format!("{time} · {from}"), 38)),
        text(shorten(&card_title(&first.title, &r.story.name), CARD_TITLE)).size(SIZE_SMALL).height(Fill),
    ]
    .spacing(SPACE[0]);
    let edge = container(Space::new().width(3.0).height(Fill))
        .style(move |theme: &Theme| container::Style::default().background(source_color(theme, color)));
    let is_marked = card.iter().any(|i| Some(r.story.articles[*i].id) == marked);
    let card = button(row![edge, content].spacing(SPACE[1]))
        .padding(SPACE[1])
        .width(CARD.width)
        .height(CARD.height)
        .clip(true)
        .style(card_button(is_marked))
        .on_press(press);
    let tip = container(text(format!("{title}\n{}", first.feed_title)).size(SIZE_SMALL))
        .padding([SPACE[1], SPACE[2]])
        .max_width(380.0)
        .style(style::popover);
    tooltip(card, tip, tooltip::Position::Bottom).gap(SPACE[0]).into()
}

fn view_more<'a>(r: &Row, cards: &[Card]) -> Element<'a, Msg> {
    let hidden: usize = cards.iter().map(Vec::len).sum();
    let label = container(text(format!("+ {hidden} more")).size(SIZE_SMALL)).center(Fill);
    button(label).width(MORE_WIDTH).height(CARD.height).style(style::quiet).on_press(Msg::Toggle(r.key())).into()
}

fn text_line<'a>(content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(content).height(TEXT_LINE).align_y(Center).clip(true).into()
}

fn link_button<'a>(label: String, msg: Msg) -> Element<'a, Msg> {
    button(text(label).size(SIZE_SMALL)).padding([2.0, SPACE[0]]).style(style::row).on_press(msg).into()
}

/// A story: its name, its cards with lines between them, and where its other links lead.
/// [`height`] knows how tall this is; keep the two in step.
pub fn view_row<'a>(
    r: &'a Row,
    width: f32,
    open: bool,
    marked: Option<ArticleId>,
    reasons: &[&'a StoryLink],
) -> Element<'a, Msg> {
    let story = &r.story;
    let last = story.articles.last().map_or(0, |a| a.at);
    let about =
        format!("{} · {}", article_count(story.articles.len() as u64), format::date_range(story.articles[0].at, last));
    let toggle = r.can_open(width).then(|| {
        style::quiet_button(None, if open { "Show less" } else { "Show all" }, style::quiet, Some(Msg::Toggle(r.key())))
    });
    let heading = row![style::heading(shorten(&plain(&story.name), room(width, 240.0, 7.5))), style::note(about)]
        .push(toggle)
        .spacing(SPACE[2])
        .align_y(Center);

    let apart: Vec<Card> = if open { (0..story.articles.len()).map(|i| vec![i]).collect() } else { Vec::new() };
    let cards = if open { &apart } else { &r.cards };
    let slots = if open { (0..cards.len()).map(Slot::Card).collect() } else { fold(cards.len(), width) };
    let per_line = per_line(cards.len(), open, width);
    let mut sources: Vec<FeedId> = Vec::new();
    for a in &story.articles {
        if !sources.contains(&a.feed) {
            sources.push(a.feed);
        }
    }
    let mut lines = column![].spacing(CARD_GAP);
    for (n, chunk) in slots.chunks(per_line).enumerate() {
        let mut line = row![];
        for (i, slot) in chunk.iter().enumerate() {
            line = line.push(match slot {
                Slot::Card(c) => view_card(r, &cards[*c], &sources, marked),
                Slot::More(hidden) => view_more(r, &cards[1..=*hidden]),
            });
            line = match (slot, slots.get(n * per_line + i + 1)) {
                (_, None) => line,
                (Slot::Card(a), Some(Slot::Card(b))) => {
                    let (a, b) = (&cards[*a], &cards[*b]);
                    let later = format::later(story.articles[b[0]].at - story.articles[a[0]].at);
                    line.push(view_line(r, &story.links_between(a, b), Some(later)))
                }
                _ => line.push(view_line(r, &[], None)),
            };
        }
        lines = lines.push(line);
    }

    let mut col = column![container(heading).height(HEADING), lines];
    let (shown, more) = r.related_shown(open);
    let title_room = room(width, 380.0, 6.6);
    for line in &story.related[..shown] {
        let kind = kind_label(line.links[0].kind);
        let (label, msg) = match &line.story {
            Some((name, n)) => {
                let name = shorten(&plain(name), title_room);
                (format!("{kind}: {name} · {} ›", article_count(*n as u64)), Msg::GoTo(line.other.id))
            }
            None => {
                let title = shorten(&plain(&line.other.title), title_room);
                (format!("{kind}: {title} · {}", shorten(&line.other.feed_title, 30)), Msg::OpenArticle(line.other.id))
            }
        };
        let links: Vec<&StoryLink> = line.links.iter().collect();
        let line = row![link_button(label, msg), why_button(r, &links)].spacing(SPACE[1]).align_y(Center);
        col = col.push(text_line(line));
    }
    if more > 0 {
        col = col.push(text_line(link_button(format!("+ {more} more"), Msg::Toggle(r.key()))));
    }
    if open {
        for i in &r.others {
            let l = &story.links[*i];
            let title = |id| {
                let a = story.articles.iter().find(|a| a.id == id);
                shorten(&plain(a.map_or("", |a| &a.title)), LINE_TITLE / 2)
            };
            let label = format!("{}: {} — {}", kind_label(l.kind), title(l.a), title(l.b));
            let line = row![style::note(label), why_button(r, &[l])].spacing(SPACE[1]).align_y(Center);
            col = col.push(text_line(line));
        }
    }
    if !reasons.is_empty() {
        col = col.push(view_reasons(reasons));
    }
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_cards_fit_with_their_lines() {
        assert_eq!([1000.0, 663.0, 236.0, 0.0].map(fit), [3, 1, 1, 1]);
    }

    #[test]
    fn long_stories_fold_in_the_middle() {
        use Slot::{Card, More};
        assert_eq!(fold(3, 1000.0), [Card(0), Card(1), Card(2)]);
        assert_eq!(fold(14, 1188.0), [Card(0), More(11), Card(12), Card(13)]);
        assert_eq!(fold(5, 816.0), [Card(0), More(3), Card(4)], "the smallest window still shows the newest");
        assert_eq!(fold(5, 700.0), [Card(0), More(4)]);
        assert_eq!(fold(5, 100.0), [Card(0), More(4)]);
        assert_eq!(fold(1, 100.0), [Card(0)]);
        // One line of them never gets wider than the page.
        for width in 422..3_000 {
            let width = width as f32;
            let slots = fold(40, width);
            let cards = (slots.len() - 1) as f32 * CARD.width + MORE_WIDTH;
            assert!(cards + (slots.len() - 1) as f32 * LINE_WIDTH <= width, "{width}: {slots:?}");
        }
    }

    #[test]
    fn a_card_does_not_repeat_the_name_of_its_story() {
        assert_eq!(card_title("Karfien pako\u{ad}matka | Poliisi sai", "Karfien pakomatka"), "Poliisi sai");
        assert_eq!(card_title("Lahti | Poliisi sai", "Karfien pakomatka"), "Lahti | Poliisi sai");
        assert_eq!(card_title("Bussi ojassa", "Bussi ojassa"), "Bussi ojassa");
        assert_eq!(card_title("Karfit | ", "Karfit"), "Karfit | ");
        assert_eq!(card_title(" ", "x"), "Untitled");
    }

    #[test]
    fn a_rows_height_follows_what_it_shows() {
        let shape = RowShape { cards: 7, open: false, text_lines: 0, reason: false };
        let folded = height(&shape, 1000.0);
        assert_eq!(height(&RowShape { cards: 2, ..shape }, 1000.0), folded, "one line of cards either way");
        let open = height(&RowShape { open: true, ..shape }, 1000.0);
        assert_eq!(open - folded, 2.0 * (CARD.height + CARD_GAP));
        assert_eq!(height(&RowShape { text_lines: 2, ..shape }, 1000.0) - folded, 2.0 * TEXT_LINE);
        assert_eq!(height(&RowShape { reason: true, ..shape }, 1000.0) - folded, REASON);
        assert_eq!(height(&shape, 100.0) - folded, CARD.height + CARD_GAP, "too narrow for two: they wrap");
    }

    #[test]
    fn titles_leave_room_for_what_follows() {
        assert_eq!(room(2_000.0, 240.0, 7.5), LINE_TITLE);
        assert_eq!(room(816.0, 240.0, 7.5), 76);
        assert_eq!(room(100.0, 240.0, 7.5), 10);
    }

    #[test]
    fn only_rows_in_sight_are_built() {
        let rows = [100.0; 50];
        assert_eq!(visible(&rows, 1000.0, 300.0), 9..14);
        assert_eq!(visible(&rows, 0.0, 300.0), 0..4);
        assert_eq!(visible(&[], 0.0, 300.0), 0..0);
        let past = visible(&rows, 9_000.0, 300.0);
        assert!(past.end == 50 && past.start < 50, "{past:?}");
    }
}
