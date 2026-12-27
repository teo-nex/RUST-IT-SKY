#![forbid(unsafe_code)]
use eframe::egui::{self, *};
use sky_todos::Tasks;

const INK: Color32 = Color32::from_rgb(34, 41, 46);
const GRAY: Color32 = Color32::from_rgb(102, 110, 117);
const RULE: Color32 = Color32::from_rgb(224, 225, 222);
const PAPER: Color32 = Color32::from_rgb(248, 248, 245);
const RED: Color32 = Color32::from_rgb(176, 66, 42);
const MOSS: Color32 = Color32::from_rgb(35, 112, 90);
const WHITE: Color32 = Color32::WHITE;

#[derive(Default)]
struct Desk {
    tasks: Tasks,
    draft: String,
    edit: Option<(u64, String)>,
    focus: bool,
    focus_edit: bool,
}
fn box_at(r: Rect, x: f32, w: f32) -> Rect {
    Rect::from_min_size(r.min + vec2(x, 0.), vec2(w, r.height()))
}
fn line(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}
fn label(ui: &Ui, at: Pos2, text: &str, sz: f32, color: Color32) {
    ui.painter().text(
        at,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(sz),
        color,
    );
}
fn button(ui: &Ui, r: Rect, key: &str, text: &str, selected: bool) -> bool {
    let response = ui
        .interact(r, ui.id().with(key), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let fill = if selected {
        INK
    } else if response.hovered() {
        RULE
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(r, 8, fill);
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(14.),
        if selected { WHITE } else { INK },
    );
    response.clicked()
}
fn check(ui: &Ui, r: Rect, id: u64, on: bool) -> bool {
    let res = ui
        .interact(r, ui.id().with(("check", id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let c = r.center();
    if on {
        ui.painter().circle_filled(c, 10., MOSS);
        ui.painter().add(Shape::line(
            vec![c + vec2(-4.5, 0.), c + vec2(-1., 3.5), c + vec2(5., -3.5)],
            Stroke::new(1.8, WHITE),
        ));
    } else {
        ui.painter().circle_stroke(
            c,
            9.5,
            Stroke::new(1.4, if res.hovered() { MOSS } else { GRAY }),
        );
    }
    res.clicked()
}
fn editor(ui: &mut Ui, r: Rect, text: &mut String, id: &str) -> Response {
    ui.place(
        r,
        TextEdit::singleline(text)
            .id_salt(id)
            .desired_width(r.width())
            .font(FontId::proportional(17.))
            .vertical_align(Align::Center)
            .frame(egui::Frame::NONE)
            .text_color(INK)
            .hint_text(if id == "draft" {
                "What needs to be done?"
            } else {
                ""
            }),
    )
}

impl Desk {
    fn new() -> Self {
        let mut s = Self {
            focus: true,
            ..Self::default()
        };
        s.tasks.hash = "#/".into();
        if std::env::args().any(|arg| arg == "--demo") {
            for title in [
                "Sketch a new cover",
                "Review the Rust port",
                "Pack for the weekend",
                "Call the print shop",
            ] {
                s.tasks.add(title);
            }
            s.tasks.toggle(Some(2), true);
        }
        s
    }
    fn content(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let head = line(ui, 62.);
        let at = head.left_center();
        let p = ui.painter();
        p.rect_filled(
            Rect::from_center_size(at + vec2(18., 0.), Vec2::splat(35.)),
            11,
            RED,
        );
        p.add(Shape::line(
            vec![at + vec2(9., 0.), at + vec2(15., 6.), at + vec2(27., -7.)],
            Stroke::new(3., WHITE),
        ));
        label(ui, at + vec2(49., -1.), "Todos", 32., INK);
        p.text(
            head.right_center(),
            Align2::RIGHT_CENTER,
            "TodoMVC   /   Rust",
            FontId::monospace(13.),
            GRAY,
        );
        ui.add_space(13.);
        let input = line(ui, 58.);
        ui.painter().rect_filled(input, 13, WHITE);
        let add = box_at(input, input.width() - 80., 71.).shrink2(vec2(0., 9.));
        let input_response = editor(
            ui,
            box_at(input, 16., input.width() - 109.),
            &mut self.draft,
            "draft",
        );
        if self.focus || ui.input(|i| i.modifiers.command && i.key_pressed(Key::N)) {
            input_response.request_focus();
            self.focus = false;
        }
        ui.painter().rect_stroke(
            input,
            13,
            Stroke::new(
                1.3,
                if input_response.has_focus() {
                    RED
                } else {
                    RULE
                },
            ),
            StrokeKind::Inside,
        );
        let plus = ui
            .interact(add, ui.id().with("add"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(add, 8, if plus.hovered() { INK } else { RED });
        ui.painter().text(
            add.center(),
            Align2::CENTER_CENTER,
            "+  Add",
            FontId::proportional(16.),
            WHITE,
        );
        if plus.clicked() || input_response.lost_focus() {
            if self.tasks.add(&self.draft) {
                self.draft.clear();
            }
            if plus.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                input_response.request_focus();
            }
        }

        let (counter, clear, all, has) = self.tasks.stats();
        if !has {
            ui.add_space(64.);
            let blank = line(ui, 76.);
            ui.painter().text(
                blank.center() - vec2(0., 12.),
                Align2::CENTER_CENTER,
                "A clear list",
                FontId::proportional(23.),
                INK,
            );
            ui.painter().text(
                blank.center() + vec2(0., 18.),
                Align2::CENTER_CENTER,
                "Type a task above and press Enter.",
                FontId::proportional(16.),
                GRAY,
            );
        } else {
            ui.add_space(19.);
            let filters = line(ui, 36.);
            if check(ui, box_at(filters, 0., 32.), 0, all) {
                self.tasks.toggle(None, !all);
            }
            label(
                ui,
                filters.left_center() + vec2(37., 0.),
                "Toggle all",
                14.,
                GRAY,
            );
            let mut x = filters.width() - 244.;
            for (name, hash, width) in [
                ("All", "#/", 51.),
                ("Active", "#/active", 75.),
                ("Completed", "#/completed", 110.),
            ] {
                if button(
                    ui,
                    box_at(filters, x, width),
                    hash,
                    name,
                    self.tasks.hash == hash,
                ) {
                    self.tasks.hash = hash.into();
                }
                x += width + 4.;
            }
            ui.add_space(12.);
            let ids = self.tasks.visible();
            let free = (ui.available_height() - 83.).max(60.);
            ScrollArea::vertical()
                .max_height(free)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    if ids.is_empty() {
                        let r = line(ui, 74.);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            "No tasks in this view",
                            FontId::proportional(16.),
                            GRAY,
                        );
                    }
                    let mut pending = None;
                    for id in ids {
                        let Some((_, title, done)) =
                            self.tasks.items.iter().find(|row| row.0 == id).cloned()
                        else {
                            continue;
                        };
                        let row = line(ui, 54.);
                        ui.painter()
                            .hline(row.x_range(), row.top(), Stroke::new(1., RULE));
                        if check(ui, box_at(row, 0., 32.), id, done) {
                            self.tasks.toggle(Some(id), !done);
                        }
                        let body = box_at(row, 40., row.width() - 83.);
                        if let Some((editing, buf)) = &mut self.edit
                            && *editing == id
                        {
                            let res = editor(ui, body, buf, "edit");
                            if self.focus_edit {
                                res.request_focus();
                                self.focus_edit = false;
                            }
                            if ui.input(|i| i.key_pressed(Key::Escape)) {
                                self.edit = None;
                            } else if res.lost_focus() {
                                self.tasks.edit(id, buf);
                                self.edit = None;
                            }
                        } else {
                            let res = ui
                                .interact(body, ui.id().with(("item", id)), Sense::click())
                                .on_hover_cursor(CursorIcon::Text)
                                .on_hover_text(&title);
                            let painter =
                                ui.painter().with_clip_rect(body.intersect(ui.clip_rect()));
                            let fg = if done { GRAY } else { INK };
                            let text_rect = painter.text(
                                body.left_center(),
                                Align2::LEFT_CENTER,
                                &title,
                                FontId::proportional(17.),
                                fg,
                            );
                            if done {
                                painter.hline(
                                    text_rect.x_range(),
                                    text_rect.center().y,
                                    Stroke::new(1., fg),
                                );
                            }
                            if res.double_clicked() {
                                pending = Some((id, title));
                            }
                        }
                        let cross = box_at(row, row.width() - 36., 36.);
                        let del = ui
                            .interact(cross, ui.id().with(("del", id)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Delete task");
                        let pen = Stroke::new(1.4, if del.hovered() { RED } else { GRAY });
                        for d in [vec2(4., 4.), vec2(4., -4.)] {
                            ui.painter()
                                .line_segment([cross.center() - d, cross.center() + d], pen);
                        }
                        if del.clicked() {
                            self.tasks.remove(id);
                        }
                    }
                    if let Some(edit) = pending {
                        self.edit = Some(edit);
                        self.focus_edit = true;
                    }
                });
            let foot = line(ui, 53.);
            ui.painter()
                .hline(foot.x_range(), foot.top(), Stroke::new(1., RULE));
            label(ui, foot.left_center() + vec2(5., 0.), &counter, 14., GRAY);
            if clear
                && button(
                    ui,
                    box_at(foot, foot.width() - 148., 148.).shrink2(vec2(0., 9.)),
                    "clear",
                    "Clear completed",
                    false,
                )
            {
                self.tasks.clear();
            }
        }
        let bottom = ui.max_rect().center_bottom() - vec2(0., 9.);
        ui.painter().text(
            bottom,
            Align2::CENTER_CENTER,
            "Double-click to edit    /    Esc to cancel    /    Session only",
            FontId::proportional(13.),
            GRAY,
        );
    }
}
impl eframe::App for Desk {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(30, 18))
                    .fill(PAPER),
            )
            .show(ui, |ui| self.content(ui));
    }
}
fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([616., 570.])
            .with_min_inner_size([490., 400.]),
        ..Default::default()
    };
    eframe::run_native(
        "Sky Todos",
        opts,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(Theme::Light);
            Ok(Box::new(Desk::new()))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Rig {
        ctx: Context,
        desk: Desk,
        time: f64,
    }
    impl Rig {
        fn tick(&mut self, events: Vec<Event>) {
            self.time += 0.025;
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(616., 570.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| {
                CentralPanel::default()
                    .frame(
                        egui::Frame::new()
                            .inner_margin(Margin::symmetric(30, 18))
                            .fill(PAPER),
                    )
                    .show(ui, |ui| self.desk.content(ui));
            });
        }
        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.tick(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                }]);
            }
        }
        fn click(&mut self, x: f32, y: f32) {
            let pos = pos2(x, y);
            self.tick(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.tick(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
            self.tick(vec![]);
        }
        fn type_text(&mut self, s: &str) {
            self.tick(vec![Event::Text(s.into())]);
        }
        fn create() -> Self {
            let mut r = Self {
                ctx: Context::default(),
                desk: Desk::new(),
                time: 1.0,
            };
            r.tick(vec![]);
            r.tick(vec![]);
            r
        }
    }

    #[test]
    fn native_input_filter_and_clear() {
        let mut r = Rig::create();
        r.type_text("  Купить чай  ");
        r.key(Key::Enter);
        assert_eq!(
            r.desk.tasks.items,
            vec![(1, "Купить чай".to_owned(), false)]
        );
        r.type_text("Walk");
        r.click(550., 122.);
        assert_eq!(r.desk.tasks.items.len(), 2);
        r.click(46., 245.);
        assert!(r.desk.tasks.items[0].2);
        r.click(430., 188.);
        assert_eq!(r.desk.tasks.visible(), vec![2]);
        r.click(530., 188.);
        assert_eq!(r.desk.tasks.visible(), vec![1]);
        r.click(500., 298.);
        assert_eq!(r.desk.tasks.items, vec![(2, "Walk".to_owned(), false)]);
        r.click(360., 188.);
        r.click(45., 188.);
        assert!(r.desk.tasks.items[0].2);
        r.click(568., 245.);
        assert!(r.desk.tasks.items.is_empty());
    }
    #[test]
    fn native_edit_cancel_and_commit() {
        let mut r = Rig::create();
        r.type_text("Work");
        r.key(Key::Enter);
        r.click(110., 245.);
        r.click(110., 245.);
        assert!(r.desk.edit.is_some());
        r.type_text(" more");
        r.key(Key::Escape);
        assert!(r.desk.edit.is_none());
        assert_eq!(r.desk.tasks.items[0].1, "Work");
        r.time += 1.;
        r.click(110., 245.);
        r.click(110., 245.);
        r.key(Key::End);
        r.type_text(" now");
        r.key(Key::Enter);
        assert_eq!(r.desk.tasks.items[0].1, "Work now");
    }
}
