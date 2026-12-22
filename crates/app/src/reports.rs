//! Reports screen: DuckDB analytics over a read-only snapshot, with CSV export.

use std::path::PathBuf;
use std::sync::Arc;

use iced::widget::{Space, column, container, row, rule, scrollable, text};
use iced::{Center, Element, Fill, Task as Cmd};
use juttusihti_analytics::export::{Cell, to_csv};
use juttusihti_analytics::{
    AnalyticsWorker, Bucket, CooccurrenceRow, CostRow, CrossRow, LabelRow, RelationshipStat, TrendRow, UsageRow,
    VolumeRow, Window,
};
use juttusihti_core::pricing::format_usd;

use crate::format;
use crate::style::{self, SIZE_SMALL, SPACE};

#[derive(Debug, Clone, Default)]
pub struct Data {
    articles: usize,
    bucket_label: &'static str,
    volume: Vec<VolumeRow>,
    labels: Vec<LabelRow>,
    label_trend: Vec<TrendRow>,
    labels_by_source: Vec<CrossRow>,
    cooccurrence: Vec<CooccurrenceRow>,
    relevance: Vec<TrendRow>,
    relationships: Vec<RelationshipStat>,
    usage: Vec<UsageRow>,
    cost: Vec<CostRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    Volume,
    Labels,
    LabelTrend,
    LabelsBySource,
    Cooccurrence,
    Relevance,
    Relationships,
    Usage,
    Cost,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Load,
    Days(u32),
    Loaded(Result<Box<Data>, String>),
    Cancel,
    Export(Report),
    Exported(Result<Option<PathBuf>, String>),
}

pub struct State {
    worker: Option<Arc<AnalyticsWorker>>,
    days: u32,
    data: Option<Data>,
    busy: bool,
    message: Option<Result<String, String>>,
}

fn bucket_for(days: u32) -> (Bucket, &'static str) {
    match days {
        0..=31 => (Bucket::Day, "day"),
        32..=180 => (Bucket::Week, "week"),
        _ => (Bucket::Month, "month"),
    }
}

impl State {
    pub fn new(worker: Option<Arc<AnalyticsWorker>>) -> Self {
        Self { worker, days: 30, data: None, busy: false, message: None }
    }

    pub fn load(&mut self) -> Cmd<Msg> {
        let Some(worker) = self.worker.clone() else {
            return Cmd::done(Msg::Loaded(Err("Analytics is unavailable.".into())));
        };
        if self.busy {
            return Cmd::none();
        }
        self.busy = true;
        let days = self.days;
        Cmd::perform(
            async move {
                tokio::task::spawn_blocking(move || -> Result<Box<Data>, String> {
                    let stats = worker.refresh().map_err(|e| e.to_string())?.recv().map_err(|e| e.to_string())?;
                    let stats = stats.map_err(|e| e.to_string())?;
                    let now = jiff::Timestamp::now().as_second();
                    let offset = i64::from(jiff::ZonedDateTime::now().offset().seconds());
                    let w = Window { from: now - i64::from(days) * 86_400, to: now + 1, utc_offset_secs: offset };
                    let (b, bucket_label) = bucket_for(days);
                    let rx = worker
                        .run(move |a| {
                            Ok(Data {
                                articles: a.stats().articles,
                                bucket_label,
                                volume: a.volume_by_source(w, b)?,
                                labels: a.label_distribution(w)?,
                                label_trend: a.label_trend(w, b, 6)?,
                                labels_by_source: a.labels_by_source(w, 8)?,
                                cooccurrence: a.entity_cooccurrence(w, 2, 25)?,
                                relevance: a.relevance_trend(w, b)?,
                                relationships: a.relationship_stats()?,
                                usage: a.usage_by_model()?,
                                cost: a.daily_cost(w)?,
                            })
                        })
                        .map_err(|e| e.to_string())?;
                    let mut data = rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
                    data.articles = stats.articles;
                    Ok(Box::new(data))
                })
                .await
                .map_err(|e| e.to_string())?
            },
            Msg::Loaded,
        )
    }

