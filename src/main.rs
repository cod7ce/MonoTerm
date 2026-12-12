mod about;
mod appearance;
mod cli_install;
mod companion;
mod control;
mod follow;
mod groups;
mod herdr;
mod herdr_connection;
mod herdr_render;
mod herdr_view;
mod herdr_worktree;
mod layout;
mod locale;
mod pane_editor;
mod process_monitor;
mod pty;
mod session;
mod session_limits;
mod settings;
mod shell_surface;
mod tab_editor;
mod terminal_preferences;
mod text_input;
mod toast;
mod typography;
mod ui;
mod updates;
mod window_chrome;
mod window_preferences;
mod window_style;
mod workspace_state;
mod workspace_theme;

pub(crate) const APP_NAME: &str = "MonoTerm · ONES";

use appearance::{Appearance, Palette};
use gpui::{
    App, Application, Bounds, Context, KeyBinding, Menu, MenuItem, MouseButton, OsAction, Pixels,
    QuitMode, Render, SharedString, Subscription, Task, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, canvas, div, point,
    prelude::*, px, relative, rgb, rgba, size,
};
use gpui_ghostty_terminal::view::{Copy, Paste, SelectAll};
use layout::{Axis, Layout, Tab};
use session::Session;
use session_limits::{
    MAX_PANES_PER_TAB, MAX_TABS, MAX_TOTAL_PANES, PANE_LIMIT_NOTICE, TAB_LIMIT_NOTICE,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use ui::{dot, icon, icon_button};

actions!(
    terminal,
    [
        Quit,
        OpenAbout,
        InstallCli,
        CloseWindow,
        CloseActive,
        ClearTerminal,
        Restart,
        IncreaseFont,
        DecreaseFont,
        ResetFont,
        NewSession,
        CloseSession,
        CloseTab,
        NextSession,
        PreviousSession,
        ToggleSidebar,
        ToggleSettings,
        CustomizeTab,
        RenamePane,
        DismissTabMenu,
        SplitRight,
        SplitDown,
        NextPane,
        PreviousPane,
        NextAgent,
        PreviousAgent,
        TogglePaneZoom,
        ToggleZen,
        ResumeFollow,
        ReturnLocal,
        OpenHerdrWindow
    ]
);

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, gpui::Action)]
#[action(namespace = terminal, no_json)]
struct SelectTab {
    index: usize,
}

use window_chrome::{SHELL_RADIUS, TOOLBAR_CENTER, TOOLBAR_HEIGHT};

struct ApplicationState {
    terminal: gpui::Entity<TerminalApp>,
    about_window: Option<gpui::WindowHandle<about::AboutWindow>>,
}

impl gpui::Global for ApplicationState {}

struct TerminalApp {
    sessions: Vec<Session>,
    tabs: Vec<Tab>,
    groups: Vec<groups::TabGroup>,
    sidebar_order: Vec<usize>,
    sidebar_drop: Option<(usize, std::time::Instant)>,
    control: Option<control::Endpoint>,
    active: usize,
    next_id: usize,
    /// Active pane's starting directory, also used for the default native title.
    directory: PathBuf,
    shell: String,
    font_size: f32,
    typography: typography::Typography,
    terminal_preferences: terminal_preferences::TerminalPreferences,
    window_preferences: window_preferences::WindowPreferences,
    language: locale::Language,
    sidebar: bool,
    sidebar_width: f32,
    resizing_sidebar: bool,
    main_window: Option<gpui::WindowHandle<Self>>,
    settings_window: Option<gpui::WindowHandle<settings::SettingsWindow>>,
    updater: gpui::Entity<updates::Updater>,
    tab_menu: Option<(usize, gpui::Point<Pixels>)>,
    tab_menu_focus: gpui::FocusHandle,
    tab_menu_items: [gpui::FocusHandle; 3],
    tab_editor: Option<gpui::Entity<tab_editor::TabEditor>>,
    tab_editor_subscription: Option<Subscription>,
    pane_editor: Option<(usize, gpui::Entity<pane_editor::PaneEditor>)>,
    pane_editor_subscription: Option<Subscription>,
    zen: bool,
    appearance: Appearance,
    palette: Palette,
    shell_corners: shell_surface::CornerCache,
    toast: gpui::Entity<toast::Toast>,
    split_bounds: HashMap<usize, Bounds<Pixels>>,
    dragging: Option<(usize, Axis)>,
    notice: Option<String>,
    appearance_notice: Option<String>,
    follow_settings: follow::FollowSettings,
    follow_controller: follow::Controller,
    follow_observer: Option<herdr::Client>,
    follow_snapshot: Option<herdr::Snapshot>,
    follow_generation: u64,
    retiring_companions: std::collections::HashSet<usize>,
    herdr_connection: Option<gpui::Entity<herdr_connection::HerdrConnection>>,
    herdr_window: Option<gpui::WindowHandle<herdr_view::HerdrWindow>>,
    follow_status: String,
    root_focus: gpui::FocusHandle,
    _output_task: Task<()>,
    _quit: Subscription,
    _appearance_subscription: Subscription,
}

