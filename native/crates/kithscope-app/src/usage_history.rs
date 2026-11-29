//! Usage history in inspectors: CPU and memory over the last 1h, 6h or 24h,
//! from a Prometheus the cluster already runs. Each connection looks for one
//! once, off the UI thread, through the API service proxy (Settings ›
//! Connections can turn it off). Without one, or when it fails before
//! answering, inspectors stay exactly as they were; a failure after a chart
//! was shown keeps it and marks it stale.
use crate::presentation::{TextStyle, Typeset, motion};
use crate::{appearance as theme, workspace::State};
use kithscope_kube::{
    Connection,
    history::{HistoryTarget, series},
    metrics::{MetricState, Prometheus, PrometheusRange},
};
use nsh_base::plot::{Curve, PlotAccessibilityValue, PlotMotion, Scale, area, grid, line, plot};
use nsh_core::{
    element::{AdaptiveColor, Easing, RowAccessor, Rows, Spring, Timing},
    prelude::*,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How often a shown history is read again.
const REFRESH: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// Connections whose Prometheus is remembered.
const SOURCES: usize = 16;
/// Histories kept to show at once on return (another range, tab or target).
const CACHED: usize = 6;
/// The chart's height.
const CHART: f32 = 84.;

/// The span a history covers, chosen once for the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Range {
    #[default]
    Hour,
    SixHours,
    Day,
}
impl Range {
    pub(crate) const ALL: [Self; 3] = [Self::Hour, Self::SixHours, Self::Day];
    pub(crate) fn seconds(self) -> i64 {
        match self {
            Self::Hour => 3600,
            Self::SixHours => 6 * 3600,
            Self::Day => 24 * 3600,
        }
    }
    /// 30s, 2m and 5m: at most 289 samples per series.
    pub(crate) fn step(self) -> u64 {
        match self {
            Self::Hour => 30,
            Self::SixHours => 120,
            Self::Day => 300,
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Hour => "1h",
            Self::SixHours => "6h",
            Self::Day => "24h",
        }
    }
}

/// A connection's Prometheus, as far as it is known.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Searching,
    /// Found: its id among the controller's sources and its label.
    Found(u64, String),
    None,
}
#[derive(Clone, Debug, PartialEq)]
struct SourceEntry {
    connection: Arc<str>,
    epoch: u64,
    context: Arc<str>,
    source: Source,
}

/// One target's history in one range.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shown {
    /// Connection id and UID of the original it plots.
    pub key: (Arc<str>, String),
    pub range: Range,
    pub start: f64,
    pub end: f64,
    /// (unix seconds, cores); NaN where Prometheus has no sample.
    pub cpu: Vec<(f64, f64)>,
    /// (unix seconds, bytes).
    pub memory: Vec<(f64, f64)>,
    pub cpu_limit: Option<f64>,
    pub memory_limit: Option<f64>,
    /// The last read failed; the chart is the one before it.
    pub stale: bool,
}

/// What an inspector asks history for: the original on its own connection.
#[derive(Clone)]
pub(crate) struct Request {
    pub connection: Connection,
    pub target: HistoryTarget,
}
impl PartialEq for Request {
    fn eq(&self, other: &Self) -> bool {
        self.connection.id == other.connection.id
            && self.connection.epoch == other.connection.epoch
            && self.target == other.target
    }
}
impl Request {
    fn key(&self) -> (Arc<str>, String) {
        (self.connection.id.clone(), self.target.uid.clone())
    }
}

