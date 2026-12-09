use crate::{
    TerminalApp,
    appearance::Palette,
    layout::{TabAppearance, TabIcon},
    tab_editor::Target,
    ui, window_chrome,
};
use gpui::{
    Animation, AnimationExt, Context, Div, MouseButton, Render, Window, div, prelude::*, px, rgb,
};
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

#[derive(Clone, Copy)]
pub(super) struct SidebarDrag {
    pub id: usize,
    pub group: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Before(usize, Option<usize>),
    After(usize, Option<usize>),
    Into(usize),
    First,
}

impl Destination {
    fn parent(self) -> Option<usize> {
        match self {
            Self::Before(_, parent) | Self::After(_, parent) => parent,
            Self::Into(id) => Some(id),
            Self::First => None,
        }
    }

    fn accepts(self, drag: SidebarDrag) -> bool {
        !(drag.group && self.parent().is_some())
            && match self {
                Self::Before(id, _) | Self::After(id, _) => drag.id != id,
                _ => true,
            }
    }
}

pub(super) struct DragLabel(String, &'static str, Palette, gpui::Point<gpui::Pixels>);
pub(super) const DROP_FLASH: std::time::Duration = std::time::Duration::from_millis(380);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.3.x + px(12.)).pt(self.3.y + px(8.)).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(28.))
                .max_w(px(220.))
                .shadow_md()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(self.2.accent))
                .bg(rgb(self.2.panel))
                .text_color(rgb(self.2.text))
                .text_size(px(12.))
                .child(ui::icon(self.1).size(px(14.)))
                .child(div().truncate().child(self.0.clone()))
                .with_animation(
                    "sidebar-drag-lift",
                    Animation::new(std::time::Duration::from_millis(130)),
                    |card, progress| card.opacity(0.65 + progress * 0.35),
                ),
        )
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

    pub(super) fn place_item(
        &mut self,
        drag: SidebarDrag,
        destination: Destination,
        cx: &mut Context<Self>,
    ) {
        if !destination.accepts(drag) {
            return;
        }
        self.sidebar_order.retain(|item| *item != drag.id);
        let index = match destination {
            Destination::Before(target, _) | Destination::After(target, _) => self
                .sidebar_order
                .iter()
                .position(|item| *item == target)
                .map(|index| index + usize::from(matches!(destination, Destination::After(..))))
                .unwrap_or(self.sidebar_order.len()),
            Destination::Into(_) => self.sidebar_order.len(),
            Destination::First => 0,
        };
        self.sidebar_order.insert(index, drag.id);
        if drag.group {
            self.groups
                .sort_by_key(|group| self.sidebar_order.iter().position(|item| *item == group.id));
            save(&self.groups);
        } else if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == drag.id) {
            tab.group = destination.parent();
            self.follow_controller.mark_used(drag.id);
        }
        let highlight = destination
            .parent()
            .filter(|id| {
                self.groups
                    .iter()
                    .any(|group| group.id == *id && group.collapsed)
            })
            .unwrap_or(drag.id);
        self.sidebar_drop = Some((highlight, std::time::Instant::now()));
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
        members.sort_by_key(|id| self.sidebar_order.iter().position(|item| item == id));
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

    pub(super) fn draggable_row(
        &self,
        row: gpui::Stateful<Div>,
        drag: SidebarDrag,
        label: String,
        icon: &'static str,
    ) -> gpui::Stateful<Div> {
        let palette = self.palette;
        row.relative()
            .when_some(
                self.sidebar_drop.filter(|(id, _)| *id == drag.id),
                |row, (_, started)| {
                    let remaining =
                        1.0 - (started.elapsed().as_secs_f32() / DROP_FLASH.as_secs_f32()).min(1.0);
                    row.border_1()
                        .border_color(gpui::Hsla::from(rgb(palette.accent)).opacity(remaining))
                },
            )
            .active(move |style| {
                style
                    .shadow_md()
                    .bg(rgb(palette.selected))
                    .border_1()
                    .border_color(rgb(palette.accent))
            })
            .on_drag(drag, move |_, offset, _, cx| {
                cx.new(|_| DragLabel(label.clone(), icon, palette, offset))
            })
    }

    pub(super) fn drop_zone(&self, destination: Destination, cx: &Context<Self>) -> Div {
        let accent = gpui::Hsla::from(rgb(self.palette.accent));
        div()
            .flex_1()
            .min_h_0()
            .drag_over::<SidebarDrag>(move |style, drag, _, _| {
                if !destination.accepts(*drag) {
                    return style;
                }
                let style = style.border_color(accent);
                match destination {
                    Destination::Before(..) => style.border_t_2(),
                    Destination::Into(_) => style.rounded_md().bg(accent.opacity(0.22)).border_1(),
                    Destination::After(..) | Destination::First => style.border_b_2(),
                }
            })
            .on_drop(cx.listener(move |root, drag: &SidebarDrag, _, cx| {
                root.place_item(*drag, destination, cx)
            }))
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
        let icon = group.appearance.icon.unwrap_or(TabIcon::Folder).name();
        self.draggable_row(
            window_chrome::sidebar_row(("group", id), selected, true, self.palette),
            SidebarDrag { id, group: true },
            label.clone(),
            icon,
        )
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
        .child(ui::tab_icon_frame(
            ("group-icon", id),
            icon,
            14.0,
            false,
            rgb(if selected {
                self.palette.accent
            } else {
                self.palette.muted
            }),
            rgb(self.palette.text),
        ))
        .child(
            window_chrome::sidebar_label(selected, true, self.palette)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(self.palette.text))
                .child(label),
        )
        .child(self.label(count.to_string()).flex_shrink_0())
        .child(
            ui::icon(if group.collapsed {
                "chevron"
            } else {
                "chevron-down"
            })
            .size(px(10.0))
            .flex_shrink_0()
            .text_color(rgb(self.palette.muted)),
        )
        .when(cx.has_active_drag(), |row| {
            row.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .child(
                        self.drop_zone(Destination::Before(id, None), cx)
                            .flex_none()
                            .h(px(7.)),
                    )
                    .child(self.drop_zone(Destination::Into(id), cx)),
            )
        })
    }
}