    pub fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::Load => return self.load(),
            Msg::Days(d) => {
                self.days = d;
                return self.load();
            }
            Msg::Loaded(r) => {
                self.busy = false;
                match r {
                    Ok(d) => {
                        self.data = Some(*d);
                        self.message = None;
                    }
                    Err(e) => self.message = Some(Err(e)),
                }
            }
            Msg::Cancel => {
                if let Some(w) = &self.worker {
                    w.cancel_handle().cancel();
                }
            }
            Msg::Export(report) => {
                let Some(data) = &self.data else { return Cmd::none() };
                let (name, csv) = export(data, report);
                return Cmd::perform(
                    async move {
                        let Some(file) = rfd::AsyncFileDialog::new()
                            .add_filter("CSV", &["csv"])
                            .set_file_name(format!("juttusihti-{name}.csv"))
                            .save_file()
                            .await
                        else {
                            return Ok(None);
                        };
                        file.write(csv.as_bytes()).await.map_err(|e| e.to_string())?;
                        Ok(Some(file.path().to_path_buf()))
                    },
                    Msg::Exported,
                );
            }
            Msg::Exported(Ok(Some(p))) => self.message = Some(Ok(format!("Exported {}", p.display()))),
            Msg::Exported(Ok(None)) => {}
            Msg::Exported(Err(e)) => self.message = Some(Err(e)),
        }
        Cmd::none()
    }

    pub fn view(&self) -> Element<'_, Msg> {
        let ranges = [(7, "7 days"), (30, "30 days"), (90, "90 days"), (365, "1 year")];
        let rebuild = if self.busy {
            style::quiet_button(None, "Cancel", style::quiet, Some(Msg::Cancel))
        } else {
            style::quiet_button(None, "Rebuild", style::quiet, Some(Msg::Load))
        };
        let header = row![
            style::title("Reports"),
            Space::new().width(Fill),
            style::segmented(ranges, self.days, Msg::Days),
            rebuild,
        ]
        .spacing(SPACE[1])
        .align_y(Center);
        let mut col = column![
            column![
                header,
                style::intro(
                    "Computed by DuckDB on a read-only snapshot of the local database.",
                    "Computed by DuckDB on a read-only snapshot of the local database. Label charts count confirmed \
                     labels only; the Labels list shows unchecked ones separately. Names the AI found are counted unless you marked them wrong, with the confirmed \
                     number shown.",
                ),
            ]
            .spacing(SPACE[1]),
        ]
        .spacing(SPACE[4])
        .padding(SPACE[4]);
        if let Some(m) = &self.message {
            col = col.push(style::message(m));
        }
        let Some(d) = &self.data else {
            return scrollable(col.push(style::note(if self.busy { "Building snapshot…" } else { "No data yet." })))
                .into();
        };
        col = col.push(style::note(format!("Snapshot of {} articles; trends per {}.", d.articles, d.bucket_label)));
        col = col.push(section("Articles per source", Report::Volume, volume_view(&d.volume)));
        col = col.push(section(
            "Topic evolution (top labels)",
            Report::LabelTrend,
            trend_view(&d.label_trend, d.bucket_label, false),
        ));
        col =
            col.push(section(
                "Labels",
                Report::Labels,
                lines(d.labels.iter().map(|l| {
                    format!("{} — {} confirmed, {} pending AI suggestions", l.label, l.confirmed, l.suggested)
                })),
            ));
        col = col.push(section(
            "Labels by source",
            Report::LabelsBySource,
            lines(d.labels_by_source.iter().map(|c| format!("{} · {}: {}", c.label, c.source, c.articles))),
        ));
        col = col.push(section(
            "Names appearing together",
            Report::Cooccurrence,
            lines(d.cooccurrence.iter().map(pair_text)),
        ));
        col = col.push(section(
            "Relevance and clickbait",
            Report::Relevance,
            trend_view(&d.relevance, d.bucket_label, true),
        ));
        col = col.push(section(
            "Story links",
            Report::Relationships,
            lines(
                d.relationships
                    .iter()
                    .map(|r| format!("{} · {} · {}: {}", r.kind.replace('_', " "), r.origin, r.status, r.links)),
            ),
        ));
        col = col.push(section(
            "AI usage by model (all time)",
            Report::Usage,
            lines(d.usage.iter().map(|u| {
                format!(
                    "{} {}{} — {} calls, {} in ({} cached), {} out, {}",
                    u.provider,
                    u.server.as_deref().map(|s| format!("{s} ")).unwrap_or_default(),
                    u.model,
                    u.calls,
                    u.input_tokens,
                    u.cached_input_tokens,
                    u.output_tokens,
                    u.cost_microunits.map(|c| format_usd(c.max(0) as u64)).unwrap_or_else(|| "cost unknown".into())
                )
            })),
        ));
        col = col.push(section(
            "AI cost per day",
            Report::Cost,
            lines(d.cost.iter().map(|c| {
                format!(
                    "{} — {} calls, {} tokens, {}",
                    format::local(c.day_start).map(|d| d.strftime("%-d.%-m.%Y").to_string()).unwrap_or_default(),
                    c.calls,
                    c.tokens,
                    c.cost_microunits.map(|v| format_usd(v.max(0) as u64)).unwrap_or_else(|| "cost unknown".into())
                )
            })),
        ));
        scrollable(col).height(Fill).into()
    }
}