/// Per session: the chosen range, each connection's Prometheus, a few recent
/// histories, and the generic inspector's reader.
#[derive(Clone, Copy)]
pub(crate) struct Controller {
    pub(crate) range: Signal<Range>,
    sources: Signal<Arc<Vec<SourceEntry>>>,
    found: Stored<Vec<(u64, Prometheus)>>,
    next: Stored<u64>,
    cache: Stored<Vec<Arc<Shown>>>,
    runtime: Stored<tokio::runtime::Handle>,
    owner: Owner,
    /// The generic workflow inspector's history.
    pub(crate) workflow: Reader,
}
impl Controller {
    pub(crate) fn new(runtime: tokio::runtime::Handle) -> Self {
        Self {
            range: signal(Range::default()),
            sources: signal(Arc::new(Vec::new())),
            found: stored(Vec::new()),
            next: stored(1),
            cache: stored(Vec::new()),
            runtime: stored(runtime),
            owner: Owner::current(),
            workflow: Reader::new(),
        }
    }
    fn source(self, connection: &Connection) -> Option<Source> {
        self.sources.with(|all| {
            all.iter()
                .find(|e| e.connection == connection.id && e.epoch == connection.epoch)
                .map(|e| e.source.clone())
        })
    }
    /// The Prometheus found for `context`'s latest connection: its label, or
    /// "None found"; nothing while it is looked for or before it is needed.
    pub(crate) fn label(self, context: &str) -> Option<String> {
        self.sources.with(|all| {
            all.iter()
                .rev()
                .find(|e| &*e.context == context)
                .and_then(|e| match &e.source {
                    Source::Found(_, label) => Some(label.clone()),
                    Source::None => Some("None found".into()),
                    Source::Searching => None,
                })
        })
    }
    fn set_source(self, connection: &Connection, source: Source) {
        let mut all = (*self.sources.get_untracked()).clone();
        all.retain(|e| e.connection != connection.id);
        all.push(SourceEntry {
            connection: connection.id.clone(),
            epoch: connection.epoch,
            context: connection.context.clone(),
            source,
        });
        let excess = all.len().saturating_sub(SOURCES);
        all.drain(..excess);
        let live: Vec<u64> = all
            .iter()
            .filter_map(|e| match e.source {
                Source::Found(id, _) => Some(id),
                _ => None,
            })
            .collect();
        self.found.with(|f| f.retain(|(id, _)| live.contains(id)));
        self.sources.set(Arc::new(all));
    }
    /// Looks for `connection`'s Prometheus once, on the worker runtime; the
    /// readers that need it follow the answer.
    fn detect(self, connection: Connection) {
        if untracked(|| self.source(&connection)).is_some() {
            return;
        }
        self.set_source(&connection, Source::Searching);
        let runtime = self.runtime.get();
        self.owner.run(|| {
            spawn(async move {
                let probe = connection.clone();
                let answer = runtime
                    .spawn(async move { probe.detect_prometheus().await })
                    .await;
                let source = match answer {
                    Ok(Ok(Some(found))) => {
                        let id = self.next.get();
                        self.next.replace(id + 1);
                        let label = found.label();
                        self.found.with(|f| f.push((id, found.source)));
                        Source::Found(id, label)
                    }
                    _ => Source::None,
                };
                self.set_source(&connection, source);
            });
        });
    }
    fn prometheus(self, id: u64) -> Option<Prometheus> {
        self.found
            .with(|f| f.iter().find(|(i, _)| *i == id).map(|(_, p)| p.clone()))
    }
    fn cached(self, key: &(Arc<str>, String), range: Range) -> Option<Arc<Shown>> {
        self.cache.with(|c| {
            c.iter()
                .rev()
                .find(|s| s.key == *key && s.range == range)
                .cloned()
        })
    }
    fn remember(self, shown: Arc<Shown>) {
        self.cache.with(|c| {
            c.retain(|s| !(s.key == shown.key && s.range == shown.range));
            c.push(shown);
            let excess = c.len().saturating_sub(CACHED);
            c.drain(..excess);
        });
    }
}

