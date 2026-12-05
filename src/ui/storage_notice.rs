//! Quiet, inline C: storage reminders below the sidebar navigation.

use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Vec2};

use crate::app::LumenApp;
use crate::shell::storage::{RegisteredUninstall, StorageFinding, UninstallEntry};
use crate::theme::{self, Theme};
use crate::ui::{icons, widgets};

impl LumenApp {
    pub(crate) fn refresh_storage_reminders(&mut self, ctx: &egui::Context) {
        if self.settings.c_drive_storage_reminders {
            self.storage_scanner.refresh(ctx, &self.settings.ignored_storage_apps);
        }
    }

    pub(crate) fn set_storage_reminders_enabled(&mut self, enabled: bool, ctx: &egui::Context) {
        self.settings.c_drive_storage_reminders = enabled;
        self.storage_expanded = false;
        self.storage_details = None;
        self.storage_uninstall_confirmation = None;
        self.last_save = 0.0; // Commit the preference at the end of this frame.
        if enabled {
            self.refresh_storage_reminders(ctx);
        } else {
            self.storage_scanner.clear();
        }
    }

    pub(crate) fn paint_storage_notice(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        clicked_outside: bool,
        overlay_open: bool,
    ) {
        if !self.settings.c_drive_storage_reminders {
            return;
        }
        self.storage_scanner.items.retain(|item| !self.settings.ignored_storage_apps.contains(&item.id));
        if self.storage_scanner.items.is_empty() {
            self.storage_uninstall_confirmation = None;
            return;
        }
        let items = std::mem::take(&mut self.storage_scanner.items);
        let t = self.theme.clone();
        let mut open_path = None;
        let mut open_uninstall = false;
        let mut launch_uninstaller = None;
        let mut copy_uninstall_name = None;
        let mut ignore = None;
        let mut disable = false;
        ui.push_id("c-drive-storage-notice", |ui| {
            let available = ui.available_rect_before_wrap();
            let bounds = Rect::from_min_max(
                available.min + Vec2::new(8.0, 0.0),
                Pos2::new(available.left() + width, available.bottom()),
            );
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(bounds).layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let fill = if t.dark { Color32::from_rgb(41, 42, 48) } else { Color32::from_rgb(250, 250, 252) };
                    let edge = if t.dark { Color32::from_rgb(65, 66, 74) } else { Color32::from_rgb(220, 221, 228) };
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(Stroke::new(1.0, edge))
                        .corner_radius(9)
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width((width - 34.0).max(100.0));
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
                                paint_header(ui, &t, items.len());
                                ui.add_space(9.0);
                                let count = if self.storage_expanded { items.len() } else { items.len().min(3) };
                                egui::ScrollArea::vertical()
                                    .id_salt("storage-apps")
                                    .max_height(248.0)
                                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for item in items.iter().take(count) {
                                            ui.push_id(&item.id, |ui| {
                                                let selected = self.storage_details.as_deref() == Some(&item.id);
                                                let response = app_row(ui, &t, item, selected);
                                                if self.storage_notice_activated(
                                                    ui,
                                                    &response,
                                                    clicked_outside,
                                                    overlay_open,
                                                ) {
                                                    self.storage_details =
                                                        if selected { None } else { Some(item.id.clone()) };
                                                    self.storage_uninstall_confirmation = None;
                                                }
                                                if self.storage_details.as_deref() == Some(&item.id) {
                                                    egui::Frame::new()
                                                        .fill(t.surface_alt)
                                                        .corner_radius(5)
                                                        .inner_margin(8)
                                                        .show(ui, |ui| {
                                                            for location in &item.locations {
                                                                ui.label(
                                                                    egui::RichText::new(location.kind.label())
                                                                        .size(10.0)
                                                                        .color(t.text_tertiary),
                                                                );
                                                                let text = location.path.to_string_lossy();
                                                                let response =
                                                                    text_action(ui, &t, &text, t.accent_text, 10.0)
                                                                        .on_hover_text(text.as_ref());
                                                                if self.storage_notice_activated(
                                                                    ui,
                                                                    &response,
                                                                    clicked_outside,
                                                                    overlay_open,
                                                                ) {
                                                                    open_path = Some(location.path.clone());
                                                                }
                                                                ui.add_space(4.0);
                                                            }
                                                            if let Some(UninstallEntry { direct: Some(target), name }) =
                                                                &item.uninstall
                                                            {
                                                                launch_uninstaller = self.paint_direct_uninstall(
                                                                    ui,
                                                                    &t,
                                                                    target,
                                                                    name,
                                                                    clicked_outside,
                                                                    overlay_open,
                                                                );
                                                            } else if let Some(UninstallEntry { name, .. }) =
                                                                &item.uninstall
                                                            {
                                                                let response = text_action(
                                                                    ui,
                                                                    &t,
                                                                    "去卸载",
                                                                    t.accent_text,
                                                                    11.0,
                                                                )
                                                                .on_hover_text(
                                                                    "打开 Windows 的“已安装的应用”，选择此软件卸载",
                                                                );
                                                                if self.storage_notice_activated(
                                                                    ui,
                                                                    &response,
                                                                    clicked_outside,
                                                                    overlay_open,
                                                                ) {
                                                                    open_uninstall = true;
                                                                }
                                                                let response = text_action(
                                                                    ui,
                                                                    &t,
                                                                    "复制软件名",
                                                                    t.text_secondary,
                                                                    10.5,
                                                                )
                                                                .on_hover_text(name.as_str());
                                                                if self.storage_notice_activated(
                                                                    ui,
                                                                    &response,
                                                                    clicked_outside,
                                                                    overlay_open,
                                                                ) {
                                                                    copy_uninstall_name = Some(name.clone());
                                                                }
                                                            }
                                                            let response = text_action(
                                                                ui,
                                                                &t,
                                                                "忽略此软件",
                                                                t.text_tertiary,
                                                                10.5,
                                                            );
                                                            if self.storage_notice_activated(
                                                                ui,
                                                                &response,
                                                                clicked_outside,
                                                                overlay_open,
                                                            ) {
                                                                ignore = Some(item.id.clone());
                                                            }
                                                        });
                                                    ui.add_space(5.0);
                                                }
                                            });
                                        }
                                    });
                                ui.add_space(5.0);
                                let (rule, _) =
                                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                                ui.painter()
                                    .line_segment([rule.left_top(), rule.right_top()], Stroke::new(1.0, t.divider));
                                ui.add_space(4.0);
                                let label = if self.storage_expanded {
                                    "收起列表".to_string()
                                } else if items.len() > 3 {
                                    format!("查看全部 {} 个软件", items.len())
                                } else if self.storage_details.is_some() {
                                    "收起详情".to_string()
                                } else {
                                    "查看位置".to_string()
                                };
                                let response = text_action(ui, &t, &label, t.accent_text, 11.0);
                                let icon =
                                    if self.storage_expanded || (items.len() <= 3 && self.storage_details.is_some()) {
                                        icons::CHEVRON_UP
                                    } else {
                                        icons::CHEVRON_DOWN
                                    };
                                widgets::icon_at(
                                    ui.painter(),
                                    Pos2::new(response.rect.right() - 5.0, response.rect.center().y),
                                    icon,
                                    10.0,
                                    t.accent_text,
                                );
                                if self.storage_notice_activated(ui, &response, clicked_outside, overlay_open) {
                                    self.storage_uninstall_confirmation = None;
                                    if items.len() > 3 || self.storage_expanded {
                                        self.storage_expanded = !self.storage_expanded;
                                        if !self.storage_expanded {
                                            self.storage_details = None;
                                        }
                                    } else {
                                        self.storage_details = if self.storage_details.is_some() {
                                            None
                                        } else {
                                            Some(items[0].id.clone())
                                        };
                                    }
                                }
                                let response = text_action(ui, &t, "以后不再显示", t.text_tertiary, 10.5);
                                if self.storage_notice_activated(ui, &response, clicked_outside, overlay_open) {
                                    disable = true;
                                }
                            });
                        });
                },
            );
        });
        self.storage_scanner.items = items;
        if let Some(id) = ignore {
            if !self.settings.ignored_storage_apps.contains(&id) {
                self.settings.ignored_storage_apps.push(id.clone());
            }
            self.storage_scanner.items.retain(|item| item.id != id);
            self.storage_details = None;
            self.storage_uninstall_confirmation = None;
            self.last_save = 0.0;
        }
        if disable {
            self.set_storage_reminders_enabled(false, ui.ctx());
        }
        if let Some(path) = open_path {
            self.navigate_to_path(&path);
        }
        if let Some(target) = launch_uninstaller {
            match target.launch() {
                Ok(Some(process)) => {
                    self.storage_scanner.refresh_after_uninstall(ui.ctx(), &self.settings.ignored_storage_apps, process)
                }
                Ok(None) => {}
                Err(err) => self.toast_error(format!("{err:#}")),
            }
        }
        if let Some(name) = copy_uninstall_name {
            match crate::shell::clipboard::set_text(&name) {
                Ok(()) => self.toast("已复制软件名"),
                Err(err) => self.toast_error(format!("无法复制软件名：{err:#}")),
            }
        }
        if open_uninstall && let Err(err) = crate::shell::ops::open_installed_apps() {
            self.toast_error(format!("无法打开 Windows 的“已安装的应用”：{err:#}"));
        }
    }

    fn paint_direct_uninstall(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        target: &RegisteredUninstall,
        name: &str,
        clicked_outside: bool,
        overlay_open: bool,
    ) -> Option<RegisteredUninstall> {
        if self.storage_uninstall_confirmation.as_ref() != Some(target) {
            let response = text_action(ui, theme, "卸载软件", theme.danger, 11.0);
            if self.storage_notice_activated(ui, &response, clicked_outside, overlay_open) {
                self.storage_uninstall_confirmation = Some(target.clone());
            }
            return None;
        }

        ui.push_id("confirm-uninstall", |ui| {
            ui.label(egui::RichText::new(format!("启动「{name}」的卸载程序？")).size(10.5).color(theme.text));
            let confirm = text_action(ui, theme, "确认启动卸载", theme.danger, 11.0);
            let cancel = text_action(ui, theme, "取消", theme.text_secondary, 10.5);
            if self.storage_notice_activated(ui, &confirm, clicked_outside, overlay_open) {
                return self.storage_uninstall_confirmation.take();
            }
            if self.storage_notice_activated(ui, &cancel, clicked_outside, overlay_open) {
                self.storage_uninstall_confirmation = None;
            }
            None
        })
        .inner
    }

    fn storage_notice_activated(
        &mut self,
        ui: &egui::Ui,
        response: &Response,
        clicked_outside: bool,
        overlay_open: bool,
    ) -> bool {
        if response.has_focus() {
            if clicked_outside || overlay_open {
                ui.ctx().memory_mut(|m| m.surrender_focus(response.id));
            } else {
                self.sidebar_focused = true;
            }
        }
        !overlay_open
            && (response.clicked()
                || (response.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))))
    }
}

