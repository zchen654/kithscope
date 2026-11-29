//! A presentation-independent bounded log session. UI routes never own ingestion.
use crate::LogBuffer;
use crate::log_format::{
    DisplayOptions, SearchMatcher, SearchMode, SeverityFilter, Timestamp, parse_line,
    validate_sources,
};

pub(crate) const TIMELINE_BINS: usize = 48;
/// A workload session's distinct Pod sources over its life: Pods that joined
/// and left keep their retained lines' labels. Streaming stays bounded by
/// `MAX_AGGREGATE_STREAMS` separately.
pub const MAX_SESSION_SOURCES: usize = 64;

/// An instant independent of its source's textual UTC offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogInstant {
    pub seconds: i64,
    pub nanos: u32,
}
impl From<&Timestamp> for LogInstant {
    fn from(value: &Timestamp) -> Self {
        Self {
            seconds: value.unix_seconds,
            nanos: value.nanos,
        }
    }
}
impl LogInstant {
    fn epoch_nanos(self) -> i128 {
        i128::from(self.seconds) * 1_000_000_000 + i128::from(self.nanos)
    }
    pub fn timestamp(self) -> Option<Timestamp> {
        let value = chrono::DateTime::<chrono::Utc>::from_timestamp(self.seconds, self.nanos)?;
        Timestamp::parse(&value.to_rfc3339())
    }
    /// RFC 3339 in UTC with every fractional digit, for a log request.
    pub fn rfc3339(self) -> Option<String> {
        let value = chrono::DateTime::<chrono::Utc>::from_timestamp(self.seconds, self.nanos)?;
        Some(value.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
    }
}

/// Counts refer only to retained records accepted by the current filters.
/// Empty/unknown coverage must never look like a quiet interval on the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogTimeline {
    pub first: Option<LogInstant>,
    pub last: Option<LogInstant>,
    pub counts: [u32; TIMELINE_BINS],
    pub timestamped: usize,
    pub unknown: usize,
}
impl Default for LogTimeline {
    fn default() -> Self {
        Self {
            first: None,
            last: None,
            counts: [0; TIMELINE_BINS],
            timestamped: 0,
            unknown: 0,
        }
    }
}
impl LogTimeline {
    pub fn bin_start(&self, index: usize) -> Option<LogInstant> {
        if index >= TIMELINE_BINS {
            return None;
        }
        let first = self.first?.epoch_nanos();
        let last = self.last?.epoch_nanos();
        let value = first
            + ((last - first + 1) * index as i128 + TIMELINE_BINS as i128 - 1)
                / TIMELINE_BINS as i128;
        Some(LogInstant {
            seconds: value.div_euclid(1_000_000_000) as i64,
            nanos: value.rem_euclid(1_000_000_000) as u32,
        })
    }
}

/// One UTF-8-safe query limit shared by controls and the retained-buffer search.
pub fn bounded_query(text: &str) -> &str {
    &text[..text.floor_char_boundary(1024)]
}