/// Usage history is turned off for the saved connection `connection` came
/// from (Settings › Connections).
fn off(c: State, connection: &Connection) -> bool {
    let live = c.kube_service.with(|s| s.connection_config());
    c.connections.with(|catalog| {
        let same = |e: &&crate::connections::Entry| e.context == *connection.context;
        live.filter(|l| l.context == *connection.context)
            .and_then(|l| {
                catalog
                    .entries
                    .iter()
                    .filter(same)
                    .find(|e| std::path::Path::new(&e.path) == l.path)
            })
            .or_else(|| catalog.entries.iter().find(same))
            .is_some_and(|e| e.history_off)
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Reads one inspector's history: at most one query pair in flight, ended
/// when the target, range or connection changes or the inspector goes.
#[derive(Clone, Copy)]
pub(crate) struct Reader {
    pub(crate) shown: Signal<Option<Arc<Shown>>>,
}
impl Reader {
    pub(crate) fn new() -> Self {
        Self {
            shown: signal(None),
        }
    }
    /// Follows `request` while the current owner lives.
    pub(crate) fn follow(self, c: State, request: impl Fn() -> Option<Request> + 'static) {
        let controller = c.history;
        let shown = self.shown;
        let request = computed(request);
        let disabled =
            computed(move || request.with(|r| r.as_ref().is_some_and(|r| off(c, &r.connection))));
        let source = computed(move || {
            request.with(|r| r.as_ref().and_then(|r| controller.source(&r.connection)))
        });
        // Each run supersedes the last: an answer for an earlier target, range
        // or connection is never applied.
        let generation = Rc::new(Cell::new(0u64));
        effect(move || {
            let mine = generation.get().wrapping_add(1);
            generation.set(mine);
            let range = controller.range.get();
            let Some(request) = request.get() else {
                shown.set(None);
                return;
            };
            if disabled.get() {
                shown.set(None);
                return;
            }
            let key = request.key();
            // Another target's chart goes at once; this target's stays while
            // another range loads, unless that range was read before.
            match controller.cached(&key, range) {
                Some(cached) => shown.set(Some(cached)),
                None if shown.with_untracked(|s| s.as_ref().is_some_and(|s| s.key != key)) => {
                    shown.set(None)
                }
                None => {}
            }
            let id = match source.get() {
                None => {
                    controller.detect(request.connection.clone());
                    return;
                }
                Some(Source::Searching) => return,
                Some(Source::None) => {
                    shown.set(None);
                    return;
                }
                Some(Source::Found(id, _)) => id,
            };
            let Some(prometheus) = controller.prometheus(id) else {
                return;
            };
            let abort = Rc::new(Cell::new(None::<tokio::task::AbortHandle>));
            {
                let abort = abort.clone();
                cleanup(move || {
                    if let Some(task) = abort.take() {
                        task.abort();
                    }
                });
            }
            let runtime = controller.runtime.get();
            let generation = generation.clone();
            spawn(async move {
                loop {
                    let (connection, target, source) = (
                        request.connection.clone(),
                        request.target.clone(),
                        prometheus.clone(),
                    );
                    let task = runtime.spawn(async move {
                        let Some(plan) = connection.history_plan(&target).await? else {
                            return Ok(None);
                        };
                        let (cpu, memory) = plan.subject.expressions();
                        let end = now();
                        let start = end - range.seconds();
                        let query = |expression| PrometheusRange {
                            expression,
                            start,
                            end,
                            step_seconds: range.step(),
                        };
                        let (cpu, memory) = (query(cpu), query(memory));
                        let (cpu, memory) =
                            tokio::join!(source.query_range(&cpu), source.query_range(&memory));
                        Ok::<_, kithscope_kube::Error>(Some((plan, cpu?, memory?, start, end)))
                    });
                    abort.set(Some(task.abort_handle()));
                    let answer = task.await;
                    abort.set(None);
                    if generation.get() != mine {
                        return;
                    }
                    match answer {
                        Ok(Ok(Some((plan, cpu, memory, start, end))))
                            if cpu.state == MetricState::Available
                                || memory.state == MetricState::Available =>
                        {
                            let next = Arc::new(Shown {
                                key: key.clone(),
                                range,
                                start: start as f64,
                                end: end as f64,
                                cpu: series(&cpu),
                                memory: series(&memory),
                                cpu_limit: plan.cpu_limit,
                                memory_limit: plan.memory_limit,
                                stale: false,
                            });
                            controller.remember(next.clone());
                            shown.try_set(Some(next));
                        }
                        Ok(Ok(None)) => {
                            shown.try_set(None);
                        }
                        // A failed read keeps what is shown, marked stale.
                        _ => {
                            if let Some(last) = shown
                                .try_get()
                                .flatten()
                                .filter(|s| s.key == key && !s.stale)
                            {
                                shown.try_set(Some(Arc::new(Shown {
                                    stale: true,
                                    ..(*last).clone()
                                })));
                            }
                        }
                    }
                    timer(REFRESH).await;
                    if generation.get() != mine {
                        return;
                    }
                }
            });
        });
    }
}

fn milli(cores: f64) -> u32 {
    (cores * 1000.).round().clamp(0., u32::MAX as f64) as u32
}
fn mib(bytes: f64) -> u32 {
    (bytes / 1_048_576.).round().clamp(0., u32::MAX as f64) as u32
}
pub(crate) fn cpu(cores: f64) -> String {
    crate::workspace::cpu_text(milli(cores))
}
pub(crate) fn memory(bytes: f64) -> String {
    crate::workspace::memory_text(mib(bytes))
}
/// `14:05` in local time, or `Mon 14:05` with its day.
fn clock(seconds: f64, day: bool) -> String {
    jiff::Timestamp::from_second(seconds as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime(if day { "%a %H:%M" } else { "%H:%M" })
                .to_string()
        })
        .unwrap_or_default()
}
/// The highest finite value.
fn peak(points: &[(f64, f64)]) -> Option<f64> {
    points
        .iter()
        .map(|(_, v)| *v)
        .filter(|v| v.is_finite())
        .reduce(f64::max)
}
/// The last finite value.
fn last(points: &[(f64, f64)]) -> Option<f64> {
    points.iter().rev().map(|(_, v)| *v).find(|v| v.is_finite())
}
/// Memory's colour: the blue `code` role, or the primary at another shade
/// where a theme's `code` is its primary's hue.
fn memory_color() -> AdaptiveColor {
    let (primary, code) = (theme::primary(), theme::code());
    let near = |a: f32, b: f32| (a - b).abs().min(1. - (a - b).abs()) < 0.06;
    if near(primary.light.h, code.light.h) {
        primary.map(|c| nsh_core::Hsla {
            l: if c.l > 0.5 { c.l - 0.22 } else { c.l + 0.22 },
            ..c
        })
    } else {
        code
    }
}

/// The "Usage" heading, "· stale" after a failed read, and the range control.
fn heading(controller: Controller, shown: Signal<Option<Arc<Shown>>>) -> impl IntoElement {
    use nsh_base::{radio, radio_group};
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .min_h(px(24.))
        .child(
            text("Usage")
                .typeset(TextStyle::Section)
                .text_color(theme::text),
        )
        .child(dynamic(move || {
            shown
                .with(|s| s.as_ref().is_some_and(|s| s.stale))
                .then(|| {
                    text("· stale")
                        .typeset(TextStyle::Caption)
                        .text_color(theme::warning)
                })
        }))
        .child(view().flex_1())
        .child(
            view().label("Usage range").child(
                radio_group()
                    .flex_row()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(px(7.))
                    .bg(theme::surface)
                    .border_1()
                    .border_color(theme::line)
                    .children(Range::ALL.into_iter().map(move |range| {
                        let chosen = move || controller.range.get() == range;
                        radio()
                            .accessibility_label(format!("Usage range {}", range.label()))
                            .checked(chosen)
                            .app_class(crate::presentation::control_class)
                            .h(px(20.))
                            .px(px(8.))
                            .rounded(px(5.))
                            .bg(move || {
                                if chosen() {
                                    theme::raised()
                                } else {
                                    rgba(0).into()
                                }
                            })
                            .border_1()
                            .border_color(move || {
                                if chosen() {
                                    theme::line()
                                } else {
                                    rgba(0).into()
                                }
                            })
                            .text_color(move || {
                                if chosen() {
                                    theme::text()
                                } else {
                                    theme::muted()
                                }
                            })
                            .on_change(move |_: &bool| controller.range.set(range))
                            .child(text(range.label()).typeset(TextStyle::Meta).tabular_nums())
                    })),
            ),
        )
}

/// What one chart plots of a history.
#[derive(Clone, Copy)]
struct Measure {
    name: &'static str,
    points: fn(&Shown) -> &[(f64, f64)],
    limit: fn(&Shown) -> Option<f64>,
    format: fn(f64) -> String,
    color: fn() -> AdaptiveColor,
}

/// One compact chart: its header line, then a line over a 14% area with a
/// dashed rule at the limit, the top value and the range's ends.
fn chart(
    measure: Measure,
    shown: Signal<Option<Arc<Shown>>>,
    now: impl Fn() -> Option<f64> + Copy + 'static,
) -> impl IntoElement {
    let hovered = signal(None::<u32>);
    let points = move || {
        shown.with(|s| {
            s.as_ref()
                .map_or_else(Vec::new, |s| (measure.points)(s).to_vec())
        })
    };
    let limit = move || shown.with(|s| s.as_ref().and_then(|s| (measure.limit)(s)));
    let span = move || shown.with(|s| s.as_ref().map_or((0., 1.), |s| (s.start, s.end)));
    // A day's ends name their days.
    let day = move || shown.with(|s| s.as_ref().is_some_and(|s| s.range == Range::Day));
    let current = move || now().or_else(|| last(&points()));
    // The scale's top: room above the peak, the limit and the current value.
    let top = move || {
        let points = points();
        [peak(&points), limit(), current()]
            .into_iter()
            .flatten()
            .fold(0., f64::max)
            .max(f64::MIN_POSITIVE)
            * 1.15
    };
    let reading = move || match hovered
        .get()
        .and_then(|i| points().get(i as usize).copied())
    {
        Some((at, value)) if value.is_finite() => {
            format!("{} at {}", (measure.format)(value), clock(at, day()))
        }
        Some((at, _)) => format!("— at {}", clock(at, day())),
        None => current().map_or_else(|| "—".into(), |v| format!("{} now", (measure.format)(v))),
    };
    let summary = move || {
        let mut parts = Vec::new();
        if let Some(limit) = limit() {
            parts.push(format!("limit {}", (measure.format)(limit)));
        }
        if let Some(peak) = peak(&points()) {
            parts.push(format!("peak {}", (measure.format)(peak)));
        }
        parts.join(" · ")
    };
    let rows = move || {
        let points = points();
        Rows::from_columns(
            points.len(),
            [
                ("t".into(), points.iter().map(|p| p.0).collect()),
                ("v".into(), points.iter().map(|p| p.1).collect()),
            ],
        )
    };
    let dashed = nsh_core::element::Style::default().with(
        nsh_core::StyleKey::StrokeDasharray,
        nsh_core::PropertyValue::Dashes(Some(Arc::from([px(4.), px(3.)]))),
    );
    view()
        .w_full()
        .min_w(px(0.))
        .gap(px(6.))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    text(measure.name)
                        .typeset(TextStyle::Label)
                        .text_color(theme::text),
                )
                .child(
                    text(reading)
                        .typeset(TextStyle::Caption)
                        .text_color(theme::text)
                        .tabular_nums()
                        .selectable(true),
                )
                .child(view().flex_1())
                .child(
                    text(summary)
                        .typeset(TextStyle::Caption)
                        .text_color(theme::muted)
                        .tabular_nums()
                        .min_w(px(0.))
                        .truncate(),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(CHART))
                .child(
                    plot()
                        .data(rows)
                        .x(RowAccessor::key("t"))
                        .y(RowAccessor::key("v"))
                        .x_scale(move || {
                            let (start, end) = span();
                            Some(Scale::Linear {
                                domain: Some([start, end]),
                                reverse: false,
                            })
                        })
                        .y_scale(move || {
                            Some(Scale::Linear {
                                domain: Some([0., top()]),
                                reverse: false,
                            })
                        })
                        .accessibility_label(format!("{} usage history", measure.name))
                        // VoiceOver hears the same reading as the header: the
                        // hovered sample, else the current value.
                        .accessibility_value(move || {
                            let value = hovered
                                .get()
                                .and_then(|i| points().get(i as usize).map(|p| p.1))
                                .or_else(current)
                                .filter(|v| v.is_finite());
                            Some(PlotAccessibilityValue {
                                now: value,
                                text: Some(reading().into()),
                                ..Default::default()
                            })
                        })
                        // New samples and a moved scale glide rather than jump;
                        // the hover fades; the pointer is followed at once.
                        // Reduce Motion shows every change at once.
                        .motion(PlotMotion {
                            update: Some(Timing::new(motion::CHART_MS, Easing::EaseInOut)),
                            enter: Some(Timing::new(motion::MENU_MS, Easing::EaseOut)),
                            exit: Some(Timing::new(motion::EXIT_MS, Easing::EaseIn)),
                            pointer: Some(Spring::new(motion::CHART_MS)),
                            ..Default::default()
                        })
                        .cross_line_class("w-px bg-border")
                        .on_hover_change(move |index: &Option<u32>| hovered.set(*index))
                        .w_full()
                        .h_full()
                        .child(
                            area()
                                .curve(Curve::Linear)
                                .fill_color(move || (measure.color)().opacity(0.14)),
                        )
                        .child(
                            line()
                                .curve(Curve::Linear)
                                .stroke_color(move || (measure.color)())
                                .stroke_width(px(1.5)),
                        )
                        .child(dynamic(move || {
                            limit().map(|limit| {
                                grid()
                                    .y(vec![limit])
                                    .stroke_color(theme::warning)
                                    .inline_style(dashed.clone())
                            })
                        })),
                )
                .child(
                    text(move || (measure.format)(top()))
                        .typeset(TextStyle::Meta)
                        .text_color(theme::muted)
                        .tabular_nums()
                        .absolute()
                        .top(px(0.))
                        .left(px(0.)),
                ),
        )
        .child(
            view()
                .flex_row()
                .child(
                    text(move || clock(span().0, day()))
                        .typeset(TextStyle::Meta)
                        .text_color(theme::muted)
                        .tabular_nums(),
                )
                .child(view().flex_1())
                .child(
                    text(move || clock(span().1, day()))
                        .typeset(TextStyle::Meta)
                        .text_color(theme::muted)
                        .tabular_nums(),
                ),
        )
}

