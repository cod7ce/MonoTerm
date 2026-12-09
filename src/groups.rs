use crate::{
    TerminalApp,
    appearance::Palette,
    layout::{TabAppearance, TabIcon},
    tab_editor::Target,
    ui, window_chrome,
};
use gpui::{Context, Div, MouseButton, Render, Window, div, prelude::*, px, rgb};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct TabGroup {
    pub id: usize,
    pub appearance: TabAppearance,
    pub collapsed: bool,
}

impl Default for TabGroup {
    fn default() -> Self {
        Self {
            id: 0,
            appearance: TabAppearance::default(),
            collapsed: false,
        }
    }
}

pub(super) fn load() -> Vec<TabGroup> {
    crate::appearance::config_directory()
        .ok()
        .and_then(|dir| fs::read(dir.join("tab-groups.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn save(groups: &[TabGroup]) {
    if let Ok(dir) = crate::appearance::config_directory() {
        let path = dir.join("tab-groups.json");
        if let Ok(mut bytes) = serde_json::to_vec_pretty(groups) {
            bytes.push(b'\n');
            let _ = crate::appearance::write_atomic(&path, &bytes);
        }
    }
}

pub(super) struct DraggedTab(pub usize, pub String);
pub(super) struct DraggedGroup(pub usize, pub String);
pub(super) struct DragLabel(pub String, pub Palette);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .rounded_md()
            .bg(rgb(self.1.panel))
            .text_color(rgb(self.1.text))
            .child(self.0.clone())
    }
}

impl TerminalApp {
    pub(super) fn create_group(&mut self, appearance: TabAppearance) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        self.sidebar_order.push(id);
        self.groups.push(TabGroup {
            id,
            appearance,
            collapsed: false,
        });
        save(&self.groups);
        id
    }

    pub(super) fn position_group(
        &mut self,
        id: usize,
        after: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if after == Some(id) {
            return;
        }
        self.sidebar_order.retain(|item| *item != id);
        let index = after
            .and_then(|target| self.sidebar_order.iter().position(|item| *item == target))
            .map_or(0, |index| index + 1);
        self.sidebar_order.insert(index, id);
        self.groups
            .sort_by_key(|group| self.sidebar_order.iter().position(|item| *item == group.id));
        save(&self.groups);
        cx.notify();
    }

    pub(super) fn delete_group(&mut self, id: usize) {
        let mut members = Vec::new();
        for tab in &mut self.tabs {
            if tab.group == Some(id) {
                tab.group = None;
                members.push(tab.id);
            }
        }
        self.sidebar_order.retain(|item| !members.contains(item));
        if let Some(index) = self.sidebar_order.iter().position(|item| *item == id) {
            self.sidebar_order.splice(index..=index, members);
        }
        self.groups.retain(|group| group.id != id);
        save(&self.groups);
    }

    pub(super) fn save_group(&mut self, id: Option<usize>, appearance: TabAppearance) {
        match id {
            Some(id) => {
                if let Some(group) = self.groups.iter_mut().find(|group| group.id == id) {
                    group.appearance = appearance;
                    save(&self.groups);
                }
            }
            None if appearance.title.is_some() => {
                self.create_group(appearance);
            }
            None => {}
        }
    }

    pub(super) fn edit_group(
        &mut self,
        id: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let appearance = self
            .groups
            .iter()
            .find(|group| Some(group.id) == id)
            .map(|group| group.appearance.clone())
            .unwrap_or_default();
        self.edit_appearance(
            Target::Group(id),
            appearance,
            self.t("Tab group").into(),
            window,
            cx,
        );
    }

    pub(super) fn move_tab(&mut self, id: usize, group: Option<usize>, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.group = group;
            self.follow_controller.mark_used(id);
            cx.notify();
        }
    }

    pub(super) fn group_row(
        &self,
        group: &TabGroup,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = group.id;
        let selected = group.collapsed
            && self
                .tabs
                .get(self.active)
                .is_some_and(|tab| tab.group == Some(id));
        let count = self.tabs.iter().filter(|tab| tab.group == Some(id)).count();
        let label = group
            .appearance
            .title
            .clone()
            .unwrap_or_else(|| self.t("Tab group").into());
        let palette = self.palette;
        window_chrome::sidebar_row(("group", id), selected, true, self.palette)
            .on_drag(DraggedGroup(id, label.clone()), move |drag, _, _, cx| {
                cx.new(|_| DragLabel(drag.1.clone(), palette))
            })
            .on_drop(cx.listener(move |root, drag: &DraggedGroup, _, cx| {
                root.position_group(drag.0, Some(id), cx);
            }))
            .on_click(cx.listener(move |root, _, _, cx| {
                if let Some(group) = root.groups.iter_mut().find(|group| group.id == id) {
                    group.collapsed = !group.collapsed;
                    save(&root.groups);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |root, event: &gpui::MouseDownEvent, window, cx| {
                    root.open_sidebar_menu(id, event.position, window, cx);
                }),
            )
            .on_drop(cx.listener(move |root, drag: &DraggedTab, _, cx| {
                root.move_tab(drag.0, Some(id), cx)
            }))
            .child(
                ui::icon(if group.collapsed {
                    "chevron"
                } else {
                    "chevron-down"
                })
                .size(px(10.0)),
            )
            .child(ui::icon(group.appearance.icon.unwrap_or(TabIcon::Folder).name()).size(px(14.0)))
            .child(window_chrome::sidebar_label(selected, true, self.palette).child(label))
            .child(self.label(count.to_string()))
    }
}