impl TerminalApp {
    fn new(
        directory: PathBuf,
        awaiting_open_directory: bool,
        explicit_directory: bool,
        terminal_preferences: terminal_preferences::TerminalPreferences,
        terminal_notice: Option<String>,
        layout: (window_preferences::WindowPreferences, Option<String>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::register_main_close(window, cx);
        let output_task = cx.spawn(async move |root, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let Ok(main_window) = root.update(cx, |root, cx| {
                    root.poll_herdr(cx);
                    root.main_window
                }) else {
                    break;
                };
                if let Some(main_window) = main_window {
                    let result = main_window.update(cx, |root, window, cx| {
                        root.pump_follow(window, cx);
                        let mut changed = false;
                        let mut exited = Vec::new();
                        for session in &mut root.sessions {
                            let was_running = session.running;
                            changed |= session.poll(cx);
                            if was_running && !session.running {
                                exited.push(session.id);
                            }
                        }
                        // Only a confirmed child exit closes a pane. Startup and I/O
                        // errors leave it available for inspection or restart.
                        for id in exited {
                            root.remove_pane(id, false, window, cx);
                        }
                        while let Some(request) = root
                            .control
                            .as_ref()
                            .and_then(|endpoint| endpoint.receiver.try_recv().ok())
                        {
                            let reply = root.handle_control(request.command, window, cx);
                            let _ = request.reply.send(reply);
                        }
                        if changed {
                            cx.notify();
                        }
                    });
                    if let Err(error) = result {
                        eprintln!("Poll terminal window: {error}");
                        if root.update(cx, |root, cx| root.close_main(cx)).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let quit = cx.on_app_quit(|root, _| {
            root.save_workspace();
            root.save_window_frames();
            root.sessions.clear();
            std::future::ready(())
        });
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/bin/zsh".into());
        let appearance_subscription = cx.observe_window_appearance(window, |root, window, cx| {
            root.apply_appearance(window, cx, false);
        });
        let (appearance, notice) = Appearance::load();
        let (language, language_notice) = locale::Language::load();
        let (typography, typography_notice) = typography::Typography::load();
        let typography_notice = typography_notice.or_else(|| typography.missing_font_notice());
        let (window_preferences, window_notice) = layout;
        set_menus(language, cx);
        let (follow_settings, follow_notice) = follow::FollowSettings::load();
        let palette = appearance.palette(Self::system_dark(window));
        let root = cx.weak_entity();
        let app = cx.to_async();
        updates::set_update_termination_handler(move || {
            app.update(|cx| {
                root.update(cx, |root, _| {
                    root.save_workspace();
                    root.sessions.clear();
                    true
                })
                .unwrap_or(false)
            })
            .unwrap_or(false)
        });
        let updater = cx
            .new(|cx| updates::Updater::new(std::env::var_os("MONOTERM_CONFIG_DIR").is_none(), cx));
        let groups = groups::load();
        let next_id = groups
            .iter()
            .map(|group| group.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut root = Self {
            sessions: Vec::new(),
            tabs: Vec::new(),
            sidebar_order: groups.iter().map(|group| group.id).collect(),
            sidebar_drop: None,
            groups,
            control: control::Endpoint::start(),
            active: 0,
            next_id,
            directory,
            shell,
            font_size: typography.font_size,
            typography,
            terminal_preferences,
            language,
            sidebar: window_preferences.main.visible,
            sidebar_width: window_preferences.main.width,
            resizing_sidebar: false,
            main_window: window.window_handle().downcast::<Self>(),
            settings_window: None,
            updater,
            tab_menu: None,
            tab_menu_focus: cx.focus_handle(),
            tab_menu_items: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
            tab_editor: None,
            tab_editor_subscription: None,
            pane_editor: None,
            pane_editor_subscription: None,
            zen: false,
            appearance,
            palette,
            shell_corners: shell_surface::CornerCache::default(),
            toast: toast::new(window, palette, cx),
            split_bounds: HashMap::new(),
            dragging: None,
            notice: None,
            appearance_notice: notice
                .or(language_notice)
                .or(typography_notice)
                .or(terminal_notice)
                .or(window_notice),
            window_preferences,
            follow_controller: follow::Controller::default(),
            follow_observer: None,
            follow_snapshot: None,
            follow_generation: 0,
            retiring_companions: Default::default(),
            follow_settings,
            herdr_connection: None,
            herdr_window: None,
            follow_status: follow_notice.unwrap_or_else(|| "Off".into()),
            root_focus: cx.focus_handle(),
            _output_task: output_task,
            _quit: quit,
            _appearance_subscription: appearance_subscription,
        };
        let requested = root.directory.clone();
        root.restore_workspace(window, cx);
        if explicit_directory
            || (root.tabs.is_empty() && !root.follow_settings.enabled && !awaiting_open_directory)
        {
            root.new_session_in(requested, window, cx);
        } else if root.tabs.is_empty() {
            root.root_focus.focus(window, cx);
        }
        if root.window_preferences.main.zen {
            match window_style::set_zen(window, true) {
                Ok(()) => root.zen = true,
                Err(error) => root.notice = Some(error),
            }
        }
        root.start_follow(cx);
        root.apply_appearance(window, cx, false);
        if root.follow_settings.enabled && root.follow_settings.open_herdr_window {
            root.open_herdr_window(window, cx);
        }
        root
    }

    fn register_main_close(window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_bounds(window, |root, window, cx| {
            if let Some(frame) = window_preferences::WindowFrame::capture(window, cx) {
                root.window_preferences.main_frame = Some(frame);
            }
        })
        .detach();
        let entity = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            if let Err(error) = entity.update(cx, |root, cx| root.close_main(cx)) {
                eprintln!("Close terminal window: {error}");
            }
            true
        });
    }

    fn save_window_frames(&self) {
        if let Err(error) = self.window_preferences.save() {
            eprintln!("Save window layout: {error}");
        }
        groups::save(&self.groups);
    }

    fn handle_control(
        &mut self,
        command: control::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> control::Reply {
        use control::{Command as C, Reply};
        match command {
            C::Ping => Reply::success(
                serde_json::json!({"app":"MonoTerm","version":env!("CARGO_PKG_VERSION")}),
            ),
            C::GroupCreate { title, icon } => {
                if title.trim().is_empty() {
                    return Reply::failure("Group title cannot be empty");
                }
                match control::appearance(
                    Some(title),
                    Some(icon.unwrap_or_else(|| "folder".into())),
                ) {
                    Ok(appearance) => Reply::success(
                        serde_json::json!({"group_id":self.create_group(appearance)}),
                    ),
                    Err(error) => Reply::failure(error),
                }
            }
            C::TabCreate {
                cwd,
                title,
                icon,
                group,
                no_focus,
            } => {
                let directory = match terminal_preferences::existing_directory(&cwd) {
                    Ok(path) => path,
                    Err(error) => return Reply::failure(error),
                };
                if group.is_some_and(|id| !self.groups.iter().any(|g| g.id == id)) {
                    return Reply::failure("Unknown group ID");
                }
                if self.tabs.len() >= MAX_TABS || self.sessions.len() >= MAX_TOTAL_PANES {
                    return Reply::failure(TAB_LIMIT_NOTICE);
                }
                let appearance = match control::appearance(title, icon) {
                    Ok(value) => value,
                    Err(error) => return Reply::failure(error),
                };
                let id = self.next_id;
                self.next_id += 1;
                self.sessions.push(Session::new(
                    id,
                    &self.shell,
                    &directory,
                    self.typography.font(),
                    self.terminal_preferences.scrollback_lines,
                    cx,
                ));
                let mut tab = Tab::new(id, id);
                tab.group = group;
                tab.appearance = appearance;
                self.tabs.push(tab);
                self.sidebar_order.push(id);
                if !no_focus {
                    window.activate_window();
                    self.select_content(self.tabs.len() - 1, false, window, cx);
                } else {
                    cx.notify();
                }
                Reply::success(
                    serde_json::json!({"tab_id":id,"pane_id":id,"group_id":group,"cwd":directory}),
                )
            }
            C::List => Reply::success(serde_json::json!({
                "groups":self.groups.iter().map(|g|serde_json::json!({"group_id":g.id,"title":g.appearance.title,"icon":g.appearance.icon.map(|i|i.name()),"collapsed":g.collapsed})).collect::<Vec<_>>(),
                "tabs":self.tabs.iter().map(|t|serde_json::json!({"tab_id":t.id,"title":self.tab_label(t),"icon":t.appearance.icon.map(|i|i.name()),"group_id":t.group,"selected":self.tabs.get(self.active).is_some_and(|a|a.id==t.id),"pane_ids":t.pane_ids(),"cwd":self.sessions.iter().find(|s|s.id==t.active_pane).and_then(Session::current_directory)})).collect::<Vec<_>>()
            })),
            C::TabSet { tab, title, icon } => {
                let parsed_icon = match icon
                    .as_deref()
                    .map(|name| control::appearance(None, Some(name.to_string())))
                    .transpose()
                {
                    Ok(value) => value.and_then(|appearance| appearance.icon),
                    Err(error) => return Reply::failure(error),
                };
                let Some(target) = self.tabs.iter_mut().find(|t| t.id == tab) else {
                    return Reply::failure("Unknown tab ID");
                };
                if let Some(title) = title {
                    target.appearance.title = layout::custom_title(&title);
                }
                if icon.is_some() {
                    target.appearance.icon = parsed_icon;
                }
                self.follow_controller.mark_used(tab);
                cx.notify();
                Reply::success(serde_json::json!({"tab_id":tab}))
            }
            C::TabFocus { tab } => {
                let Some(index) = self.tabs.iter().position(|t| t.id == tab) else {
                    return Reply::failure("Unknown tab ID");
                };
                window.activate_window();
                self.select_content(index, false, window, cx);
                Reply::success(
                    serde_json::json!({"tab_id":tab,"pane_id":self.tabs[index].active_pane}),
                )
            }
            C::TabMove { tab, group } => {
                if group.is_some_and(|id| !self.groups.iter().any(|g| g.id == id)) {
                    return Reply::failure("Unknown group ID");
                }
                if let Some(target) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    target.group = group;
                    groups::save(&self.groups);
                    cx.notify();
                    Reply::success(serde_json::json!({"tab_id":tab,"group_id":group}))
                } else {
                    Reply::failure("Unknown tab ID")
                }
            }
        }
    }

    fn close_main(&mut self, cx: &mut Context<Self>) {
        self.save_workspace();
        self.save_window_frames();
        self.main_window = None;
        self.control = None;
        self.follow_generation = self.follow_generation.wrapping_add(1);
        self.follow_controller.pin();
        for tab in self.tabs.drain(..) {
            self.sidebar_order.retain(|item| *item != tab.id);
            self.follow_controller.close_tab(tab.id);
        }
        for session in self.sessions.drain(..) {
            session.retire();
        }
        self.active = 0;
        self.tab_menu = None;
        self.tab_editor = None;
        self.tab_editor_subscription = None;
        self.pane_editor = None;
        self.pane_editor_subscription = None;
        self.resizing_sidebar = false;
        self.dragging = None;
        self.split_bounds.clear();
        self.retiring_companions.clear();
        cx.notify();
    }

    fn show_main(entity: gpui::Entity<Self>, directory: Option<PathBuf>, cx: &mut App) {
        cx.defer(move |cx| {
            let show = move |root: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(directory) = directory {
                    root.follow_controller.pin();
                    window.activate_window();
                    root.new_session_in(directory, window, cx);
                } else {
                    root.return_local(window, cx);
                }
            };
            if let Some(main) = entity.read(cx).main_window {
                if let Err(error) = main.update(cx, show) {
                    eprintln!("Focus terminal window: {error}");
                }
                return;
            }
            let root = entity.clone();
            if let Err(error) = cx.open_window(
                main_window_options(root.read(cx).window_preferences.main_frame.as_ref(), cx),
                move |window, cx| {
                    root.update(cx, |root, cx| {
                        root.main_window = window.window_handle().downcast::<Self>();
                        root.control = control::Endpoint::start();
                        Self::register_main_close(window, cx);
                        root._appearance_subscription =
                            cx.observe_window_appearance(window, |root, window, cx| {
                                root.apply_appearance(window, cx, false);
                            });
                        root.toast = toast::new(window, root.palette, cx);
                        if let Err(error) = window_style::set_zen(window, root.zen) {
                            root.notice = Some(error);
                        }
                        root.apply_appearance(window, cx, false);
                        root.restore_workspace(window, cx);
                        show(root, window, cx);
                    });
                    root
                },
            ) {
                entity.update(cx, |root, cx| {
                    root.main_window = None;
                    root.appearance_notice = Some(format!("Open terminal window: {error}"));
                    cx.notify();
                });
            }
        });
    }

    fn system_dark(window: &Window) -> bool {
        matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        )
    }

    fn active_session(&self) -> Option<&Session> {
        let id = self.tabs.get(self.active)?.active_pane;
        self.sessions.iter().find(|s| s.id == id)
    }

    fn tab_overlay_open(&self) -> bool {
        self.tab_menu.is_some() || self.tab_editor.is_some() || self.pane_editor.is_some()
    }

    fn prepare_terminal_action(&mut self, cx: &mut Context<Self>) -> bool {
        if self.tab_overlay_open() {
            return false;
        }
        if let Some(view) = self
            .active_session()
            .and_then(|session| session.view.clone())
        {
            if view.read(cx).is_composing() || view.read(cx).link_menu_open() {
                return false;
            }
            view.update(cx, |view, _| view.cancel_link_interaction());
        }
        true
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        let Some(directory) = self.default_terminal_directory(cx) else {
            return;
        };
        self.new_session_in(directory, window, cx);
    }

    fn new_pane_directory(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        if let Some(directory) = self.active_session().and_then(Session::current_directory) {
            return Some(directory);
        }
        self.default_terminal_directory(cx)
    }

    fn default_terminal_directory(&mut self, cx: &mut Context<Self>) -> Option<PathBuf> {
        match self.terminal_preferences.startup_directory(None) {
            Ok((directory, notice)) => {
                if notice.is_some() {
                    self.appearance_notice = notice;
                    cx.notify();
                }
                Some(directory)
            }
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
                None
            }
        }
    }