/// The Usage section with its history, while `reader` has one. `now` is the
/// current metrics-server sample (cores, bytes) when known.
pub(crate) fn section(
    c: State,
    reader: Reader,
    now: impl Fn() -> (Option<f64>, Option<f64>) + Copy + 'static,
    margin: f32,
) -> impl IntoElement {
    let shown = reader.shown;
    view()
        .label("Usage history")
        .w_full()
        .min_w(px(0.))
        .gap(px(12.))
        .mb(px(margin))
        .child(heading(c.history, shown))
        .child(chart(
            Measure {
                name: "CPU",
                points: |s| &s.cpu,
                limit: |s| s.cpu_limit,
                format: cpu,
                color: theme::primary,
            },
            shown,
            move || now().0,
        ))
        .child(chart(
            Measure {
                name: "Memory",
                points: |s| &s.memory,
                limit: |s| s.memory_limit,
                format: memory,
                color: memory_color,
            },
            shown,
            move || now().1,
        ))
}

/// Marks the generic inspector's Usage section as shown with its history
/// (adding one when metrics-server reported nothing yet).
pub(crate) fn mark(detail: &mut crate::detail_model::DetailModel, history: bool) {
    if !history {
        return;
    }
    match detail.sections.iter_mut().find(|s| s.title == "Usage") {
        Some(section) => section.history = true,
        None => detail.sections.insert(
            0,
            crate::detail_model::DetailSection {
                title: "Usage".into(),
                history: true,
                ..Default::default()
            },
        ),
    }
}