fn paint_header(ui: &mut egui::Ui, t: &Theme, count: usize) {
    let width = ui.available_width();
    let show_count = width >= 174.0;
    let title_width = width - if show_count { 61.0 } else { 28.0 };
    let title = widgets::galley_wrap(ui, "C 盘存储提醒", theme::semibold(12.5), t.text, title_width.max(45.0), 2);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, title.size().y.max(20.0)), Sense::hover());
    let amber = if t.dark { Color32::from_rgb(229, 189, 117) } else { Color32::from_rgb(149, 99, 28) };
    let tint = if t.dark { Color32::from_rgb(61, 53, 41) } else { Color32::from_rgb(245, 236, 217) };
    let icon = Rect::from_min_size(rect.left_center() - Vec2::new(0.0, 10.0), Vec2::splat(20.0));
    ui.painter().rect_filled(icon, CornerRadius::same(6), tint);
    widgets::icon_at(ui.painter(), icon.center(), icons::INFO, 12.0, amber);
    widgets::galley_at(
        ui.painter(),
        Pos2::new(rect.left() + 28.0, rect.center().y - title.size().y * 0.5),
        title,
        t.text,
    );
    if show_count {
        widgets::text_right(
            ui,
            ui.painter(),
            Rect::from_min_max(Pos2::new(rect.right() - 30.0, rect.top()), rect.max),
            &format!("{count} 个"),
            theme::font(10.0),
            t.text_tertiary,
        );
    }
}