fn section<'a>(title: &'a str, report: Report, body: Element<'a, Msg>) -> Element<'a, Msg> {
    column![
        row![
            style::heading(title),
            Space::new().width(Fill),
            style::quiet_button(None, "Export CSV", style::quiet, Some(Msg::Export(report))),
        ]
        .align_y(Center),
        body,
        rule::horizontal(1),
    ]
    .spacing(SPACE[1])
    .into()
}

fn lines<'a>(items: impl Iterator<Item = String>) -> Element<'a, Msg> {
    let mut col = column![].spacing(2);
    let mut any = false;
    for l in items {
        any = true;
        col = col.push(line(l));
    }
    if !any {
        col = col.push(style::note("No data in this period."));
    }
    col.into()
}

fn volume_view(rows: &[VolumeRow]) -> Element<'_, Msg> {
    let mut totals: Vec<(String, i64)> = Vec::new();
    for v in rows {
        match totals.iter_mut().find(|(t, _)| *t == v.feed_title) {
            Some((_, n)) => *n += v.articles,
            None => totals.push((v.feed_title.clone(), v.articles)),
        }
    }
    totals.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let max = totals.first().map_or(1, |(_, n)| *n).max(1);
    let mut col = column![].spacing(SPACE[0]);
    for (title, n) in totals {
        let w = (n as f32 / max as f32 * 320.0).max(2.0);
        col = col.push(
            row![
                line(title).width(240),
                container(Space::new().width(w).height(12)).style(|theme: &iced::Theme| {
                    container::Style::default()
                        .background(crate::style::data_colors(theme).bar)
                        .border(iced::border::rounded(2))
                }),
                line(n.to_string()),
            ]
            .spacing(SPACE[1])
            .align_y(Center),
        );
    }
    if rows.is_empty() {
        col = col.push(style::note("No articles in this period."));
    }
    col.into()
}

/// "Venäjä + Ukraina: 5 articles (2 confirmed)".
fn pair_text(c: &CooccurrenceRow) -> String {
    let noun = if c.articles == 1 { "article" } else { "articles" };
    format!("{} + {}: {} {noun} ({} confirmed)", c.a, c.b, c.articles, c.confirmed)
}

/// Compact trend table: one line per key, counts per bucket in order.
fn trend_view(rows: &[TrendRow], bucket: &str, show_confirmed: bool) -> Element<'static, Msg> {
    let mut keys: Vec<String> = Vec::new();
    for r in rows {
        if !keys.contains(&r.key) {
            keys.push(r.key.clone());
        }
    }
    let mut col = column![].spacing(2);
    for k in keys {
        let series: Vec<String> = rows
            .iter()
            .filter(|r| r.key == k)
            .map(|r| {
                let date =
                    format::local(r.bucket_start).map(|d| d.strftime("%-d.%-m.").to_string()).unwrap_or_default();
                if show_confirmed {
                    format!("{date} {} ({} confirmed)", r.articles, r.confirmed)
                } else {
                    format!("{date} {}", r.articles)
                }
            })
            .collect();
        col = col.push(line(format!("{} — {}", k.replace('_', " "), series.join(" · "))));
    }
    if rows.is_empty() {
        col = col.push(style::note(format!("No data in this period (per {bucket}).")));
    }
    col.into()
}