/// The generic inspector's Usage section once it has a history (TSX shows
/// it in place of the plain Usage facts).
#[component]
pub fn UsageHistory() -> impl IntoElement {
    let (Some(c), Some(workflow)) = (
        use_context::<State>(),
        use_context::<crate::resource_workflow::Controller>(),
    ) else {
        return view().into_element();
    };
    let reader = c.history.workflow;
    let has = computed(move || reader.shown.with(Option::is_some));
    dynamic(move || {
        has.get()
            .then(|| section(c, reader, move || workflow.history_now(), 20.))
    })
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_keep_samples_bounded() {
        for range in Range::ALL {
            assert!(range.seconds() as u64 / range.step() <= 300);
        }
        assert_eq!(Range::SixHours.step(), 120);
        assert_eq!(Range::Day.label(), "24h");
    }

    #[test]
    fn peaks_and_last_values_skip_gaps() {
        let points = [
            (1., 0.2),
            (2., f64::NAN),
            (3., 0.41),
            (4., 0.25),
            (5., f64::NAN),
        ];
        assert_eq!(peak(&points), Some(0.41));
        assert_eq!(last(&points), Some(0.25));
        assert_eq!(cpu(0.41), "410m");
        assert_eq!(memory(1.5 * 1_073_741_824.), "1.5 GiB");
    }
}
