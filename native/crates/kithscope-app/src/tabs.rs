//! Accepted work-tab navigation. Presentation mirrors this owner; stale keys
//! cannot close or select a later tab that happens to have the same label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pods,
    Deployments,
    /// One live log session's reader, by session id; 0 is the Logs page
    /// with no live session (empty, or fixture logs).
    Logs(u64),
    Shell(u32),
    Resource(u32),
}
impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Pods => "Pods",
            Self::Deployments => "Deployments",
            Self::Logs(_) => "Logs",
            Self::Shell(_) => "Shell",
            Self::Resource(_) => "Resource",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u32,
    pub kind: Kind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tabs {
    pub entries: Vec<Tab>,
    pub active: Option<u32>,
    next: u32,
}
impl Default for Tabs {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            active: None,
            next: 1,
        }
    }
}
impl Tabs {
    pub fn open(&mut self, kind: Kind) -> bool {
        if let Some(tab) = self.entries.iter().find(|t| t.kind == kind) {
            self.active = Some(tab.id);
            return true;
        }
        let Some(next) = self.next.checked_add(1) else {
            return false;
        };
        let id = self.next;
        self.next = next;
        self.entries.push(Tab { id, kind });
        self.active = Some(id);
        true
    }
    pub fn kind(&self, id: u32) -> Option<Kind> {
        self.entries.iter().find(|t| t.id == id).map(|t| t.kind)
    }
    pub fn select(&mut self, id: u32) -> bool {
        if self.kind(id).is_none() {
            return false;
        }
        self.active = Some(id);
        true
    }
    pub fn close(&mut self, id: u32) -> bool {
        let Some(index) = self.entries.iter().position(|t| t.id == id) else {
            return false;
        };
        self.entries.remove(index);
        if self.active == Some(id) {
            self.active = self
                .entries
                .iter()
                .skip(index)
                .chain(self.entries[..index].iter().rev())
                // Shell tabs reopen a utility surface; they never replace the
                // underlying browsing destination when another tab closes.
                .find(|t| !matches!(t.kind, Kind::Shell(_)))
                .map(|t| t.id);
        }
        true
    }
    pub fn overview(&mut self) {
        self.active = None;
    }
    pub fn active_kind(&self) -> Option<Kind> {
        self.active.and_then(|id| self.kind(id))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closing_last_tab_returns_to_overview_and_reopening_gets_a_new_key() {
        let mut t = Tabs::default();
        assert!(t.open(Kind::Pods));
        let old = t.active.unwrap();
        assert!(t.close(old));
        assert_eq!(t.active, None);
        assert!(t.entries.is_empty());
        assert!(t.open(Kind::Pods));
        let current = t.active.unwrap();
        assert_ne!(old, current);
        assert!(!t.close(old));
        assert!(!t.select(old));
        assert_eq!(t.active, Some(current));
    }
    #[test]
    fn closing_inactive_tab_keeps_the_current_work_and_overview_keeps_tabs() {
        let mut t = Tabs::default();
        t.open(Kind::Pods);
        let pods = t.active.unwrap();
        t.open(Kind::Logs(1));
        let logs = t.active;
        assert!(t.close(pods));
        assert_eq!(t.active, logs);
        t.overview();
        assert_eq!(t.active, None);
        assert_eq!(t.entries.len(), 1);
        assert!(t.select(logs.unwrap()));
        assert_eq!(t.active_kind(), Some(Kind::Logs(1)));
    }
    #[test]
    fn closing_browsing_tab_does_not_select_a_retained_shell_as_its_page() {
        let mut tabs = Tabs::default();
        tabs.open(Kind::Pods);
        let pods = tabs.active.unwrap();
        tabs.open(Kind::Shell(7));
        tabs.active = Some(pods);
        assert!(tabs.close(pods));
        assert_eq!(tabs.active, None);
        assert_eq!(tabs.entries.len(), 1);
    }
    #[test]
    fn repeated_navigation_reuses_work_and_tab_keys_never_wrap() {
        let mut t = Tabs::default();
        t.open(Kind::Pods);
        let id = t.active;
        for _ in 0..100 {
            t.open(Kind::Pods);
        }
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.active, id);
        t.next = u32::MAX;
        let before = t.clone();
        assert!(!t.open(Kind::Deployments));
        assert_eq!(t, before);
    }
    #[test]
    fn each_log_session_has_its_own_tab_and_closing_one_keeps_the_other() {
        let mut t = Tabs::default();
        t.open(Kind::Pods);
        t.open(Kind::Logs(3));
        let first = t.active.unwrap();
        t.open(Kind::Logs(7));
        let second = t.active.unwrap();
        assert_ne!(first, second);
        assert_eq!(t.entries.len(), 3);
        // Opening a session's tab again selects it.
        t.open(Kind::Logs(3));
        assert_eq!(t.active, Some(first));
        assert!(t.close(first));
        assert_eq!(t.active_kind(), Some(Kind::Logs(7)));
    }
}
