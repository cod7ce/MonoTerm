use crate::session_limits::{MAX_PANES_PER_TAB, MAX_TABS, MAX_TOTAL_PANES};
use crate::{Session, TerminalApp, appearance, layout::Tab};
use gpui::{Context, Window};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::PathBuf,
};

#[derive(Serialize, Deserialize)]
struct Workspace {
    tabs: Vec<Tab>,
    directories: HashMap<usize, PathBuf>,
    sidebar_order: Vec<usize>,
    selected: Option<usize>,
    next_id: usize,
}

impl Workspace {
    fn load() -> io::Result<Self> {
        let bytes = fs::read(appearance::config_directory()?.join("workspace.json"))?;
        serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn save(&self) -> io::Result<()> {
        appearance::write_atomic(
            &appearance::config_directory()?.join("workspace.json"),
            &serde_json::to_vec(self)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        )
    }
}

impl TerminalApp {
    pub(super) fn save_workspace(&self) {
        if self.main_window.is_none() || (!self.tabs.is_empty() && self.sessions.is_empty()) {
            return;
        }
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| !self.follow_controller.is_companion(tab.id))
            .cloned()
            .collect();
        let panes: HashSet<_> = tabs.iter().flat_map(Tab::pane_ids).collect();
        let directories = self
            .sessions
            .iter()
            .filter(|session| panes.contains(&session.id))
            .map(|session| {
                (
                    session.id,
                    session
                        .current_directory()
                        .unwrap_or_else(|| session.directory.clone()),
                )
            })
            .collect();
        let selected = self
            .tabs
            .get(self.active)
            .filter(|tab| !self.follow_controller.is_companion(tab.id))
            .map(|tab| tab.id)
            .or_else(|| tabs.first().map(|tab| tab.id));
        let snapshot = Workspace {
            tabs,
            directories,
            selected,
            sidebar_order: self.sidebar_order.clone(),
            next_id: self.next_id,
        };
        if let Err(error) = snapshot.save() {
            eprintln!("Save terminal workspace: {error}");
        }
    }

    pub(super) fn restore_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = match Workspace::load() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("Load terminal workspace: {error}");
                }
                return;
            }
        };
        let groups: HashSet<_> = self.groups.iter().map(|group| group.id).collect();
        let mut items = groups.clone();
        let mut panes = HashSet::new();
        if snapshot.next_id >= usize::MAX / 2
            || snapshot.tabs.len() > MAX_TABS
            || !snapshot.tabs.iter().all(|tab| {
                tab.id < snapshot.next_id
                    && items.insert(tab.id)
                    && tab.layout.contains(tab.active_pane)
                    && tab.pane_count() <= MAX_PANES_PER_TAB
                    && tab
                        .pane_ids()
                        .into_iter()
                        .all(|id| id < snapshot.next_id && panes.insert(id))
            })
            || panes.len() > MAX_TOTAL_PANES
        {
            eprintln!("Invalid terminal workspace");
            return;
        }
        self.next_id = self.next_id.max(snapshot.next_id);
        self.tabs = snapshot.tabs;
        for tab in &mut self.tabs {
            tab.group = tab.group.filter(|id| groups.contains(id));
            for id in tab.pane_ids() {
                let directory = snapshot
                    .directories
                    .get(&id)
                    .filter(|path| path.is_dir())
                    .cloned()
                    .unwrap_or_else(|| {
                        self.terminal_preferences
                            .startup_directory(None)
                            .map(|(path, _)| path)
                            .unwrap_or_else(|_| self.directory.clone())
                    });
                self.sessions.push(Session::new(
                    id,
                    &self.shell,
                    &directory,
                    self.typography.font(),
                    self.terminal_preferences.scrollback_lines,
                    cx,
                ));
            }
        }
        self.sidebar_order = snapshot
            .sidebar_order
            .into_iter()
            .chain(self.groups.iter().map(|group| group.id))
            .chain(self.tabs.iter().map(|tab| tab.id))
            .filter(|id| items.remove(id))
            .collect();
        let active = self
            .tabs
            .iter()
            .position(|tab| Some(tab.id) == snapshot.selected)
            .unwrap_or(0);
        self.select_content(active, false, window, cx);
    }
}