/// Immutable export payload for one retained buffer, captured by its worker.
/// The UI moves this value; it never clones or searches its log data.
pub struct ExportSnapshot {
    pub context: String,
    pub lines: Vec<String>,
    /// Empty for a single source. Aggregation labels remain separate from raw bytes.
    pub source_labels: Vec<String>,
    pub line_sources: Vec<usize>,
    pub evicted: u64,
    pub truncated: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub connection: String,
    pub epoch: u64,
    pub namespace: String,
    pub pod: String,
    pub uid: String,
    pub container: String,
    pub previous: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamState {
    Connecting,
    Streaming,
    Ended,
    Stopped,
    Error(String),
}

pub struct Session {
    target: Target,
    pub buffer: LogBuffer,
    pub state: StreamState,
    pub follow: bool,
    pub wrap: bool,
    search: SearchMatcher,
    severity: SeverityFilter,
    pub display_options: DisplayOptions,
    pub search_error: Option<String>,
    pub navigation_notice: Option<String>,
    pub history_limited: bool,
    sources: Vec<Target>,
    /// Per source: hidden by a workload's Pod filter (retained, not shown).
    hidden: Vec<bool>,
    /// Per source: the Pod's tint, a small index the presentation maps to colour.
    tints: Vec<u8>,
    /// Sources are Pods of one workload rather than containers of one Pod.
    workload: bool,
    line_sources: std::collections::BTreeMap<u64, usize>,
    pub anchor: Option<u64>,
    pub selection: Option<(u64, u64)>,
    pub unread: u64,
    pub anchor_evicted: bool,
    generation: u64,
}
impl Session {
    pub fn new(target: Target, generation: u64) -> Self {
        Self {
            sources: vec![target.clone()],
            hidden: vec![false],
            tints: vec![0],
            workload: false,
            line_sources: std::collections::BTreeMap::new(),
            target,
            buffer: LogBuffer::new(20_000, 8 * 1024 * 1024),
            state: StreamState::Connecting,
            follow: true,
            wrap: false,
            search: SearchMatcher::default(),
            severity: SeverityFilter::All,
            display_options: DisplayOptions::default(),
            search_error: None,
            navigation_notice: None,
            history_limited: false,
            anchor: None,
            selection: None,
            unread: 0,
            anchor_evicted: false,
            generation,
        }
    }
    /// A workload session: its identity names the workload (name and UID in
    /// the Pod fields); Pod sources join with `add_source`.
    pub fn new_workload(target: Target, generation: u64) -> Self {
        let mut session = Self::new(target, generation);
        session.workload = true;
        session.sources.clear();
        session.hidden.clear();
        session.tints.clear();
        session
    }
    pub fn is_workload(&self) -> bool {
        self.workload
    }
    /// Add one Pod of this workload session, or find it. Sources only grow, so
    /// retained lines keep their Pod; the count is bounded.
    pub fn add_source(&mut self, source: Target, tint: u8) -> Result<usize, String> {
        if !self.workload {
            return Err("Only a workload session adds Pod sources".into());
        }
        if source.connection != self.target.connection
            || source.epoch != self.target.epoch
            || source.namespace != self.target.namespace
            || source.previous != self.target.previous
        {
            return Err("Log sources must share one connection, namespace and instance".into());
        }
        if [&source.pod, &source.uid, &source.container]
            .iter()
            .any(|value| value.is_empty())
        {
            return Err("Each log source requires a Pod UID and container".into());
        }
        if let Some(index) = self
            .sources
            .iter()
            .position(|known| known.uid == source.uid && known.container == source.container)
        {
            return Ok(index);
        }
        if self.sources.len() >= MAX_SESSION_SOURCES {
            return Err("This session already holds its maximum number of Pods".into());
        }
        self.sources.push(source);
        self.hidden.push(false);
        self.tints.push(tint);
        Ok(self.sources.len() - 1)
    }
    pub fn set_source_hidden(&mut self, index: usize, hidden: bool) {
        if let Some(value) = self.hidden.get_mut(index) {
            *value = hidden;
        }
    }
    pub fn source_tint(&self, index: usize) -> u8 {
        self.tints.get(index).copied().unwrap_or(0)
    }
    /// Whether a retained record's source is shown (a workload's Pod filter).
    pub(crate) fn record_visible(&self, id: u64) -> bool {
        !self
            .hidden
            .get(self.source_index(id))
            .copied()
            .unwrap_or(false)
    }
    /// Search, level and source filters together, for one retained record.
    pub fn matches_record(&self, id: u64, raw: &str) -> bool {
        self.record_visible(id) && self.matches_line(raw)
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn search(&self) -> &str {
        self.search.query()
    }
    /// Bound retained search input, including a multi-byte boundary.
    pub fn set_search(&mut self, text: &str) {
        self.search = SearchMatcher::literal(text);
        self.search_error = None;
    }
    /// Invalid expressions leave the prior valid search/filter intact.
    pub fn set_search_options(
        &mut self,
        text: &str,
        mode: SearchMode,
        severity: SeverityFilter,
    ) -> Result<(), String> {
        let matcher = SearchMatcher::new(text, mode).inspect_err(|error| {
            self.search_error = Some(error.clone());
        })?;
        self.search_error = None;
        self.search = matcher;
        self.severity = severity;
        Ok(())
    }
    pub fn search_mode(&self) -> SearchMode {
        self.search.mode()
    }
    pub fn severity_filter(&self) -> SeverityFilter {
        self.severity
    }
    pub fn search_matcher(&self) -> &SearchMatcher {
        &self.search
    }
    pub(crate) fn matches_line(&self, raw: &str) -> bool {
        self.search.is_match(raw)
            && (self.severity == SeverityFilter::All
                || self.severity.accepts(parse_line(raw).severity))
    }

    /// Find the first matching instant at/after the request, not the first
    /// arrival. Equal timestamps use retained identity as their stable tie-break.
    /// A miss leaves reading position, selection and follow state untouched.
    pub fn jump_to_time(&mut self, requested: &Timestamp) -> Option<u64> {
        let requested = LogInstant::from(requested);
        let found = self
            .buffer
            .lines
            .iter()
            .filter_map(|(id, raw)| {
                if !self.matches_record(*id, raw) {
                    return None;
                }
                let instant = LogInstant::from(&parse_line(raw).timestamp?);
                (instant >= requested).then_some((instant, *id))
            })
            .min()?;
        self.pause_follow();
        self.selection = None;
        self.anchor = Some(found.1);
        self.anchor_evicted = false;
        Some(found.1)
    }

    /// Worker-only bounded aggregation. It deliberately includes retained data
    /// outside the displayed page and never infers a timestamp for unknown text.
    pub fn timeline(&self) -> LogTimeline {
        let mut summary = LogTimeline::default();
        let instants = self
            .buffer
            .lines
            .iter()
            .filter(|(id, raw)| self.matches_record(*id, raw))
            .filter_map(|(_, raw)| {
                let Some(stamp) = parse_line(raw).timestamp else {
                    summary.unknown += 1;
                    return None;
                };
                Some(LogInstant::from(&stamp))
            })
            .collect::<Vec<_>>();
        summary.first = instants.iter().min().copied();
        summary.last = instants.iter().max().copied();
        summary.timestamped = instants.len();
        if let (Some(first), Some(last)) = (summary.first, summary.last) {
            let origin = first.epoch_nanos();
            // Inclusive upper endpoint. i128 handles the entire validated date range.
            let width = last.epoch_nanos() - origin + 1;
            for instant in instants {
                let bin =
                    ((instant.epoch_nanos() - origin) * TIMELINE_BINS as i128 / width) as usize;
                summary.counts[bin.min(TIMELINE_BINS - 1)] += 1;
            }
        }
        summary
    }
    pub fn sources(&self) -> &[Target] {
        &self.sources
    }
    pub fn source_index(&self, id: u64) -> usize {
        self.line_sources.get(&id).copied().unwrap_or(0)
    }
    /// Configure only a fresh buffer; a source change creates a new session.
    pub fn configure_sources(&mut self, sources: Vec<Target>) -> Result<(), String> {
        validate_sources(&sources)?;
        if self.workload
            || !self.buffer.lines.is_empty()
            || sources.first() != Some(&self.target)
            || sources.iter().any(|source| {
                source.pod != self.target.pod
                    || source.uid != self.target.uid
                    || source.previous != self.target.previous
            })
        {
            return Err("Aggregation must retain the original Pod UID and instance".into());
        }
        self.hidden = vec![false; sources.len()];
        self.tints = (0..sources.len()).map(|index| index as u8).collect();
        self.sources = sources;
        Ok(())
    }
    pub fn pause_follow(&mut self) {
        self.follow = false;
    }
    pub fn jump_to_latest(&mut self) {
        self.follow = true;
        self.anchor = self.buffer.lines.back().map(|(id, _)| *id);
        self.unread = 0;
        self.anchor_evicted = false;
    }
    pub fn stop(&mut self) {
        self.state = StreamState::Stopped;
        // Invalidates callbacks already queued by the transport owner.
        self.generation = self.generation.wrapping_add(1);
    }
    /// Whether ingestion has finished: stopped, ended or failed.
    pub fn finished(&self) -> bool {
        matches!(
            self.state,
            StreamState::Stopped | StreamState::Ended | StreamState::Error(_)
        )
    }
    /// Continue a stopped, ended or failed session in place. The buffer,
    /// search, follow and selection stay; anything still queued for the
    /// earlier streams is refused. Returns the generation new streams use.
    pub fn resume(&mut self) -> Option<u64> {
        if !self.finished() {
            return None;
        }
        self.state = StreamState::Connecting;
        self.generation = self.generation.wrapping_add(1);
        Some(self.generation)
    }
    pub fn ingest(&mut self, target: &Target, generation: u64, line: String) -> bool {
        let Some(source) = self.sources.iter().position(|source| source == target) else {
            return false;
        };
        if self.generation != generation || self.finished() {
            return false;
        }
        self.state = StreamState::Streaming;
        self.buffer.push(line);
        if (self.sources.len() > 1 || self.workload)
            && let Some((id, _)) = self.buffer.lines.back()
        {
            self.line_sources.insert(*id, source);
        }
        if self.follow {
            self.jump_to_latest();
        } else {
            self.unread = self.unread.saturating_add(1);
        }
        if let Some((first, _)) = self.buffer.lines.front() {
            while self
                .line_sources
                .first_key_value()
                .is_some_and(|(id, _)| id < first)
            {
                self.line_sources.pop_first();
            }
            if self.anchor.is_some_and(|anchor| anchor < *first) {
                self.anchor = Some(*first);
                self.anchor_evicted = true;
            }
            if self
                .selection
                .is_some_and(|(start, end)| start < *first || end < *first)
            {
                self.selection = None;
            }
        }
        true
    }
    /// Search scans retained data only; output pages are bounded, with stable line IDs.
    #[cfg(test)]
    pub(crate) fn matching_lines(&self, after: Option<u64>, limit: usize) -> Vec<(u64, &str)> {
        self.buffer
            .lines
            .iter()
            .filter(|(id, line)| after.is_none_or(|a| *id > a) && self.matches_record(*id, line))
            .take(limit.min(500))
            .map(|(id, line)| (*id, line.as_str()))
            .collect()
    }
    /// Export directly to a writer; never constructs a second full buffer.
    pub fn export(&self, writer: &mut impl std::io::Write) -> std::io::Result<()> {
        writeln!(
            writer,
            "# Retained log buffer only; {} earlier lines evicted; {} lines truncated",
            self.buffer.evicted, self.buffer.truncated
        )?;
        for (id, line) in &self.buffer.lines {
            if self.sources.len() > 1 || self.workload {
                let source = crate::log_format::source_label(&self.sources[self.source_index(*id)]);
                writeln!(writer, "[{source}] {line}")?;
            } else {
                writeln!(writer, "{line}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> Target {
        Target {
            connection: "explicit-file#context".into(),
            epoch: 7,
            namespace: "lab".into(),
            pod: "sample".into(),
            uid: "uid-1".into(),
            container: "main".into(),
            previous: false,
        }
    }
    #[test]
    fn replacement_epoch_and_stopped_stream_cannot_append() {
        let t = target();
        let mut s = Session::new(t.clone(), 1);
        let mut replaced = t.clone();
        replaced.uid = "uid-2".into();
        assert!(!s.ingest(&replaced, 1, "wrong pod".into()));
        replaced = t.clone();
        replaced.epoch += 1;
        assert!(!s.ingest(&replaced, 1, "wrong connection".into()));
        assert!(!s.ingest(&t, 0, "late request".into()));
        s.ingest(&t, 1, "retained".into());
        s.stop();
        assert!(!s.ingest(&t, 1, "late stopped".into()));
        assert_eq!(s.buffer.lines.len(), 1);
    }
    #[test]
    fn resuming_keeps_the_buffer_and_refuses_the_earlier_generation() {
        let t = target();
        let mut s = Session::new(t.clone(), 1);
        assert_eq!(s.resume(), None, "a running session has nothing to resume");
        assert!(s.ingest(&t, 1, "kept".into()));
        s.set_search("kept");
        s.pause_follow();
        s.stop();
        let generation = s.resume().unwrap();
        assert_eq!(s.state, StreamState::Connecting);
        assert!(!s.ingest(&t, 1, "late from the first stream".into()));
        assert!(!s.ingest(&t, 2, "late from the stopped generation".into()));
        assert!(s.ingest(&t, generation, "new".into()));
        assert_eq!(s.buffer.lines.len(), 2);
        assert_eq!((s.search(), s.follow), ("kept", false));
        s.state = StreamState::Error("gone".into());
        assert_eq!(s.resume(), Some(generation + 1));
    }

    #[test]
    fn instants_format_for_a_request_with_their_fraction() {
        let at = LogInstant {
            seconds: 1_794_966_129,
            nanos: 120_000_000,
        };
        assert_eq!(at.rfc3339().unwrap(), "2026-11-18T01:42:09.120Z");
        assert_eq!(
            LogInstant::from(&Timestamp::parse(&at.rfc3339().unwrap()).unwrap()),
            at
        );
    }

    #[test]
    fn multibyte_query_control_and_search_use_the_same_visible_prefix() {
        let input = format!("{}{}", "a".repeat(1000), "界".repeat(20));
        let visible = bounded_query(&input);
        let expected = format!("{}{}", "a".repeat(1000), "界".repeat(8));
        assert_eq!(visible, expected);
        let t = target();
        let mut session = Session::new(t.clone(), 1);
        session.ingest(&t, 1, format!("prefix {expected} suffix"));
        session.set_search(&input);
        assert_eq!(session.search(), visible);
        assert_eq!(session.matching_lines(None, 100).len(), 1);
    }

    #[test]
    fn invalid_regex_preserves_prior_filter_and_raw_export() {
        use crate::log_format::{SearchMode, Severity, SeverityFilter};
        let t = target();
        let mut session = Session::new(t.clone(), 1);
        session.ingest(&t, 1, "INFO healthy".into());
        session.ingest(&t, 1, "ERROR failed 42".into());
        session.ingest(&t, 1, "unknown failed 42".into());
        session
            .set_search_options(
                r"failed \d+",
                SearchMode::Regex,
                SeverityFilter::AtLeast(Severity::Warn),
            )
            .unwrap();
        assert_eq!(session.matching_lines(None, 500), [(2, "ERROR failed 42")]);
        assert!(
            session
                .set_search_options("[", SearchMode::Regex, SeverityFilter::All)
                .is_err()
        );
        assert_eq!(session.search(), r"failed \d+");
        assert_eq!(session.matching_lines(None, 500), [(2, "ERROR failed 42")]);
        let mut raw = Vec::new();
        session.export(&mut raw).unwrap();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("INFO healthy"));
        assert!(raw.contains("unknown failed 42"));
        session
            .set_search_options("", SearchMode::Literal, SeverityFilter::Unknown)
            .unwrap();
        assert_eq!(
            session.matching_lines(None, 500),
            [(3, "unknown failed 42")]
        );
    }

    #[test]
    fn time_jump_uses_instants_filters_and_stable_ids_without_rewriting_export() {
        let t = target();
        let mut s = Session::new(t.clone(), 7);
        for line in [
            "2026-11-12T08:00:04Z INFO later arrival first",
            "2026-11-12T16:00:02.001+08:00 ERROR incident 界",
            "2026-11-12T08:00:02.001Z ERROR equal instant",
            "INFO no clock",
            "2026-11-12T08:00:01Z INFO earlier arrival last",
        ] {
            assert!(s.ingest(&t, 7, line.into()));
        }
        let requested = Timestamp::parse("2026-11-12T08:00:02Z").unwrap();
        assert_eq!(s.jump_to_time(&requested), Some(2));
        assert_eq!(s.anchor, Some(2));
        assert!(!s.follow);
        s.set_search_options(
            "",
            SearchMode::Literal,
            SeverityFilter::Only(crate::log_format::Severity::Info),
        )
        .unwrap();
        assert_eq!(s.jump_to_time(&requested), Some(1));
        s.selection = Some((1, 1));
        let missing = Timestamp::parse("2026-11-13T00:00:00Z").unwrap();
        assert_eq!(s.jump_to_time(&missing), None);
        assert_eq!(s.anchor, Some(1));
        assert_eq!(s.selection, Some((1, 1)));
        let mut raw = Vec::new();
        s.export(&mut raw).unwrap();
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("2026-11-12T16:00:02.001+08:00 ERROR incident 界"));
        assert!(raw.contains("INFO no clock"));
    }

    #[test]
    fn timeline_counts_loaded_matching_records_and_unknowns_across_the_full_buffer() {
        let t = target();
        let mut s = Session::new(t.clone(), 1);
        for i in 0..120 {
            let raw = if i % 4 == 0 {
                "ERROR no clock".into()
            } else {
                format!("2026-11-12T08:{:02}:{:02}Z ERROR incident", i / 60, i % 60)
            };
            s.ingest(&t, 1, raw);
        }
        let timeline = s.timeline();
        assert_eq!(timeline.timestamped, 90);
        assert_eq!(timeline.unknown, 30);
        assert_eq!(timeline.counts.iter().sum::<u32>(), 90);
        assert!(timeline.first < timeline.last);
        s.set_search("no clock");
        let unknown = s.timeline();
        assert_eq!(unknown.timestamped, 0);
        assert_eq!(unknown.unknown, 30);
        assert_eq!((unknown.first, unknown.last), (None, None));
        assert_eq!(unknown.counts, [0; TIMELINE_BINS]);
        s.set_search("absent");
        assert_eq!(s.timeline(), LogTimeline::default());
    }

    #[test]
    fn timeline_handles_equal_instants_pre_epoch_and_evicted_history() {
        let t = target();
        let mut s = Session::new(t.clone(), 1);
        s.buffer = LogBuffer::new(2, 4096);
        s.ingest(&t, 1, "1900-01-01T00:00:00Z ERROR evicted".into());
        s.ingest(&t, 1, "1969-12-31T23:59:59.999999999Z ERROR first".into());
        s.ingest(
            &t,
            1,
            "1970-01-01T07:59:59.999999999+08:00 ERROR second".into(),
        );
        let summary = s.timeline();
        assert_eq!(s.buffer.evicted, 1);
        assert_eq!(summary.first, summary.last);
        assert_eq!(summary.timestamped, 2);
        assert_eq!(summary.counts[0], 2);
        assert_eq!(summary.counts.iter().sum::<u32>(), 2);
    }

    #[test]
    fn eviction_discloses_lost_anchor_and_clears_invalid_selection() {
        let t = target();
        let mut s = Session::new(t.clone(), 1);
        s.buffer = LogBuffer::new(2, 20);
        s.ingest(&t, 1, "one".into());
        s.pause_follow();
        s.selection = Some((1, 1));
        s.ingest(&t, 1, "two".into());
        s.ingest(&t, 1, "three".into());
        assert_eq!(s.anchor, Some(2));
        assert!(s.anchor_evicted);
        assert_eq!(s.selection, None);
        s.set_search("t");
        assert_eq!(s.matching_lines(None, 900).len(), 2);
        let mut out = Vec::new();
        s.export(&mut out).unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("1 earlier lines evicted")
        );
        s.jump_to_latest();
        assert_eq!(s.unread, 0);
        assert!(!s.anchor_evicted);
    }

    #[test]
    fn workload_sources_grow_bounded_filter_without_dropping_and_label_exports() {
        let pod_session = target();
        let mut single = Session::new(pod_session.clone(), 1);
        assert!(single.add_source(pod_session.clone(), 0).is_err());
        let mut s = Session::new_workload(
            Target {
                pod: "api".into(),
                uid: "deployment-uid".into(),
                ..pod_session.clone()
            },
            4,
        );
        let pod = |index: usize| Target {
            pod: format!("api-{index}"),
            uid: format!("pod-{index}"),
            ..pod_session.clone()
        };
        assert_eq!(s.add_source(pod(0), 0), Ok(0));
        assert!(s.ingest(&pod(0), 4, "first".into()));
        // A single Pod's export still names it.
        let mut out = Vec::new();
        s.export(&mut out).unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("[api-0/main] first")
        );
        assert_eq!(s.add_source(pod(1), 1), Ok(1));
        assert!(s.ingest(&pod(1), 4, "second".into()));
        s.set_source_hidden(0, true);
        let shown: Vec<_> = s
            .matching_lines(None, 10)
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(shown, vec!["second"]);
        assert_eq!(s.buffer.lines.len(), 2);
        assert_eq!(s.source_tint(1), 1);
        for index in 2..MAX_SESSION_SOURCES {
            assert!(s.add_source(pod(index), 0).is_ok());
        }
        assert!(s.add_source(pod(MAX_SESSION_SOURCES), 0).is_err());
        let mut previous = pod(0);
        previous.previous = true;
        assert!(
            s.add_source(previous, 0).is_err(),
            "one instance per session"
        );
    }
}
