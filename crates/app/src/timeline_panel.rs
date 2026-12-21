//! The panel beside the timeline's grid: the headlines of the selected
//! square, a whole story, or the events of a square.

use iced::widget::{button, column, rule, scrollable, text};
use iced::{Element, Fill};
use juttusihti_core::ArticleId;
use juttusihti_core::timeline::{GridEvent, SQUARE_LIMIT, SquareArticle};

use crate::format;
use crate::style::{self, SEMIBOLD, SIZE_BODY, SIZE_SMALL, SPACE};
use crate::timeline_grid::Mark;
use crate::timeline_view::{Msg, PANEL_ID, Selected, Shown, State, article_count};

const WIDTH: f32 = 310.0;

fn link<'a>(label: String, msg: Msg) -> Element<'a, Msg> {
    button(text(label).size(SIZE_SMALL).style(style::muted)).style(style::row).padding(0).on_press(msg).into()
}

fn headline(title: &str, id: ArticleId) -> Element<'_, Msg> {
    button(text(title).size(SIZE_BODY)).style(style::row).padding(0).width(Fill).on_press(Msg::OpenArticle(id)).into()
}

/// One article: its feed and `when`, `more` about it, and its title.
fn article<'a>(a: &'a SquareArticle, when: String, more: Option<Element<'a, Msg>>) -> Element<'a, Msg> {
    let undated = (!a.dated).then(|| style::note("no date in feed, time fetched"));
    column![style::note(format!("{} · {when}", a.feed_title))]
        .push(undated)
        .push(more)
        .push(headline(&a.title, a.id))
        .spacing(2)
        .into()
}

fn event(e: &GridEvent) -> Element<'_, Msg> {
    let when = match (e.starts_at, e.ends_at) {
        (Some(from), Some(to)) if to > from => format!("{} – {}", format::full_date(from), format::full_date(to)),
        (Some(from), _) => format::full_date(from),
        (None, _) => "no date".into(),
    };
    let mut col = column![text(&e.title).size(SIZE_BODY).font(SEMIBOLD), style::note(when)].spacing(SPACE[0]);
    for (id, title) in &e.articles {
        col = col.push(headline(title, *id));
    }
    col.into()
}

/// The entries under each other, with a line above each.
fn entries<'a>(items: impl IntoIterator<Item = Element<'a, Msg>>) -> Element<'a, Msg> {
    let mut col = column![].spacing(SPACE[1]);
    for item in items {
        col = col.push(rule::horizontal(1)).push(item);
    }
    col.into()
}

impl State {
    pub(crate) fn view_panel<'a>(&'a self, shown: &'a Shown) -> Element<'a, Msg> {
        let content = match (&self.story, self.selected) {
            (Some(story), _) => view_story(story),
            (None, Some(s)) => self.view_selected(shown, s),
            (None, None) => view_nothing_selected(shown),
        };
        let error = self
            .list_error
            .as_ref()
            .or(self.open_error.as_ref())
            .map(|e| text(e).size(SIZE_SMALL).style(style::danger));
        let col = column![].push(error).push(content).spacing(SPACE[1]).padding(SPACE[2]).width(Fill);
        scrollable(col)
            .id(PANEL_ID)
            .on_scroll(|v| Msg::PanelScrolled(v.absolute_offset().y))
            .width(WIDTH)
            .height(Fill)
            .into()
    }

    fn view_selected<'a>(&'a self, shown: &'a Shown, s: Selected) -> Element<'a, Msg> {
        let title = text(shown.square_title(s.mark, s.slot)).size(SIZE_BODY).font(SEMIBOLD);
        let mut col = column![title].spacing(SPACE[1]);
        if s.mark == Mark::Events {
            return col.push(entries(shown.grid.events.iter().filter(|e| e.slots.contains(&s.slot)).map(event))).into();
        }
        col = col.push(style::quiet_button(None, "Show in reading list", style::quiet, Some(Msg::ShowInReader)));
        let Some(list) = &self.list else {
            return col.push(self.waiting().then(|| style::note("Loading…"))).into();
        };
        if list.total > u64::from(SQUARE_LIMIT) {
            col = col.push(style::note(format!("Showing the newest {SQUARE_LIMIT} of {}", list.total)));
        }
        let items = list.items.iter().map(|a| {
            let story = a.story.map(|n| link(format!("part of a story, {n} articles"), Msg::OpenStory(a.id)));
            article(a, format::square_time(&shown.period, a.at), story)
        });
        col.push(entries(items)).into()
    }
}

fn view_story(story: &[SquareArticle]) -> Element<'_, Msg> {
    let heading = format!("Story · {}", article_count(story.len() as u64));
    let items = story.iter().enumerate().map(|(i, a)| {
        let first = (i == 0).then(|| style::note("first mention").into());
        article(a, format::full_date(a.at), first)
    });
    column![link("‹ Back".into(), Msg::CloseStory), text(heading).size(SIZE_BODY).font(SEMIBOLD), entries(items)]
        .spacing(SPACE[1])
        .into()
}

fn view_nothing_selected(shown: &Shown) -> Element<'_, Msg> {
    let mut col = column![style::note("Click a square to see its headlines.")].spacing(SPACE[1]);
    let undated: Vec<&GridEvent> = shown.grid.events.iter().filter(|e| e.slots.is_empty()).collect();
    if !undated.is_empty() {
        col = col
            .push(text("Events without a date in this period").size(SIZE_BODY).font(SEMIBOLD))
            .push(entries(undated.into_iter().map(event)));
    }
    col.into()
}