    fn new_session_in(&mut self, directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() >= MAX_TABS || self.sessions.len() >= MAX_TOTAL_PANES {
            if let Some(session) = self.active_session() {
                session.focus(window, cx);
            }
            self.notice = Some(TAB_LIMIT_NOTICE.into());
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.sessions.push(Session::new(
            id,
            &self.shell,
            &directory,
            self.typography.font(),
            self.terminal_preferences.scrollback_lines,
            cx,
        ));
        let previous = self.tabs.get(self.active).map(|tab| tab.id);
        self.tabs.push(Tab::new(id, id));
        self.sidebar_order.push(id);
        self.follow_controller.manual_tab_change(previous, Some(id));
        self.select_content(self.tabs.len() - 1, false, window, cx);
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        self.select_content(index, true, window, cx);
    }

    fn select_content(
        &mut self,
        index: usize,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.tabs.len() {
            return;
        }
        if manual {
            self.follow_controller.manual_tab_change(
                self.tabs.get(self.active).map(|tab| tab.id),
                Some(self.tabs[index].id),
            );
        }
        self.active = index;
        self.dragging = None;
        self.split_bounds.clear();
        if let Some(session) = self.active_session() {
            let directory = session.directory.clone();
            if !self.tab_overlay_open() {
                session.focus(window, cx);
            }
            self.directory = directory;
        }
        self.notice = None;
        cx.notify();
    }

    fn focus_pane(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab.layout.contains(id)
        {
            tab.active_pane = id;
            if let Some(session) = self.sessions.iter().find(|s| s.id == id) {
                session.focus(window, cx);
                self.directory = session.directory.clone();
            }
            cx.notify();
        }
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        let Some(directory) = self.new_pane_directory(cx) else {
            return;
        };
        self.mark_local_edit();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.pane_count() >= MAX_PANES_PER_TAB || self.sessions.len() >= MAX_TOTAL_PANES {
            self.notice = Some(PANE_LIMIT_NOTICE.into());
            cx.notify();
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        if tab.split(id, id, axis) {
            self.sessions.push(Session::new(
                id,
                &self.shell,
                &directory,
                self.typography.font(),
                self.terminal_preferences.scrollback_lines,
                cx,
            ));
            self.focus_pane(id, window, cx);
        }
    }

    fn set_scrollback_lines(&mut self, lines: usize, cx: &mut Context<Self>) {
        let preferences = terminal_preferences::TerminalPreferences {
            scrollback_lines: lines,
            ..self.terminal_preferences.clone()
        };
        if let Err(error) = preferences.save() {
            self.appearance_notice = Some(error);
            cx.notify();
            return;
        }
        self.terminal_preferences = preferences;
        self.appearance_notice = None;
        for session in &mut self.sessions {
            if let Err(error) = session.set_scrollback_lines(lines, cx) {
                self.appearance_notice = Some(error);
            }
        }
        cx.notify();
    }

    fn set_default_directory(&mut self, directory: Option<PathBuf>, cx: &mut Context<Self>) {
        let preferences = terminal_preferences::TerminalPreferences {
            default_directory: directory,
            ..self.terminal_preferences.clone()
        };
        if let Err(error) = preferences.save() {
            self.appearance_notice = Some(error);
        } else {
            self.terminal_preferences = preferences;
            self.appearance_notice = None;
        }
        cx.notify();
    }

    fn clear_terminal(&mut self, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        if let Some(view) = self
            .active_session()
            .and_then(|session| session.view.clone())
            && let Err(error) = view.update(cx, |view, cx| view.clear(cx))
        {
            self.notice = Some(error.to_string());
            cx.notify();
        }
    }

    fn close_pane(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        self.remove_pane(id, true, window, cx);
    }

    fn remove_pane(
        &mut self,
        id: usize,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.layout.contains(id)) else {
            return;
        };
        let selected = self.tabs.get(self.active).map(|tab| tab.id);
        let was_active = index == self.active;
        let tab = self.tabs.remove(index);
        if tab.pane_count() == 1 {
            self.sidebar_order.retain(|item| *item != tab.id);
            // A locally exited shell must not be recreated on the next snapshot.
            if manual || self.follow_controller.is_companion(tab.id) {
                self.follow_controller.close_tab(tab.id);
            }
        } else if manual {
            self.follow_controller.mark_used(tab.id);
        }
        if let Some(session) = self.sessions.iter().position(|session| session.id == id) {
            self.sessions.remove(session).retire();
        }
        let remaining = if tab.active_pane == id {
            tab.close_active()
        } else {
            tab.close(id)
        };
        if let Some(tab) = remaining {
            self.tabs.insert(index, tab);
        }
        if self.tabs.is_empty() {
            if manual {
                self.follow_controller.manual_tab_change(selected, None);
            }
            self.finish_local_sessions(window, cx);
        } else {
            let next = selected
                .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
                .unwrap_or(index.min(self.tabs.len() - 1));
            if manual {
                self.follow_controller
                    .manual_tab_change(selected, Some(self.tabs[next].id));
            }
            if was_active {
                self.select_content(next, false, window, cx);
            } else {
                // A background exit can shift tab indices, but must not move focus
                // or cancel a divider drag in the selected tab.
                self.active = next;
                cx.notify();
            }
        }
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        if index >= self.tabs.len() {
            return;
        }
        let selected = self.tabs.get(self.active).map(|tab| tab.id);
        let tab = self.tabs.remove(index);
        self.follow_controller.close_tab(tab.id);
        let ids = tab.pane_ids();
        self.sidebar_order.retain(|item| *item != tab.id);
        for id in ids {
            if let Some(index) = self.sessions.iter().position(|session| session.id == id) {
                self.sessions.remove(index).retire();
            }
        }
        if self.tabs.is_empty() {
            self.follow_controller.manual_tab_change(selected, None);
            self.finish_local_sessions(window, cx);
        } else {
            let next = selected
                .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
                .unwrap_or(index.min(self.tabs.len() - 1));
            self.follow_controller
                .manual_tab_change(selected, Some(self.tabs[next].id));
            self.select_content(next, false, window, cx);
        }
    }

    fn cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        let next = if forward {
            (self.active + 1) % self.tabs.len()
        } else {
            (self.active + self.tabs.len() - 1) % self.tabs.len()
        };
        self.select(next, window, cx);
    }