/// One line of report data.
fn line<'a>(l: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(l).size(SIZE_SMALL).style(style::body)
}

fn iso_day(ts: i64) -> String {
    format::local(ts).map(|d| d.strftime("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// Builds the CSV for one report: (file name part, contents).
fn export(d: &Data, report: Report) -> (&'static str, String) {
    match report {
        Report::Volume => (
            "volume",
            to_csv(
                &["bucket_start", "source", "articles"],
                d.volume
                    .iter()
                    .map(|v| vec![iso_day(v.bucket_start).into(), v.feed_title.clone().into(), v.articles.into()]),
            ),
        ),
        Report::Labels => (
            "labels",
            to_csv(
                &["label", "confirmed", "suggested"],
                d.labels.iter().map(|l| vec![l.label.clone().into(), l.confirmed.into(), l.suggested.into()]),
            ),
        ),
        Report::LabelTrend => (
            "topic-evolution",
            to_csv(
                &["bucket_start", "label", "articles"],
                d.label_trend
                    .iter()
                    .map(|t| vec![iso_day(t.bucket_start).into(), t.key.clone().into(), t.articles.into()]),
            ),
        ),
        Report::LabelsBySource => (
            "labels-by-source",
            to_csv(
                &["label", "source", "articles"],
                d.labels_by_source
                    .iter()
                    .map(|c| vec![c.label.clone().into(), c.source.clone().into(), c.articles.into()]),
            ),
        ),
        Report::Cooccurrence => (
            "entity-cooccurrence",
            to_csv(
                &["entity_a", "entity_b", "articles", "confirmed"],
                d.cooccurrence
                    .iter()
                    .map(|c| vec![c.a.clone().into(), c.b.clone().into(), c.articles.into(), c.confirmed.into()]),
            ),
        ),
        Report::Relevance => (
            "relevance",
            to_csv(
                &["bucket_start", "class", "articles", "confirmed"],
                d.relevance.iter().map(|t| {
                    vec![iso_day(t.bucket_start).into(), t.key.clone().into(), t.articles.into(), t.confirmed.into()]
                }),
            ),
        ),
        Report::Relationships => (
            "story-links",
            to_csv(
                &["kind", "origin", "status", "links"],
                d.relationships.iter().map(|r| {
                    vec![r.kind.clone().into(), r.origin.clone().into(), r.status.clone().into(), r.links.into()]
                }),
            ),
        ),
        Report::Usage => (
            "ai-usage",
            to_csv(
                &[
                    "provider",
                    "server",
                    "model",
                    "calls",
                    "input_tokens",
                    "cached_input_tokens",
                    "output_tokens",
                    "cost_usd_micro",
                ],
                d.usage.iter().map(|u| {
                    vec![
                        u.provider.clone().into(),
                        u.server.clone().unwrap_or_default().into(),
                        u.model.clone().into(),
                        u.calls.into(),
                        u.input_tokens.into(),
                        u.cached_input_tokens.into(),
                        u.output_tokens.into(),
                        Cell::from(u.cost_microunits),
                    ]
                }),
            ),
        ),
        Report::Cost => (
            "ai-cost-per-day",
            to_csv(
                &["day", "calls", "tokens", "cost_usd_micro"],
                d.cost.iter().map(|c| {
                    vec![iso_day(c.day_start).into(), c.calls.into(), c.tokens.into(), Cell::from(c.cost_microunits)]
                }),
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_says_how_much_is_confirmed() {
        let c =
            |articles, confirmed| CooccurrenceRow { a: "Venäjä".into(), b: "Ukraina".into(), articles, confirmed };
        assert_eq!(pair_text(&c(5, 2)), "Venäjä + Ukraina: 5 articles (2 confirmed)");
        assert_eq!(pair_text(&c(1, 0)), "Venäjä + Ukraina: 1 article (0 confirmed)");
    }
}