fn app_row(ui: &mut egui::Ui, t: &Theme, item: &StorageFinding, expanded: bool) -> Response {
    let width = ui.available_width();
    let name_width = (width * 0.36).clamp(40.0, 90.0);
    let name = widgets::galley_wrap(ui, &item.name, theme::font(11.5), t.text, name_width - 4.0, 2);
    let summary = widgets::galley_wrap(
        ui,
        item.summary(),
        theme::font(10.5),
        t.text_secondary,
        (width - name_width - 15.0).max(30.0),
        2,
    );
    let height = 28.0f32.max(name.size().y + 8.0).max(summary.size().y + 8.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if response.hovered() || expanded {
        ui.painter().rect_filled(rect, CornerRadius::same(4), t.hover);
    }
    if response.has_focus() {
        widgets::stroke_rect(ui.painter(), rect, 4, Stroke::new(1.0, t.accent));
    }
    widgets::galley_at(ui.painter(), Pos2::new(rect.left(), rect.center().y - name.size().y * 0.5), name, t.text);
    widgets::galley_at(
        ui.painter(),
        Pos2::new(rect.left() + name_width, rect.center().y - summary.size().y * 0.5),
        summary,
        t.text_secondary,
    );
    widgets::icon_at(
        ui.painter(),
        Pos2::new(rect.right() - 5.0, rect.center().y),
        if expanded { icons::CHEVRON_UP } else { icons::CHEVRON_RIGHT },
        8.0,
        t.text_tertiary,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            ui.is_enabled(),
            format!("{}，{}在 C 盘", item.name, item.summary()),
        )
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn text_action(ui: &mut egui::Ui, t: &Theme, label: &str, color: Color32, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(4), t.hover);
    }
    if response.has_focus() {
        widgets::stroke_rect(ui.painter(), rect, 4, Stroke::new(1.0, t.accent));
    }
    widgets::text_left(ui, ui.painter(), rect.shrink2(Vec2::new(0.0, 2.0)), label, theme::font(size), color, 0.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::Settings;
    use crate::shell::storage::{StorageKind, StorageLocation};
    use egui::epaint::Shape;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn fixture() -> (Com, LumenApp, egui::Context) {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let settings = Settings { tabs: vec![env!("CARGO_MANIFEST_DIR").into()], ..Default::default() };
        let mut app = LumenApp::with_context(&ctx, settings);
        app.last_save = f64::INFINITY;
        app.storage_scanner.items = ["微信", "QQ", "剪映", "网易云音乐", "腾讯会议"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut locations = vec![StorageLocation {
                    kind: StorageKind::Installation,
                    path: r"C:\Program Files\Tencent\Weixin".into(),
                }];
                if i == 0 {
                    locations.push(StorageLocation {
                        kind: StorageKind::ChatHistory,
                        path: r"C:\Users\Demo\Documents\xwechat_files\wxid\db_storage".into(),
                    });
                }
                StorageFinding {
                    id: format!("app-{i}"),
                    name: (*name).into(),
                    locations,
                    uninstall: (i == 0).then(|| UninstallEntry { name: "微信 4.2.1".into(), direct: None }),
                }
            })
            .collect();
        (Com, app, ctx)
    }

    fn render(
        app: &mut LumenApp,
        ctx: &egui::Context,
        width: f32,
        events: Vec<egui::Event>,
        capture: Option<&str>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 600.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_pass(raw, |ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("storage-test"),
                egui::UiBuilder::new().max_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 600.0))),
            );
            app.paint_storage_notice(&mut ui, width, false, false);
        });
        if let Some(name) = capture
            && std::env::var_os("LUMEN_STORAGE_CAPTURE").is_some()
        {
            export_capture(ctx, &output, width, name);
        }
        output.textures_delta.clear();
        std::mem::take(&mut output.shapes)
    }

    fn text_position(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<Pos2> {
        shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(text) if text.galley.job.text == label => {
                let center = text.pos + text.galley.rect.size() * 0.5;
                shape.clip_rect.contains(center).then_some(center)
            }
            _ => None,
        })
    }

    fn click(app: &mut LumenApp, ctx: &egui::Context, width: f32, point: Pos2) {
        for pressed in [true, false] {
            render(
                app,
                ctx,
                width,
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                None,
            );
        }
    }

    #[test]
    fn storage_notice_expands_ignores_and_disables_without_modal() {
        let (_com, mut app, ctx) = fixture();
        let mut shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "微信").is_some());
        assert!(text_position(&shapes, "腾讯会议").is_none());
        click(&mut app, &ctx, 234.0, text_position(&shapes, "查看全部 5 个软件").unwrap());
        shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(app.storage_expanded);
        assert!(text_position(&shapes, "腾讯会议").is_some());
        click(&mut app, &ctx, 234.0, text_position(&shapes, "微信").unwrap());
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        app.storage_scanner.items[0].locations[0].path = directory.clone();
        shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "聊天记录").is_some());
        assert!(text_position(&shapes, "去卸载").is_some());
        assert!(text_position(&shapes, "复制软件名").is_some());
        click(&mut app, &ctx, 234.0, text_position(&shapes, &directory.to_string_lossy()).unwrap());
        assert_eq!(app.current_dir().as_deref(), Some(directory.as_path()));
        shapes = render(&mut app, &ctx, 234.0, vec![], None);
        click(&mut app, &ctx, 234.0, text_position(&shapes, "忽略此软件").unwrap());
        assert_eq!(app.settings.ignored_storage_apps, ["app-0"]);
        shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "微信").is_none());
        click(&mut app, &ctx, 234.0, text_position(&shapes, "以后不再显示").unwrap());
        assert!(!app.settings.c_drive_storage_reminders);
        assert!(app.storage_scanner.items.is_empty());
        assert!(app.dialog.is_none());
        assert!(!app.settings_open);
        shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "C 盘存储提醒").is_none());
        let saved = serde_json::to_string(&app.settings).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.c_drive_storage_reminders);
        assert_eq!(loaded.ignored_storage_apps, ["app-0"]);
    }

    #[test]
    #[ignore = "opens Windows Settings; run explicitly for the uninstall handoff smoke test"]
    fn storage_notice_uninstall_opens_windows_settings() {
        let (_com, mut app, ctx) = fixture();
        app.storage_details = Some("app-0".into());
        let shapes = render(&mut app, &ctx, 234.0, vec![], None);
        let action = text_position(&shapes, "去卸载").unwrap();
        click(&mut app, &ctx, 234.0, action);
        assert!(app.toasts.is_empty(), "Windows Settings failed to open");
    }

    #[test]
    fn direct_uninstall_asks_for_confirmation_before_launch() {
        let (_com, mut app, ctx) = fixture();
        let target = RegisteredUninstall::fixture();
        app.storage_scanner.items[0].uninstall =
            Some(UninstallEntry { name: "示例软件".into(), direct: Some(target.clone()) });
        app.storage_details = Some("app-0".into());

        let shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "确认启动卸载").is_none());
        click(&mut app, &ctx, 234.0, text_position(&shapes, "卸载软件").unwrap());
        assert_eq!(app.storage_uninstall_confirmation.as_ref(), Some(&target));
        assert!(app.toasts.is_empty(), "an attempt to launch the synthetic target would report an error");

        let shapes = render(&mut app, &ctx, 234.0, vec![], None);
        assert!(text_position(&shapes, "确认启动卸载").is_some());
        click(&mut app, &ctx, 234.0, text_position(&shapes, "取消").unwrap());
        assert!(app.storage_uninstall_confirmation.is_none());
    }

    #[test]
    fn storage_notice_stays_within_sidebar_at_supported_widths() {
        for dark in [false, true] {
            for width in [162.0, 234.0, 402.0] {
                for expanded in [false, true] {
                    let (_com, mut app, ctx) = fixture();
                    app.theme = Theme::new(dark, 0x00D4_7800);
                    theme::apply_style(&ctx, &app.theme);
                    app.storage_expanded = expanded;
                    app.storage_details = expanded.then(|| "app-0".into());
                    let name = format!(
                        "storage-{}-{}{}",
                        if dark { "dark" } else { "light" },
                        width as u32 + 18,
                        if expanded { "-expanded" } else { "" }
                    );
                    let shapes = render(&mut app, &ctx, width, vec![], Some(&name));
                    for shape in &shapes {
                        let bounds = shape.shape.visual_bounding_rect();
                        assert!(
                            bounds.is_negative() || (bounds.left() >= -1.0 && bounds.right() <= width + 1.0),
                            "{name}: shape overflow {bounds:?}, available {width}"
                        );
                    }
                    assert!(text_position(&shapes, "以后不再显示").is_some());
                }
            }
        }
    }

    #[test]
    fn storage_notice_wheel_scrolls_long_list_with_fixed_header_and_actions() {
        let (_com, mut app, ctx) = fixture();
        let item = app.storage_scanner.items[1].clone();
        app.storage_scanner.items = (1..=30)
            .map(|i| StorageFinding {
                id: format!("software-{i}"),
                name: format!("软件 {i:02}"),
                uninstall: None,
                locations: item.locations.clone(),
            })
            .collect();
        app.storage_expanded = true;
        let before = render(&mut app, &ctx, 234.0, vec![], Some("storage-light-252-many"));
        let heading = text_position(&before, "C 盘存储提醒").unwrap();
        let footer = text_position(&before, "以后不再显示").unwrap();
        assert!(text_position(&before, "软件 01").is_some());
        assert!(text_position(&before, "软件 30").is_none());
        render(
            &mut app,
            &ctx,
            234.0,
            vec![
                egui::Event::PointerMoved(Pos2::new(100.0, 100.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    delta: Vec2::new(0.0, -1000.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            None,
        );
        let mut after = Vec::new();
        for _ in 0..30 {
            after = render(&mut app, &ctx, 234.0, vec![], None);
        }
        assert!(text_position(&after, "软件 01").is_none());
        assert!(text_position(&after, "软件 30").is_some());
        assert_eq!(text_position(&after, "C 盘存储提醒"), Some(heading));
        assert_eq!(text_position(&after, "以后不再显示"), Some(footer));
    }

    // Optional export of actual egui triangles and font atlas for visual QA.
    // Kept under target; it never loads or writes the user's configuration.
    fn export_capture(ctx: &egui::Context, output: &egui::FullOutput, width: f32, name: &str) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/storage-previews");
        std::fs::create_dir_all(&dir).unwrap();
        for (id, deltas) in &output.textures_delta.set {
            if *id == egui::TextureId::Managed(0) {
                let mut texture = None;
                for delta in deltas {
                    let egui::ImageData::Color(atlas) = &delta.image;
                    let bytes: Vec<u8> = atlas.pixels.iter().flat_map(|c| c.to_array()).collect();
                    let patch = image::RgbaImage::from_raw(atlas.size[0] as u32, atlas.size[1] as u32, bytes).unwrap();
                    if let Some([x, y]) = delta.pos {
                        image::imageops::replace(
                            texture.as_mut().expect("capture needs a fresh font atlas"),
                            &patch,
                            x as i64,
                            y as i64,
                        );
                    } else {
                        texture = Some(patch);
                    }
                }
                texture.unwrap().save(dir.join(format!("{name}-atlas.png"))).unwrap();
            }
        }
        let meshes: Vec<_> = ctx.tessellate(output.shapes.clone(),output.pixels_per_point).into_iter().filter_map(|primitive| {
            let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else { return None };
            let vertices: Vec<_> = mesh.vertices.iter().map(|v| {
                let c = v.color.to_array();
                [v.pos.x,v.pos.y,v.uv.x,v.uv.y,c[0] as f32,c[1] as f32,c[2] as f32,c[3] as f32]
            }).collect();
            Some(serde_json::json!({"vertices":vertices,"indices":mesh.indices,
                "clip":[primitive.clip_rect.min.x,primitive.clip_rect.min.y,primitive.clip_rect.max.x,primitive.clip_rect.max.y]}))
        }).collect();
        std::fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_vec(&serde_json::json!({"width":width,"height":420,"meshes":meshes})).unwrap(),
        )
        .unwrap();
    }
}