    fn cycle_pane(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            let id = tab.cycle_focus(forward);
            self.focus_pane(id, window, cx);
        }
    }

    fn toggle_pane_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if !tab.toggle_zoom() {
            return;
        }
        self.dragging = None;
        self.split_bounds.clear();
        if let Some(session) = self.active_session() {
            session.focus(window, cx);
        }
        cx.notify();
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        self.mark_local_edit();
        let Some(id) = self.tabs.get(self.active).map(|t| t.active_pane) else {
            return;
        };
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.start(&self.shell, &session.directory.clone(), cx);
            session.focus(window, cx);
            cx.notify();
        }
    }

    fn toggle_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.main_window.is_none() {
            self.zen = !self.zen;
            self.save_layout(cx);
            return;
        }
        match window_style::set_zen(window, !self.zen) {
            Ok(()) => {
                self.zen = !self.zen;
                self.dragging = None;
                self.save_layout(cx);
                if !self.zen {
                    // Unhiding AppKit buttons can reset their frames. Updating the
                    // title makes GPUI reapply the configured traffic-light position.
                    window.set_window_title(&window.window_title());
                }
            }
            Err(error) => self.notice = Some(error),
        }
        if let Some(session) = self.active_session() {
            session.focus(window, cx);
        }
        cx.notify();
    }

    fn save_layout(&mut self, cx: &mut Context<Self>) {
        self.window_preferences.main = window_preferences::MainPreferences {
            visible: self.sidebar,
            width: self.sidebar_width,
            zen: self.zen,
        };
        if let Err(error) = self.window_preferences.save() {
            self.appearance_notice = Some(error);
        }
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = !self.sidebar;
        self.resizing_sidebar = false;
        self.save_layout(cx);
    }

    fn adjust_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.typography.font_size = self.font_size + delta;
        self.typography.clamp();
        self.font_size = self.typography.font_size;
        if let Err(error) = self.typography.save() {
            self.appearance_notice = Some(error);
        }
        self.sync_herdr_preferences(cx);
        cx.notify();
    }

    fn resize_terminal(
        &mut self,
        id: usize,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut style = window.text_style();
        let font = self.typography.font();
        style.font_family = font.family;
        style.font_fallbacks = font.fallbacks;
        style.font_features = font.features;
        let Ok(lines) = window.text_system().shape_text(
            SharedString::from("M"),
            px(self.font_size),
            &[style.to_run(1)],
            None,
            Some(1),
        ) else {
            return;
        };
        let Some(line) = lines.first() else {
            return;
        };
        let cols = (f32::from(bounds.size.width) / f32::from(line.width()).max(1.0))
            .floor()
            .clamp(1.0, 500.0) as u16;
        let rows = (f32::from(bounds.size.height) / (self.font_size * 1.35))
            .floor()
            .clamp(1.0, 300.0) as u16;
        let scale = window.scale_factor();
        let cell_width = (f32::from(line.width()).max(1.0) * scale).round().max(1.0);
        let cell_height = (self.font_size * 1.35 * scale).round().max(1.0);
        let pixel_size = (
            (f32::from(cols) * cell_width).min(f32::from(u16::MAX)) as u16,
            (f32::from(rows) * cell_height).min(f32::from(u16::MAX)) as u16,
        );
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id)
            && session.resize(cols, rows, pixel_size, cx)
        {
            cx.notify();
        }
    }

    fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>, save: bool) {
        if save
            || self
                .appearance_notice
                .as_deref()
                .is_some_and(|notice| notice.starts_with("Window effect:"))
        {
            self.appearance_notice = None;
        }
        self.palette = self.appearance.palette(Self::system_dark(window));
        if let Err(error) = window_style::apply_material(window, self.palette.glass) {
            self.appearance_notice = Some(format!("Window effect: {error}"));
        }
        if save && let Err(error) = self.appearance.save() {
            self.appearance_notice = Some(error);
        }
        self.sync_herdr_preferences(cx);
        cx.notify();
    }

    fn t(&self, text: &'static str) -> &'static str {
        self.language.text(text)
    }

    fn set_font_family(&mut self, family: String, cx: &mut Context<Self>) {
        self.typography.font_family = family;
        self.typography.clamp();
        self.appearance_notice = self
            .typography
            .save()
            .err()
            .or_else(|| self.typography.missing_font_notice());
        let font = self.typography.font();
        for session in &mut self.sessions {
            session.set_font(font.clone(), cx);
        }
        self.sync_herdr_preferences(cx);
        cx.notify();
    }

    fn set_language(&mut self, language: locale::Language, cx: &mut Context<Self>) {
        self.language = language;
        self.appearance_notice = language.save().err();
        set_menus(language, cx);
        self.sync_herdr_preferences(cx);
        cx.notify();
    }

    fn label(&self, text: impl Into<SharedString>) -> gpui::Div {
        let text = text.into();
        div()
            .text_size(px(11.0))
            .text_color(rgb(self.palette.muted))
            .child(self.language.dynamic_text(&text))
    }

    /// Follow state as a single icon: linked while following, pinned after a
    /// manual tab change, and crossed out when follow is disabled.
    fn follow_status_icon(&self, size: f32) -> gpui::Stateful<gpui::Div> {
        let (name, color) = if !self.follow_settings.enabled {
            ("follow-off", self.palette.subtle)
        } else if self.follow_controller.is_pinned() {
            (
                "pin",
                if self.palette.dark {
                    ui::PINNED
                } else {
                    ui::PINNED_LIGHT
                },
            )
        } else {
            (
                "follow-on",
                if self.palette.dark {
                    ui::FOLLOWING
                } else {
                    ui::FOLLOWING_LIGHT
                },
            )
        };
        let tip = if self.follow_settings.enabled && self.follow_controller.is_pinned() {
            self.t("Resume")
        } else {
            self.t(self.follow_label())
        };
        let palette = self.palette;
        div()
            .id("follow-status")
            .size(px(size + 4.0))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |_, cx| cx.new(|_| ui::Tooltip(tip, palette)).into())
            .child(icon(name).size(px(size)).text_color(rgb(color)))
    }

    fn background(&mut self, shell_left: f32, window: &mut Window) -> impl IntoElement {
        shell_surface::background(
            &mut self.shell_corners,
            self.palette,
            shell_left,
            self.zen,
            window,
        )
    }

    fn titlebar(
        &self,
        show_sidebar: bool,
        sidebar_width: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let p = self.palette;
        let follow_tip = self.t(self.follow_label());
        let control_offset = px(TOOLBAR_CENTER - (p.shell_inset() + TOOLBAR_HEIGHT / 2.0));
        window_chrome::toolbar()
            .child(
                window_chrome::sidebar_toggle_slot(show_sidebar, sidebar_width, p.shell_inset())
                    .child(
                        ui::icon_toggle(
                            "toggle-sidebar",
                            "sidebar",
                            self.t("Toggle sidebar · ⌘B"),
                            p,
                            self.sidebar,
                        )
                        .on_click(cx.listener(|root, _, window, cx| {
                            root.toggle_sidebar(cx);
                            if let Some(session) = root.active_session() {
                                session.focus(window, cx);
                            }
                            cx.notify();
                        })),
                    ),
            )
            .when(self.follow_settings.show_herdr_info, |toolbar| {
                toolbar.child(
                    div()
                        .relative()
                        .top(control_offset)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl_3()
                        .child(
                            ui::keyboard_control(div().id("follow-herdr"), p)
                                .size(px(28.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .when(self.follow_settings.enabled, |button| {
                                    button
                                        .bg(rgba(p.control_selected(false)))
                                        .hover(move |style| {
                                            style.bg(rgba(p.control_selected(true)))
                                        })
                                })
                                .when(!self.follow_settings.enabled, |button| {
                                    button
                                        .hover(move |style| style.bg(rgba(p.control_hover())))
                                        .active(move |style| style.bg(rgba(p.control_pressed())))
                                })
                                .tooltip(move |_, cx| cx.new(|_| ui::Tooltip(follow_tip, p)).into())
                                .on_click(cx.listener(|root, _, window, cx| {
                                    root.follow_herdr(window, cx);
                                }))
                                .child(
                                    div()
                                        .size(px(17.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if self.follow_settings.enabled {
                                            rgb(p.accent)
                                        } else {
                                            rgb(p.border)
                                        })
                                        .child(ui::herdr_icon()),
                                ),
                        )
                        .child(self.follow_status_icon(15.0))
                        .when(
                            self.follow_settings.enabled && self.follow_controller.is_pinned(),
                            |row| {
                                row.child(
                                    ui::keyboard_control(div().id("resume-follow"), p)
                                        .active(move |style| style.bg(rgba(p.control_pressed())))
                                        .px_1()
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(rgb(p.accent))
                                        .hover(move |style| style.bg(rgba(p.control_hover())))
                                        .on_click(cx.listener(|root, _, window, cx| {
                                            root.resume_follow(window, cx)
                                        }))
                                        .child(self.t("Resume")),
                                )
                            },
                        ),
                )
            })
            .child(div().flex_1().min_w_0().h_full().on_mouse_down(
                MouseButton::Left,
                |event, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                },
            ))
            .child(
                div()
                    .relative()
                    .top(control_offset)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_button("split-right", "split-right", self.t("Split right · ⌘D"), p)
                            .on_click(cx.listener(|root, _, window, cx| {
                                root.split(Axis::Horizontal, window, cx)
                            })),
                    )
                    .child(
                        icon_button("split-down", "split-down", self.t("Split down · ⌘⇧D"), p)
                            .on_click(cx.listener(|root, _, window, cx| {
                                root.split(Axis::Vertical, window, cx)
                            })),
                    )
                    .child(
                        icon_button("zen", "zen", self.t("Zen mode · ⌘⇧Z"), p).on_click(
                            cx.listener(|root, _, window, cx| root.toggle_zen(window, cx)),
                        ),
                    )
                    .child(
                        ui::icon_toggle(
                            "settings",
                            "settings",
                            self.t("Settings · ⌘,"),
                            p,
                            self.settings_window
                                .is_some_and(|settings| settings.entity(cx).is_ok()),
                        )
                        .on_click(
                            cx.listener(|root, _, window, cx| root.open_settings(window, cx)),
                        ),
                    ),
            )
    }

    fn dismiss_tab_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        self.tab_editor = None;
        self.tab_editor_subscription = None;
        self.pane_editor = None;
        self.pane_editor_subscription = None;
        if let Some(session) = self.active_session() {
            session.focus(window, cx);
        } else {
            self.root_focus.focus(window, cx);
        }
        cx.notify();
    }

    fn edit_tab(&mut self, tab_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        let appearance = tab.appearance.clone();
        let default_title = self.default_tab_label(tab);
        self.edit_appearance(
            tab_editor::Target::Tab(tab_id),
            appearance,
            default_title,
            window,
            cx,
        );
    }

    fn edit_appearance(
        &mut self,
        target: tab_editor::Target,
        appearance: layout::TabAppearance,
        default_title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pane_editor = None;
        self.pane_editor_subscription = None;
        self.dragging = None;
        self.resizing_sidebar = false;
        let editor = cx.new(|cx| {
            tab_editor::TabEditor::new(
                target,
                &appearance,
                default_title,
                self.palette,
                self.language,
                window,
                cx,
            )
        });
        self.tab_editor_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            move |root, _, event, window, cx| {
                if let tab_editor::EditorEvent::Save(appearance) = event {
                    match target {
                        tab_editor::Target::Tab(id) => {
                            if let Some(tab) = root.tabs.iter_mut().find(|tab| tab.id == id) {
                                tab.appearance = appearance.clone();
                                root.follow_controller.mark_used(id);
                            }
                        }
                        tab_editor::Target::Group(id) => root.save_group(id, appearance.clone()),
                    }
                }
                root.dismiss_tab_overlay(window, cx);
            },
        ));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.tab_editor = Some(editor);
        self.tab_menu = None;
        cx.notify();
    }

    fn edit_pane(&mut self, pane_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prepare_terminal_action(cx) {
            return;
        }
        let Some(tab) = self.tabs.iter().find(|tab| tab.layout.contains(pane_id)) else {
            return;
        };
        let title = tab.pane_title(pane_id).map(str::to_owned);
        let default_title = self.language.dynamic_text(&format!("Pane {pane_id}"));
        let editor = cx.new(|cx| {
            pane_editor::PaneEditor::new(
                title,
                default_title,
                self.palette,
                self.language,
                window,
                cx,
            )
        });
        self.dragging = None;
        self.resizing_sidebar = false;
        self.pane_editor_subscription =
            Some(
                cx.subscribe_in(&editor, window, move |root, _, event, window, cx| {
                    if let pane_editor::EditorEvent::Save(title) = event
                        && let Some(tab) = root
                            .tabs
                            .iter_mut()
                            .find(|tab| tab.layout.contains(pane_id))
                    {
                        tab.rename_pane(pane_id, title.as_deref().unwrap_or_default());
                        root.follow_controller.mark_used(tab.id);
                    }
                    root.dismiss_tab_overlay(window, cx);
                }),
            );
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.pane_editor = Some((pane_id, editor));
        cx.notify();
    }

    fn open_sidebar_menu(
        &mut self,
        id: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dragging = None;
        self.resizing_sidebar = false;
        self.tab_menu = Some((id, position));
        self.tab_menu_focus.focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn render_tab_menu(
        &self,
        tab_id: usize,
        position: gpui::Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let p = self.palette;
        let is_group = self.groups.iter().any(|group| group.id == tab_id);
        let item_count = if is_group { 2 } else { 3 };
        let x = position
            .x
            .min(window.viewport_size().width - px(208.0))
            .max(px(8.0));
        let y = position
            .y
            .min(window.viewport_size().height - px(120.0))
            .max(px(40.0));
        let item = |index: usize, id: &'static str, label: &'static str| {
            ui::keyboard_control(div().id(id), p)
                .track_focus(&self.tab_menu_items[index])
                .h(px(32.0))
                .px_3()
                .flex()
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .hover(move |style| style.bg(rgba(p.control_hover())))
                .active(move |style| style.bg(rgba(p.control_pressed())))
                .child(self.t(label))
        };
        ui::block_terminal_actions(div().id("tab-menu-overlay"))
            .absolute()
            .inset_0()
            .occlude()
            .key_context("TabMenu")
            .track_focus(&self.tab_menu_focus)
            .tab_group()
            .tab_stop(false)
            .capture_key_down(
                cx.listener(move |root, event: &gpui::KeyDownEvent, window, cx| {
                    let stroke = &event.keystroke;
                    if stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform
                    {
                        return;
                    }
                    let backwards = match stroke.key.as_str() {
                        "up" => true,
                        "down" => false,
                        "tab" => stroke.modifiers.shift,
                        _ => return,
                    };
                    let current = root
                        .tab_menu_items
                        .iter()
                        .position(|focus| focus.is_focused(window));
                    let index = match current {
                        Some(index) if backwards => (index + item_count - 1) % item_count,
                        Some(index) => (index + 1) % item_count,
                        None if backwards => item_count - 1,
                        None => 0,
                    };
                    root.tab_menu_items[index].focus(window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _, window, cx| {
                    root.dismiss_tab_overlay(window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _, window, cx| {
                    root.dismiss_tab_overlay(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .id("tab-menu")
                    .absolute()
                    .left(x)
                    .top(y)
                    .w(px(200.0))
                    .p_1()
                    .rounded(px(8.0))
                    .bg(rgb(p.panel))
                    .border_1()
                    .border_color(rgb(p.border))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(is_group, |menu| {
                        menu.child(item(0, "customize-group", "Customize group…").on_click(
                            cx.listener(move |root, _, window, cx| {
                                root.edit_group(Some(tab_id), window, cx)
                            }),
                        ))
                        .child(
                            item(1, "delete-group", "Delete group").on_click(cx.listener(
                                move |root, _, window, cx| {
                                    root.delete_group(tab_id);
                                    root.dismiss_tab_overlay(window, cx);
                                },
                            )),
                        )
                    })
                    .when(!is_group, |menu| {
                        menu.child(item(0, "customize-tab", "Customize tab…").on_click(
                            cx.listener(move |root, _, window, cx| {
                                root.edit_tab(tab_id, window, cx)
                            }),
                        ))
                        .child(
                            item(1, "reset-tab", "Restore default").on_click(cx.listener(
                                move |root, _, window, cx| {
                                    if let Some(tab) =
                                        root.tabs.iter_mut().find(|tab| tab.id == tab_id)
                                    {
                                        tab.appearance = Default::default();
                                    }
                                    root.dismiss_tab_overlay(window, cx);
                                },
                            )),
                        )
                        .child(
                            item(2, "close-tab", "Close tab").on_click(cx.listener(
                                move |root, _, window, cx| {
                                    root.dismiss_tab_overlay(window, cx);
                                    if let Some(index) =
                                        root.tabs.iter().position(|tab| tab.id == tab_id)
                                    {
                                        root.close(index, window, cx);
                                    }
                                },
                            )),
                        )
                    }),
            )
            .into_any_element()
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> gpui::Div {
        use groups::{Destination, SidebarDrag};
        let p = self.palette;
        let mut list = div().flex().flex_col().gap(px(2.0));
        for &item_id in &self.sidebar_order {
            let group = self.groups.iter().find(|group| group.id == item_id);
            if let Some(group) = group {
                list = list.child(self.group_row(group, cx));
            }
            let member_order = if group.is_some() {
                self.sidebar_order.as_slice()
            } else {
                std::slice::from_ref(&item_id)
            };
            for (index, tab) in member_order
                .iter()
                .filter_map(|id| self.tabs.iter().enumerate().find(|(_, tab)| tab.id == *id))
                .filter(|(_, tab)| match group {
                    Some(group) => tab.group == Some(group.id),
                    None => tab.group.is_none() && tab.id == item_id,
                })
                .filter(|(index, _)| {
                    group.is_none_or(|group| !group.collapsed || *index == self.active)
                })
            {
                let selected = index == self.active;
                let tab_id = tab.id;
                let label = self.tab_label(tab);
                let panes = tab.pane_count();
                let icon_name = self
                    .follow_controller
                    .tab_icon(tab, self.follow_settings.show_herdr_info)
                    .unwrap_or("terminal-window");
                let zoom_tip = tab
                    .zoomed
                    .then(|| self.t("Pane maximized · ⌘⇧↵ to restore"));
                list = list.child(
                    self.draggable_row(
                        window_chrome::sidebar_row(("session", tab_id), selected, true, p),
                        SidebarDrag {
                            id: tab_id,
                            group: false,
                        },
                        label.clone(),
                        icon_name,
                    )
                    .when(group.is_some(), |row| row.w_auto().ml_3())
                    .on_click(
                        cx.listener(move |root, _, window, cx| root.select(index, window, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |root, event: &gpui::MouseDownEvent, window, cx| {
                            root.open_sidebar_menu(tab_id, event.position, window, cx);
                        }),
                    )
                    .child({
                        let frame = ui::tab_icon_frame(
                            ("tab-icon", tab_id),
                            icon_name,
                            14.0,
                            tab.zoomed,
                            rgb(if selected { p.accent } else { p.muted }),
                            rgb(p.text),
                        );
                        if let Some(tip) = zoom_tip {
                            frame.tooltip(move |_, cx| cx.new(|_| ui::Tooltip(tip, p)).into())
                        } else {
                            frame
                        }
                    })
                    .child(window_chrome::sidebar_label(selected, true, p).child(label))
                    .when(panes > 1, |e| {
                        e.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon("split-right").size(px(11.0)))
                                .child(self.label(panes.to_string())),
                        )
                    })
                    .when(cx.has_active_drag(), |row| {
                        row.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .child(self.drop_zone(Destination::Before(tab_id, tab.group), cx))
                                .child(self.drop_zone(Destination::After(tab_id, tab.group), cx)),
                        )
                    }),
                );
            }
        }
        div()
            .font(self.typography.font())
            .w(px(width - 4.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                window_chrome::sidebar_heading()
                    .drag_over::<SidebarDrag>(move |style, _, _, _| {
                        style.border_b_2().border_color(rgb(p.accent))
                    })
                    .on_drop(cx.listener(|root, drag: &SidebarDrag, _, cx| {
                        root.place_item(*drag, Destination::First, cx)
                    }))
                    .child(div().flex_1().child(self.label("TABS")))
                    .child(
                        icon_button("new-group", "folder", self.t("New group"), p).on_click(
                            cx.listener(|root, _, window, cx| root.edit_group(None, window, cx)),
                        ),
                    )
                    .child(
                        icon_button("new-tab", "plus", self.t("New tab · ⌘T"), p).on_click(
                            cx.listener(|root, _, window, cx| root.new_session(window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .id("tab-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .child(list),
            )
    }

    fn sidebar_resize_handle(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("sidebar-resize-handle")
            .w(px(4.0))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _, _, cx| {
                    root.dragging = None;
                    root.resizing_sidebar = true;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn pane(&self, id: usize, multiple: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(session) = self.sessions.iter().find(|s| s.id == id) else {
            return div().into_any_element();
        };
        let active = self.tabs[self.active].active_pane == id;
        let custom_title = self.tabs[self.active].pane_title(id);
        let pane_title = custom_title
            .map(str::to_owned)
            .unwrap_or_else(|| self.language.dynamic_text(&format!("Pane {id}")));
        let root = cx.entity().downgrade();
        let p = self.palette;
        if let Some(view) = &session.view {
            let channels = |color: u32| [(color >> 16) as u8, (color >> 8) as u8, color as u8];
            view.update(cx, |view, cx| {
                view.set_appearance(
                    channels(p.text),
                    channels(p.terminal),
                    if p.glass { 0.0 } else { 1.0 },
                    cx,
                )
            });
        }
        let content = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .text_size(px(self.font_size))
            .line_height(px(self.font_size * 1.35))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _, window, cx| root.focus_pane(id, window, cx)),
            )
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let _ = root
                            .update(cx, |root, cx| root.resize_terminal(id, bounds, window, cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(session.view.clone())
            .when(session.view.is_none(), |e| {
                e.child(
                    div()
                        .p_4()
                        .child(self.language.dynamic_text(&session.status)),
                )
            });
        div()
            .id(("pane", id))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when((multiple || custom_title.is_some()) && !self.zen, |e| {
                e.child(
                    div()
                        .h(px(26.0))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(if active {
                            rgba((p.accent << 8) | 100)
                        } else {
                            rgb(p.divider)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, event: &gpui::MouseDownEvent, window, cx| {
                                root.focus_pane(id, window, cx);
                                if event.click_count == 2 {
                                    root.edit_pane(id, window, cx);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |root, _, window, cx| {
                                root.focus_pane(id, window, cx);
                                root.edit_pane(id, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(dot(session.running))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(rgb(p.muted))
                                .child(pane_title),
                        )
                        .child(div().flex_1())
                        .child(self.label(format!("{} × {}", session.grid.0, session.grid.1)))
                        .child(
                            ui::keyboard_control(div().id(("close-pane", id)), p)
                                .size(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(move |style| style.bg(rgba(p.control_hover())))
                                .active(move |style| style.bg(rgba(p.control_pressed())))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |root, _, window, cx| {
                                    cx.stop_propagation();
                                    root.close_pane(id, window, cx);
                                }))
                                .child(icon("close").size(px(11.0)).text_color(rgb(p.muted))),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .px(px(if self.zen { 4.0 } else { 10.0 }))
                    .pb(px(if self.zen { 4.0 } else { 10.0 }))
                    .pt(px(4.0))
                    .flex()
                    .flex_col()
                    .child(content),
            )
            .into_any_element()
    }

    fn finish_resize_drag(&mut self, cx: &mut Context<Self>) {
        let sidebar_changed = std::mem::take(&mut self.resizing_sidebar);
        let pane_changed = self.dragging.take().is_some();
        if sidebar_changed {
            self.save_layout(cx);
        } else if pane_changed {
            cx.notify();
        }
    }

    fn resize_drag_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.resizing_sidebar && self.dragging.is_none() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_resize_drag(cx);
            return;
        }
        if self.resizing_sidebar {
            let maximum = (f32::from(window.viewport_size().width) - 420.0).clamp(180.0, 480.0);
            self.sidebar_width = (f32::from(event.position.x) + 2.0).clamp(180.0, maximum);
            cx.notify();
        } else if let Some((id, axis)) = self.dragging
            && let Some(bounds) = self.split_bounds.get(&id)
        {
            let ratio = match axis {
                Axis::Horizontal => {
                    f32::from(event.position.x - bounds.origin.x) / f32::from(bounds.size.width)
                }
                Axis::Vertical => {
                    f32::from(event.position.y - bounds.origin.y) / f32::from(bounds.size.height)
                }
            };
            if let Some(tab) = self.tabs.get_mut(self.active)
                && tab.layout.set_ratio(id, ratio)
            {
                cx.notify();
            }
        }
        // A divider drag belongs to the layout, even when the pointer crosses a terminal.
        cx.stop_propagation();
    }

    fn pane_tree(
        &self,
        layout: &Layout,
        multiple: bool,
        divider_clip: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match layout {
            Layout::Leaf(id) => self.pane(*id, multiple, cx),
            Layout::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (id, axis, ratio) = (*id, *axis, *ratio);
                let root = cx.entity().downgrade();
                let accent = self.palette.accent;
                let divider = self.palette.divider;
                div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .when(axis == Axis::Vertical, |e| e.flex_col())
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                let _ = root.update(cx, |root, _| {
                                    root.split_bounds.insert(id, bounds);
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .flex_shrink_0()
                            .when(axis == Axis::Horizontal, |e| e.w(relative(ratio)).h_full())
                            .when(axis == Axis::Vertical, |e| e.h(relative(ratio)).w_full())
                            .child(self.pane_tree(first, multiple, divider_clip, cx)),
                    )
                    .child(
                        div()
                            .id(("divider", id))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(axis == Axis::Horizontal, |e| {
                                e.w(px(4.0)).h_full().cursor_col_resize()
                            })
                            .when(axis == Axis::Vertical, |e| {
                                e.h(px(4.0)).w_full().cursor_row_resize()
                            })
                            .child(
                                canvas(
                                    |bounds, window, _| {
                                        window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                                    },
                                    move |bounds, hitbox, window, _| {
                                        let hovered = hitbox.is_hovered(window);
                                        let radius = px((SHELL_RADIUS * window.scale_factor())
                                            .ceil()
                                            / window.scale_factor());
                                        // Only trim the ends that would cross a bottom corner.
                                        let clip = divider_clip.map(|shell| {
                                            let vertical = axis == Axis::Horizontal;
                                            let near_side = bounds.left() < shell.left() + radius
                                                || bounds.right() > shell.right() - radius;
                                            let crosses_bottom =
                                                bounds.bottom() > shell.bottom() - radius;
                                            if vertical && near_side && crosses_bottom {
                                                Bounds::new(
                                                    shell.origin,
                                                    size(
                                                        shell.size.width,
                                                        shell.size.height - radius,
                                                    ),
                                                )
                                            } else if !vertical && crosses_bottom {
                                                Bounds::new(
                                                    shell.origin + point(radius, px(0.0)),
                                                    size(
                                                        shell.size.width - radius * 2.0,
                                                        shell.size.height,
                                                    ),
                                                )
                                            } else {
                                                shell
                                            }
                                        });
                                        // Clip only paint: the full divider remains draggable.
                                        window.with_content_mask(
                                            clip.map(|bounds| gpui::ContentMask { bounds }),
                                            |window| {
                                                if hovered {
                                                    window.paint_quad(gpui::fill(
                                                        bounds,
                                                        rgba((accent << 8) | 50),
                                                    ));
                                                }
                                                let line = match axis {
                                                    Axis::Horizontal => Bounds::new(
                                                        point(
                                                            bounds.center().x - px(0.5),
                                                            bounds.top(),
                                                        ),
                                                        size(px(1.0), bounds.size.height),
                                                    ),
                                                    Axis::Vertical => Bounds::new(
                                                        point(
                                                            bounds.left(),
                                                            bounds.center().y - px(0.5),
                                                        ),
                                                        size(bounds.size.width, px(1.0)),
                                                    ),
                                                };
                                                window.paint_quad(gpui::fill(line, rgb(divider)));
                                            },
                                        );
                                    },
                                )
                                .size_full(),
                            )
                            .on_hover(|_, window, _| window.refresh())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _, _, cx| {
                                    root.mark_local_edit();
                                    root.dragging = Some((id, axis));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(div().flex_1().min_w_0().min_h_0().child(self.pane_tree(
                        second,
                        multiple,
                        divider_clip,
                        cx,
                    )))
                    .into_any_element()
            }
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.entity();
        let origin = window.window_handle();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                window.display(cx).map(|display| display.id()),
                size(px(680.0), px(620.0)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(self.language.text("MonoTerm · ONES Settings").into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(12.0), px(14.0))),
            }),
            window_background: WindowBackgroundAppearance::Transparent,
            window_min_size: Some(size(px(600.0), px(540.0))),
            ..Default::default()
        };
        // Opening a GPUI window draws it synchronously; release the owner first.
        cx.defer(move |cx| {
            let existing = owner.read(cx).settings_window;
            if let Some(settings) = existing
                && settings
                    .update(cx, |settings, window, cx| settings.focus(window, cx))
                    .is_ok()
            {
                return;
            }
            let snapshot = settings::SettingsSnapshot::from(owner.read(cx));
            let updater = owner.read(cx).updater.clone();
            let result = cx.open_window(options, |window, cx| {
                cx.new(|cx| {
                    settings::SettingsWindow::new(
                        owner.clone(),
                        origin,
                        snapshot,
                        updater,
                        window,
                        cx,
                    )
                })
            });
            owner.update(cx, |root, cx| {
                match result {
                    Ok(settings) => root.settings_window = Some(settings),
                    Err(error) => root.notice = Some(format!("Open settings: {error}")),
                }
                cx.notify();
            });
        });
    }
}

impl Render for TerminalApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((_, started)) = self.sidebar_drop {
            if started.elapsed() < groups::DROP_FLASH {
                window.request_animation_frame();
            } else {
                self.sidebar_drop = None;
            }
        }
        if self.palette != self.appearance.palette(Self::system_dark(window)) {
            self.apply_appearance(window, cx, false);
        }
        let title = self
            .tabs
            .get(self.active)
            .map(|tab| {
                format!(
                    "{} — {APP_NAME}",
                    tab.appearance.title.clone().unwrap_or_else(|| {
                        if self.follow_controller.is_companion(tab.id) {
                            self.default_tab_label(tab)
                        } else {
                            path_name(&self.directory)
                        }
                    })
                )
            })
            .unwrap_or_else(|| APP_NAME.into());
        if window.window_title() != title {
            window.set_window_title(&title);
        }
        let missing_overlay_target = self
            .tab_editor
            .as_ref()
            .and_then(|editor| match editor.read(cx).target {
                tab_editor::Target::Tab(id) => Some(id),
                _ => None,
            })
            .or_else(|| self.tab_menu.map(|(id, _)| id))
            .is_some_and(|id| {
                !self.tabs.iter().any(|tab| tab.id == id)
                    && !self.groups.iter().any(|group| group.id == id)
            });
        let missing_pane_target = self
            .pane_editor
            .as_ref()
            .is_some_and(|(id, _)| !self.tabs.iter().any(|tab| tab.layout.contains(*id)));
        if missing_overlay_target || missing_pane_target {
            self.dismiss_tab_overlay(window, cx);
        }
        if let Some(editor) = &self.tab_editor {
            editor.update(cx, |editor, cx| {
                editor.set_style(self.palette, self.language, cx)
            });
        }
        if let Some((_, editor)) = &self.pane_editor {
            editor.update(cx, |editor, cx| {
                editor.set_style(self.palette, self.language, cx)
            });
        }
        let notice = self
            .notice
            .clone()
            .or_else(|| self.appearance_notice.clone())
            .or_else(|| {
                self.active_session()
                    .and_then(|session| session.notice.clone())
            });
        let viewport_width = f32::from(window.viewport_size().width);
        let show_sidebar = !self.zen && window_chrome::show_sidebar(self.sidebar, viewport_width);
        // Clamp only the rendered layout. The stored width is the user's choice,
        // so shrinking the window temporarily does not discard it.
        let sidebar_width = if show_sidebar {
            window_chrome::sidebar_width(self.sidebar_width, viewport_width, window.scale_factor())
        } else {
            self.sidebar_width
        };
        if !show_sidebar && std::mem::take(&mut self.resizing_sidebar) {
            self.save_layout(cx);
        }
        let p = self.palette;
        let inset = p.shell_inset();
        let shell_left = if show_sidebar { sidebar_width } else { inset };
        let divider_clip = (!self.zen && p.inset).then(|| {
            Bounds::new(
                point(px(shell_left), px(inset)),
                size(
                    window.viewport_size().width - px(shell_left + inset),
                    window.viewport_size().height - px(inset * 2.0),
                ),
            )
        });
        let content = self.tabs.get(self.active).map(|tab| {
            if tab.zoomed {
                self.pane(tab.active_pane, false, cx)
            } else {
                self.pane_tree(&tab.layout, tab.pane_count() > 1, divider_clip, cx)
            }
        });
        div()
            .track_focus(&self.root_focus)
            .tab_group()
            .tab_stop(false)
            .on_action(cx.listener(|root, _: &ui::FocusControls, window, cx| {
                if !root.tab_overlay_open() {
                    root.root_focus.focus(window, cx);
                    window.focus_next(cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && !event.keystroke.modifiers.modified()
                    && !root.tab_overlay_open()
                {
                    if let Some(session) = root.active_session() {
                        session.focus(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(self.background(shell_left, window))
            .text_color(rgb(p.text))
            .font_family(".SystemUIFont")
            .on_action(cx.listener(|root, _: &NewSession, window, cx| root.new_session(window, cx)))
            .on_action(cx.listener(|root, _: &ClearTerminal, _, cx| root.clear_terminal(cx)))
            .on_action(cx.listener(|root, _: &CloseWindow, window, cx| {
                root.close_main(cx);
                window.remove_window();
            }))
            .on_action(cx.listener(|root, _: &CloseActive, window, cx| {
                if !root.prepare_terminal_action(cx) {
                    return;
                }
                if let Some(tab) = root.tabs.get(root.active)
                    && (tab.pane_count() > 1 || root.tabs.len() > 1)
                {
                    root.remove_pane(tab.active_pane, true, window, cx);
                } else {
                    root.close_main(cx);
                    window.remove_window();
                }
            }))
            .on_action(cx.listener(|root, _: &CloseSession, window, cx| {
                if let Some(tab) = root.tabs.get(root.active) {
                    root.close_pane(tab.active_pane, window, cx);
                }
            }))
            .on_action(
                cx.listener(|root, _: &CloseTab, window, cx| root.close(root.active, window, cx)),
            )
            .on_action(cx.listener(|root, action: &SelectTab, window, cx| {
                root.select(action.index, window, cx);
            }))
            .on_action(cx.listener(|root, _: &Restart, window, cx| root.restart(window, cx)))
            .on_action(
                cx.listener(|root, _: &NextSession, window, cx| root.cycle(true, window, cx)),
            )
            .on_action(
                cx.listener(|root, _: &PreviousSession, window, cx| root.cycle(false, window, cx)),
            )
            .on_action(
                cx.listener(|root, _: &NextPane, window, cx| root.cycle_pane(true, window, cx)),
            )
            .on_action(
                cx.listener(|root, _: &PreviousPane, window, cx| {
                    root.cycle_pane(false, window, cx)
                }),
            )
            .on_action(cx.listener(|root, _: &SplitRight, window, cx| {
                root.split(Axis::Horizontal, window, cx)
            }))
            .on_action(
                cx.listener(|root, _: &SplitDown, window, cx| {
                    root.split(Axis::Vertical, window, cx)
                }),
            )
            .on_action(
                cx.listener(|root, _: &ResumeFollow, window, cx| root.resume_follow(window, cx)),
            )
            .on_action(
                cx.listener(|root, _: &ReturnLocal, window, cx| root.return_local(window, cx)),
            )
            .on_action(cx.listener(|root, _: &OpenHerdrWindow, window, cx| {
                root.open_herdr_window(window, cx)
            }))
            .on_action(cx.listener(|root, _: &TogglePaneZoom, window, cx| {
                root.toggle_pane_zoom(window, cx);
            }))
            .on_action(cx.listener(|root, _: &ToggleZen, window, cx| {
                if root.prepare_terminal_action(cx) {
                    root.toggle_zen(window, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &IncreaseFont, _, cx| {
                if root.prepare_terminal_action(cx) {
                    root.adjust_font(1.0, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &DecreaseFont, _, cx| {
                if root.prepare_terminal_action(cx) {
                    root.adjust_font(-1.0, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &ResetFont, _, cx| {
                if root.prepare_terminal_action(cx) {
                    root.adjust_font(typography::DEFAULT_FONT_SIZE - root.font_size, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &ToggleSidebar, _, cx| {
                if root.prepare_terminal_action(cx) {
                    root.toggle_sidebar(cx);
                }
            }))
            .on_action(cx.listener(|root, _: &ToggleSettings, window, cx| {
                if root.prepare_terminal_action(cx) {
                    root.open_settings(window, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &CustomizeTab, window, cx| {
                if let Some(tab) = root.tabs.get(root.active) {
                    root.edit_tab(tab.id, window, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &RenamePane, window, cx| {
                if let Some(tab) = root.tabs.get(root.active) {
                    root.edit_pane(tab.active_pane, window, cx);
                }
            }))
            .on_action(cx.listener(|root, _: &DismissTabMenu, window, cx| {
                root.dismiss_tab_overlay(window, cx);
            }))
            .capture_any_mouse_down(cx.listener(
                |root, event: &gpui::MouseDownEvent, window, cx| {
                    if root.zen
                        && event.button == MouseButton::Left
                        && event.modifiers.platform
                        && event.modifiers.alt
                    {
                        window.start_window_move();
                        cx.stop_propagation();
                    }
                },
            ))
            .child({
                let root = cx.entity();
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let on_move = window.listener_for(&root, Self::resize_drag_move);
                        window.on_mouse_event(
                            move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    on_move(event, window, cx);
                                }
                            },
                        );
                        let on_up = window.listener_for(
                            &root,
                            |root, event: &gpui::MouseUpEvent, _, cx| {
                                if event.button == MouseButton::Left
                                    && (root.resizing_sidebar || root.dragging.is_some())
                                {
                                    root.finish_resize_drag(cx);
                                    cx.stop_propagation();
                                }
                            },
                        );
                        window.on_mouse_event(
                            move |event: &gpui::MouseUpEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture {
                                    on_up(event, window, cx);
                                }
                            },
                        );
                    },
                )
                .absolute()
                .size_full()
            })
            .when(!self.zen, |e| {
                e.child(div().h(px(inset)).flex_shrink_0())
                    .child(self.titlebar(show_sidebar, sidebar_width, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .when(show_sidebar, |e| {
                        e.child(self.sidebar(sidebar_width, cx))
                            .child(self.sidebar_resize_handle(cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .when(!self.zen && !show_sidebar, |e| e.ml(px(inset)))
                            .when(!self.zen, |e| {
                                e.mr(px(inset))
                                    .mb(px(inset))
                                    .rounded_b(px(p.shell_radius()))
                                    .overflow_hidden()
                                    .px(px(1.0))
                                    .pb(px(1.0))
                            })
                            .child(div().flex_1().min_h_0().min_w_0().children(content).when(
                                self.tabs.is_empty(),
                                |element| {
                                    element.child(
                                        div()
                                            .size_full()
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .justify_center()
                                            .gap_3()
                                            .child(self.t(
                                                if self.follow_settings.enabled
                                                    && self.follow_settings.show_herdr_info
                                                {
                                                    "Waiting for a Herdr agent"
                                                } else {
                                                    "No local terminals"
                                                },
                                            ))
                                            .when(
                                                self.follow_settings.enabled
                                                    && self.follow_settings.show_herdr_info,
                                                |element| {
                                                    element.child(
                                                        self.label(self.follow_status.clone()),
                                                    )
                                                },
                                            )
                                            .child(
                                                self.label("Press ⌘T to open a local terminal."),
                                            ),
                                    )
                                },
                            )),
                    ),
            )
            .when_some(notice, |element, notice| {
                element.child(
                    div()
                        .absolute()
                        .bottom(px(14.0))
                        .right(px(16.0))
                        .max_w(px((viewport_width - 32.0).min(480.0)))
                        .p_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.0))
                        .bg(rgb(p.panel))
                        .child(div().flex_1().min_w_0().child(self.label(notice)))
                        .child(
                            icon_button("dismiss-notice", "close", self.t("Dismiss"), p).on_click(
                                cx.listener(|root, _, window, cx| {
                                    root.notice = None;
                                    root.appearance_notice = None;
                                    if let Some(id) =
                                        root.tabs.get(root.active).map(|tab| tab.active_pane)
                                        && let Some(session) = root
                                            .sessions
                                            .iter_mut()
                                            .find(|session| session.id == id)
                                    {
                                        session.notice = None;
                                        session.focus(window, cx);
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            })
            .when(
                self.zen && self.follow_settings.show_herdr_info,
                |element| {
                    element.child(
                        div()
                            .id("zen-follow-status")
                            .absolute()
                            .top(px(10.0))
                            .right(px(10.0))
                            .h(px(30.0))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(px(8.0))
                            .bg(rgba((p.panel << 8) | 0x26))
                            .when(
                                self.follow_settings.enabled && self.follow_controller.is_pinned(),
                                |element| ui::keyboard_control(element, p).cursor_pointer(),
                            )
                            .on_click(cx.listener(|root, _, window, cx| {
                                if root.follow_settings.enabled
                                    && root.follow_controller.is_pinned()
                                {
                                    root.resume_follow(window, cx);
                                }
                            }))
                            .child(self.follow_status_icon(15.0)),
                    )
                },
            )
            .when_some(self.tab_menu, |element, (id, position)| {
                element.child(self.render_tab_menu(id, position, window, cx))
            })
            .children(self.tab_editor.clone())
            .children(self.pane_editor.as_ref().map(|(_, editor)| editor.clone()))
            .child(toast::layer(&self.toast, p, cx).when(!self.zen, |layer| {
                layer.left(px(shell_left)).right(px(inset))
            }))
            .into_any_element()
    }
}

fn path_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
fn shell_name(shell: &str) -> String {
    path_name(Path::new(shell))
}
fn set_menus(language: locale::Language, cx: &mut App) {
    let t = |text| language.text(text);
    cx.set_menus(vec![
        Menu {
            name: APP_NAME.into(),
            items: vec![
                MenuItem::action(t("About MonoTerm · ONES"), OpenAbout),
                MenuItem::separator(),
                MenuItem::action(t("New Tab"), NewSession),
                MenuItem::action(t("Close Window"), CloseWindow),
                MenuItem::separator(),
                MenuItem::action(t("Settings"), ToggleSettings),
                MenuItem::action(t("Install monoterm CLI"), InstallCli),
                MenuItem::action(t("Quit MonoTerm · ONES"), Quit),
            ],
        },
        Menu {
            name: t("Edit").into(),
            items: vec![
                MenuItem::os_action(t("Copy"), Copy, OsAction::Copy),
                MenuItem::os_action(t("Paste"), Paste, OsAction::Paste),
                MenuItem::os_action(t("Select All"), SelectAll, OsAction::SelectAll),
                MenuItem::action(t("Clear Terminal"), ClearTerminal),
                MenuItem::separator(),
                MenuItem::action(t("Customize tab…"), CustomizeTab),
                MenuItem::action(t("Rename pane…"), RenamePane),
            ],
        },
        Menu {
            name: t("View").into(),
            items: vec![
                MenuItem::action(t("Split Right"), SplitRight),
                MenuItem::action(t("Split Down"), SplitDown),
                MenuItem::action(t("Next Pane"), NextPane),
                MenuItem::action(t("Previous Pane"), PreviousPane),
                MenuItem::action(t("Maximize / Restore Pane"), TogglePaneZoom),
                MenuItem::action(t("Next Tab"), NextSession),
                MenuItem::action(t("Previous Tab"), PreviousSession),
                MenuItem::action(t("Next Agent"), NextAgent),
                MenuItem::action(t("Previous Agent"), PreviousAgent),
                MenuItem::separator(),
                MenuItem::action(t("Toggle Zen Mode"), ToggleZen),
                MenuItem::action(t("Toggle Sidebar"), ToggleSidebar),
                MenuItem::separator(),
                MenuItem::action(t("Herdr agents"), ResumeFollow),
                MenuItem::action(t("Return to local terminals"), ReturnLocal),
                MenuItem::action(t("Open Herdr window"), OpenHerdrWindow),
                MenuItem::separator(),
                MenuItem::action(t("Close Pane"), CloseSession),
                MenuItem::action(t("Close Tab"), CloseTab),
            ],
        },
    ]);
}

fn main_window_options(frame: Option<&window_preferences::WindowFrame>, cx: &App) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.0), px(15.0))),
        }),
        window_background: WindowBackgroundAppearance::Blurred,
        ..window_preferences::WindowFrame::options(frame, None, size(px(1200.), px(780.)), cx)
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.first().is_some_and(|arg| arg == "--control-cli") {
        if let Err(error) = control::cli(&raw_args[1..]) {
            eprintln!("{error}");
            std::process::exit(2);
        }
        return;
    }
    let argument = std::env::args_os().nth(1);
    let awaiting_open_directory = argument.as_deref() == Some("--open-directory-event".as_ref());
    let explicit_directory = argument
        .filter(|_| !awaiting_open_directory)
        .map(PathBuf::from);
    let explicit_directory = match explicit_directory
        .map(|directory| directory.canonicalize())
        .transpose()
    {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("Could not open the requested directory: {error}");
            std::process::exit(2);
        }
    };
    let (terminal_preferences, terminal_notice) = terminal_preferences::TerminalPreferences::load();
    let (directory, directory_notice) =
        match terminal_preferences.startup_directory(explicit_directory.as_deref()) {
            Ok(resolved) => resolved,
            Err(error) => {
                eprintln!("Could not open the terminal directory: {error}");
                std::process::exit(2);
            }
        };
    let terminal_notice = terminal_notice.or(directory_notice);
    let application = Application::new().with_assets(ui::Icons);
    let (sender, directories) = async_channel::unbounded();
    application.on_open_urls(move |urls| {
        for raw in urls {
            if let Ok(url) = url::Url::parse(&raw)
                && url.scheme() == "file"
                && let Ok(path) = url.to_file_path()
                && path.is_dir()
            {
                let _ = sender.try_send(path);
            }
        }
    });
    application.on_reopen(|cx| {
        if cx.windows().is_empty()
            && let Some(state) = cx.try_global::<ApplicationState>()
        {
            TerminalApp::show_main(state.terminal.clone(), None, cx);
        }
    });
    application.run(move |cx: &mut App| {
        if let Err(error) = window_style::set_application_icon() {
            eprintln!("Set application icon: {error}");
        }
        cx.set_quit_mode(QuitMode::Explicit);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &OpenAbout, cx| cx.defer(about::open));
        cx.on_action(|_: &InstallCli, cx| cx.defer(cli_install::from_menu));
        cx.on_action(|_: &NewSession, cx| {
            if let Some(state) = cx.try_global::<ApplicationState>() {
                TerminalApp::show_main(state.terminal.clone(), None, cx);
            }
        });
        cx.on_action(|_: &ReturnLocal, cx| {
            if let Some(state) = cx.try_global::<ApplicationState>() {
                TerminalApp::show_main(state.terminal.clone(), None, cx);
            }
        });
        text_input::init(cx);
        tab_editor::init(cx);
        pane_editor::init(cx);
        ui::init(cx);
        cx.bind_keys([
            KeyBinding::new("cmd-shift-e", CustomizeTab, None),
            KeyBinding::new("escape", DismissTabMenu, Some("TabMenu")),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseActive, None),
            KeyBinding::new("cmd-w", CloseWindow, Some("Settings")),
            KeyBinding::new("cmd-w", CloseWindow, Some("About")),
            KeyBinding::new("cmd-k", ClearTerminal, None),
            KeyBinding::new("enter", settings::ApplyScrollback, Some("ScrollbackInput")),
            KeyBinding::new("enter", settings::ApplyDirectory, Some("DirectoryInput")),
            KeyBinding::new("escape", CloseWindow, Some("About")),
            KeyBinding::new("cmd-shift-w", CloseTab, None),
            KeyBinding::new("cmd-t", NewSession, None),
            KeyBinding::new("ctrl-tab", NextSession, None),
            KeyBinding::new("ctrl-shift-tab", PreviousSession, None),
            KeyBinding::new("cmd-b", ToggleSidebar, None),
            KeyBinding::new("cmd-,", ToggleSettings, None),
            KeyBinding::new("escape", settings::CloseSettings, Some("Settings")),
            KeyBinding::new("cmd-d", SplitRight, None),
            KeyBinding::new("cmd-shift-d", SplitDown, None),
            KeyBinding::new("cmd-]", NextPane, None),
            KeyBinding::new("cmd-[", PreviousPane, None),
            KeyBinding::new("cmd-shift-]", NextAgent, Some("HerdrTerminal")),
            KeyBinding::new("cmd-shift-[", PreviousAgent, Some("HerdrTerminal")),
            KeyBinding::new("cmd-alt-right", NextPane, None),
            KeyBinding::new("cmd-alt-left", PreviousPane, None),
            KeyBinding::new("cmd-shift-enter", TogglePaneZoom, None),
            KeyBinding::new("cmd-shift-z", ToggleZen, None),
            KeyBinding::new("cmd-c", Copy, Some("Terminal")),
            KeyBinding::new("cmd-v", Paste, Some("Terminal")),
            KeyBinding::new("cmd-a", SelectAll, Some("Terminal")),
            KeyBinding::new("cmd-=", IncreaseFont, None),
            KeyBinding::new("cmd-+", IncreaseFont, None),
            KeyBinding::new("cmd--", DecreaseFont, None),
            KeyBinding::new("cmd-0", ResetFont, None),
            KeyBinding::new("cmd-shift-r", Restart, None),
        ]);
        cx.bind_keys((0..9).map(|index| {
            KeyBinding::new(&format!("cmd-{}", index + 1), SelectTab { index }, None)
        }));
        let layout = window_preferences::WindowPreferences::load();
        match cx.open_window(
            main_window_options(layout.0.main_frame.as_ref(), cx),
            |window, cx| {
                let terminal = cx.new(|cx| {
                    let explicit_directory = explicit_directory.is_some();
                    TerminalApp::new(
                        directory,
                        awaiting_open_directory,
                        explicit_directory,
                        terminal_preferences,
                        terminal_notice,
                        layout,
                        window,
                        cx,
                    )
                });
                cx.set_global(ApplicationState {
                    terminal: terminal.clone(),
                    about_window: None,
                });
                terminal
            },
        ) {
            Ok(_) => {
                cx.activate(true);
                cx.spawn(async move |cx| {
                    while let Ok(directory) = directories.recv().await {
                        if cx
                            .update(|cx| {
                                let terminal = cx.global::<ApplicationState>().terminal.clone();
                                TerminalApp::show_main(terminal, Some(directory), cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                eprintln!("Open terminal window: {error}");
                cx.quit();
            }
        }
    });
}
