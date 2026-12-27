#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod document;
mod render;
mod text;
use document::{File, Mark};
use eframe::egui::*;
use render::{Engine, Page};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
use std::path::PathBuf;

const GREEN: Color32 = Color32::from_rgb(90, 222, 184);
const BG: Color32 = Color32::from_rgb(16, 19, 25);
const PANEL: Color32 = Color32::from_rgb(26, 31, 40);
const MUTED: Color32 = Color32::from_rgb(158, 172, 192);
const TEXT: Color32 = Color32::from_rgb(229, 236, 245);
const ACTIVE: Color32 = Color32::from_rgb(29, 70, 65);
const TOOLS: [&str; 5] = ["Выделить", "Надпись", "Перо", "Маркер", "Ластик"];

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1120., 820.])
            .with_min_inner_size([780., 500.])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Лист",
        opts,
        Box::new(|cc| {
            let ctx = &cc.egui_ctx;
            let mut style = (*ctx.style()).clone();
            style.visuals = Visuals::dark();
            style.visuals.override_text_color = Some(TEXT);
            style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 47, 59);
            style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 63, 78);
            style.visuals.selection.bg_fill = ACTIVE;
            style.spacing.button_padding = vec2(12., 8.);
            style.spacing.item_spacing = vec2(7., 7.);
            style
                .text_styles
                .insert(TextStyle::Button, FontId::proportional(15.));
            style
                .text_styles
                .insert(TextStyle::Body, FontId::proportional(15.));
            ctx.set_style(style);
            let engine = Engine::new().inspect_err(|e| error(&format!("{e:#}")))?;
            let mut app = Viewer::new(engine);
            if let Some(path) = std::env::args_os().nth(1) {
                app.open(ctx, path.into())
            }
            Ok(Box::new(app))
        }),
    )
}
fn error(msg: &str) {
    MessageDialog::new()
        .set_title("Лист")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Error)
        .show();
}
fn primary(ui: &mut Ui, label: &str) -> bool {
    ui.add(
        Button::new(RichText::new(label).color(BG).strong())
            .fill(GREEN)
            .corner_radius(8.)
            .min_size(vec2(0., 36.)),
    )
    .clicked()
}
fn chip(ui: &mut Ui, label: &str, on: bool) -> bool {
    ui.add(
        Button::new(RichText::new(label).color(if on { GREEN } else { TEXT }))
            .fill(if on { ACTIVE } else { Color32::TRANSPARENT })
            .corner_radius(7.),
    )
    .clicked()
}
fn boxes(chars: &[render::Glyph]) -> Vec<Rect> {
    let mut out = vec![];
    let mut r = Rect::NOTHING;
    for c in chars {
        if c.ch == '\n'
            || (r.is_positive()
                && c.rect.is_positive()
                && (c.rect.top() > r.bottom() + 1. || c.rect.bottom() < r.top() - 1.))
        {
            if r.is_positive() {
                out.push(r.expand(1.5))
            }
            r = Rect::NOTHING;
        }
        if c.rect.is_positive() {
            r = r.union(c.rect)
        }
    }
    if r.is_positive() {
        out.push(r.expand(1.5))
    }
    out
}
fn rect(v: &[f32]) -> Rect {
    Rect::from_min_size(pos2(v[0], v[1]), vec2(v[2], v[3]))
}
fn point(v: &[f32]) -> Pos2 {
    pos2(v[0], v[1])
}
fn hit(m: &Mark, p: Pos2) -> bool {
    if m.0 == "text" || m.0 == "highlight" {
        m.2.iter().any(|v| rect(v).contains(p))
    } else {
        m.2.windows(2).any(|s| {
            let a = point(&s[0]);
            let d = point(&s[1]) - a;
            p.distance(a + d * ((p - a).dot(d) / d.length_sq().max(0.001)).clamp(0., 1.)) < 8.
        })
    }
}
struct View {
    page: Page,
    texture: TextureHandle,
}
type Change = (usize, Vec<Mark>);
struct Viewer {
    engine: Engine,
    file: Option<File>,
    view: Option<View>,
    page: usize,
    dark: bool,
    visible: bool,
    tool: usize,
    zoom: f32,
    ink: [u8; 3],
    marker: [u8; 3],
    selection: Option<(usize, usize)>,
    preview: Option<Mark>,
    note: Option<(Pos2, String)>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    reset_scroll: bool,
}
impl Viewer {
    fn new(engine: Engine) -> Self {
        Self {
            engine,
            file: None,
            view: None,
            page: 0,
            dark: true,
            visible: true,
            tool: 0,
            zoom: 1.,
            ink: [57, 150, 252],
            marker: [255, 205, 20],
            selection: None,
            preview: None,
            note: None,
            undo: vec![],
            redo: vec![],
            reset_scroll: true,
        }
    }
    fn open(&mut self, ctx: &Context, path: PathBuf) {
        if !self.confirm() {
            return;
        }
        let result = File::open(path).and_then(|f| {
            Ok((
                self.engine
                    .render(&f.bytes, 0, 2. * ctx.pixels_per_point(), self.dark)?,
                f,
            ))
        });
        match result {
            Ok((page, f)) => {
                self.file = Some(f);
                self.page = 0;
                self.zoom = 1.;
                self.tool = 0;
                self.visible = true;
                self.undo.clear();
                self.redo.clear();
                self.set_view(ctx, page);
            }
            Err(e) => error(&format!("Не удалось открыть документ. {e:#}")),
        }
    }
    fn set_view(&mut self, ctx: &Context, mut page: Page) {
        let image = std::mem::replace(&mut page.image, ColorImage::filled([1, 1], BG));
        self.view = Some(View {
            page,
            texture: ctx.load_texture("page", image, TextureOptions::LINEAR),
        });
        self.selection = None;
        self.preview = None;
        self.reset_scroll = true;
    }
    fn refresh(&mut self, ctx: &Context, index: usize) {
        let Some(f) = &self.file else { return };
        match self.engine.render(
            &f.bytes,
            index,
            (self.zoom * 2. * ctx.pixels_per_point()).max(1.5),
            self.dark,
        ) {
            Ok(p) => {
                self.page = index;
                self.set_view(ctx, p)
            }
            Err(e) => error(&e.to_string()),
        }
    }
    fn choose(&mut self, ctx: &Context) {
        if let Some(p) = FileDialog::new()
            .add_filter(
                "Документы",
                &["md", "markdown", "pdf", "doc", "docx", "txt"],
            )
            .pick_file()
        {
            self.open(ctx, p)
        }
    }
    fn save(&mut self) -> bool {
        let Some(f) = &mut self.file else {
            return false;
        };
        let name = format!(
            "{} — пометки.pdf",
            f.path.file_stem().unwrap_or_default().to_string_lossy()
        );
        let Some(mut p) = FileDialog::new()
            .set_file_name(name)
            .add_filter("PDF", &["pdf"])
            .save_file()
        else {
            return false;
        };
        if !p
            .extension()
            .unwrap_or_default()
            .eq_ignore_ascii_case("pdf")
        {
            p.as_mut_os_string().push(".pdf");
            if p.exists()
                && MessageDialog::new()
                    .set_title("Заменить файл?")
                    .set_description(p.to_string_lossy())
                    .set_buttons(MessageButtons::YesNo)
                    .show()
                    != MessageDialogResult::Yes
            {
                return false;
            }
        }
        if let Err(e) = f.save(&p) {
            error(&format!("Не удалось сохранить PDF. {e:#}"));
            return false;
        }
        true
    }
    fn confirm(&mut self) -> bool {
        if !self.file.as_ref().is_some_and(|f| f.marks != f.saved) {
            return true;
        }
        match MessageDialog::new()
            .set_title("Несохранённые пометки")
            .set_description("Сохранить изменения в PDF?")
            .set_buttons(MessageButtons::YesNoCancel)
            .show()
        {
            MessageDialogResult::Yes => self.save(),
            MessageDialogResult::No => true,
            _ => false,
        }
    }
    fn commit(&mut self, mark: Option<Mark>, remove: Option<usize>) {
        let marks = &mut self.file.as_mut().unwrap().marks[self.page];
        self.undo.push((self.page, marks.clone()));
        self.redo.clear();
        if let Some(m) = mark {
            marks.push(m)
        }
        if let Some(i) = remove {
            marks.remove(i);
        }
    }
    fn history(&mut self, ctx: &Context, redo: bool) {
        let (src, dst) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some((i, old)) = src.pop() {
            dst.push((
                i,
                std::mem::replace(&mut self.file.as_mut().unwrap().marks[i], old),
            ));
            self.visible = true;
            if self.page != i {
                self.refresh(ctx, i)
            }
        }
    }
    fn range(&self) -> &[render::Glyph] {
        if let (Some((a, b)), Some(v)) = (self.selection, &self.view) {
            &v.page.chars[a.min(b)..=a.max(b)]
        } else {
            &[]
        }
    }
    fn copy(&self, ctx: &Context) {
        if self.selection.is_some() {
            ctx.copy_text(self.range().iter().map(|g| g.ch).collect())
        }
    }
    fn color(&self) -> String {
        let [r, g, b] = if self.tool == 3 {
            self.marker
        } else {
            self.ink
        };
        format!("#{r:02x}{g:02x}{b:02x}")
    }
    fn gesture(&mut self, p: Pos2, start: bool) {
        let page = &self.view.as_ref().unwrap().page;
        if start {
            self.selection = None;
            self.preview = None;
        }
        if self.tool == 4 {
            if let Some(i) = self.file.as_ref().unwrap().marks[self.page]
                .iter()
                .rposition(|m| hit(m, p))
            {
                self.commit(None, Some(i))
            }
            return;
        }
        if self.tool == 1 {
            return;
        }
        if let Some(m) = &mut self.preview
            && (m.0 == "pen" || m.0 == "stripe")
        {
            m.2.push(vec![p.x, p.y]);
            return;
        }
        let nearest = page
            .chars
            .iter()
            .enumerate()
            .filter(|(_, g)| g.rect.is_positive())
            .map(|(i, g)| (i, g.rect.distance_to_pos(p)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if self.tool == 2 || (self.tool == 3 && start && nearest.is_none_or(|(_, d)| d > 4.)) {
            let kind = if self.tool == 2 { "pen" } else { "stripe" };
            self.preview = Some(Mark(
                kind.into(),
                self.color(),
                vec![vec![p.x, p.y]],
                String::new(),
            ));
        } else if let Some((i, _)) = nearest {
            self.selection = Some((self.selection.map_or(i, |s| s.0), i));
            if self.tool == 3 {
                let rs = boxes(self.range())
                    .iter()
                    .map(|r| vec![r.left(), r.top(), r.width(), r.height()])
                    .collect();
                self.preview = Some(Mark("highlight".into(), self.color(), rs, String::new()));
            }
        }
    }
    fn canvas(&mut self, ui: &mut Ui) {
        let v = self.view.as_ref().unwrap();
        let w = (ui.available_width() - 54.).clamp(200., 1100.) * self.zoom;
        let scale = w / v.page.width;
        let size = vec2(w, v.page.height * scale);
        let mut scroll = ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(scroll_area::ScrollSource {
                drag: false,
                ..Default::default()
            });
        if self.reset_scroll {
            scroll = scroll.scroll_offset(Vec2::ZERO);
            self.reset_scroll = false
        }
        scroll.show(ui, |ui| {
            ui.add_space(22.);
            let offset = ((ui.available_width() - w) * 0.5).max(22.);
            ui.horizontal(|ui| {
                ui.add_space(offset);
                let (area, res) = ui.allocate_exact_size(size, Sense::click_and_drag());
                let paint = ui.painter_at(area);
                paint.image(
                    self.view.as_ref().unwrap().texture.id(),
                    area,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                let local = |pt: Pos2| ((pt - area.min) / scale).to_pos2();
                if res.hovered() {
                    ui.ctx().set_cursor_icon(if self.tool == 0 {
                        CursorIcon::Text
                    } else {
                        CursorIcon::Crosshair
                    })
                }
                if res.clicked()
                    && let Some(pt) = res.interact_pointer_pos()
                {
                    self.selection = None;
                    if self.tool == 1 {
                        self.note = Some((local(pt), String::new()))
                    }
                    if self.tool == 4 {
                        self.gesture(local(pt), true)
                    }
                }
                if res.drag_started()
                    && let Some(pt) = ui.input(|i| i.pointer.press_origin())
                {
                    self.gesture(local(pt), true)
                }
                if (res.dragged() || res.drag_stopped())
                    && let Some(pt) = res.interact_pointer_pos()
                {
                    self.gesture(local(area.clamp(pt)), false)
                }
                if res.drag_stopped()
                    && let Some(m) = self.preview.take()
                {
                    if !m.2.is_empty() {
                        self.commit(Some(m), None)
                    }
                    self.selection = None;
                }
                let screen = |pt: Pos2| area.min + pt.to_vec2() * scale;
                let box_at = |r: Rect| Rect::from_min_size(screen(r.min), r.size() * scale);
                if self.visible {
                    for mark in self.file.as_ref().unwrap().marks[self.page]
                        .iter()
                        .chain(self.preview.iter())
                    {
                        let [r, g, b] = mark.rgb();
                        let c = Color32::from_rgb(r, g, b);
                        let alpha = Color32::from_rgba_unmultiplied(r, g, b, 105);
                        match mark.0.as_str() {
                            "text" => {
                                for (i, line) in mark.3.lines().enumerate() {
                                    paint.text(
                                        screen(point(&mark.2[0]) + vec2(0., 19. * i as f32)),
                                        Align2::LEFT_TOP,
                                        line,
                                        FontId::proportional(16. * scale),
                                        c,
                                    );
                                }
                            }
                            "highlight" => {
                                for v in &mark.2 {
                                    paint.rect_filled(box_at(rect(v)), 1., alpha);
                                }
                            }
                            _ => {
                                let stroke = if mark.0 == "pen" {
                                    Stroke::new(2. * scale, c)
                                } else {
                                    Stroke::new(12. * scale, alpha)
                                };
                                paint.add(Shape::line(
                                    mark.2.iter().map(|v| screen(point(v))).collect(),
                                    stroke,
                                ));
                            }
                        }
                    }
                }
                if self.tool == 0 {
                    for r in boxes(self.range()) {
                        paint.rect_filled(
                            box_at(r),
                            1.,
                            Color32::from_rgba_unmultiplied(80, 150, 255, 90),
                        );
                    }
                }
            });
            ui.add_space(22.);
        });
    }
    fn note_dialog(&mut self, ctx: &Context) {
        let Some((mut pt, mut s)) = self.note.take() else {
            return;
        };
        let mut done = false;
        let mut cancel = false;
        Modal::new(Id::new("note")).show(ctx, |ui| {
            ui.heading("Надпись");
            ui.add_space(6.);
            let response = ui.add(
                TextEdit::multiline(&mut s)
                    .desired_width(330.)
                    .desired_rows(4),
            );
            response.request_focus();
            ui.horizontal(|ui| {
                done = primary(ui, "Добавить");
                cancel = ui.button("Отмена").clicked()
            });
        });
        if done && !s.trim().is_empty() {
            let page = &self.view.as_ref().unwrap().page;
            let w = s
                .lines()
                .map(|line| text::width(line, 16.))
                .fold(0., f32::max)
                + 3.;
            let h = s.lines().count() as f32 * 19. + 3.;
            if w > page.width || h > page.height {
                error(
                    "Надпись не помещается на странице. Добавьте переносы строк или сократите текст.",
                )
            } else {
                pt.x = pt.x.min(page.width - w);
                pt.y = pt.y.min(page.height - h);
                self.commit(
                    Some(Mark(
                        "text".into(),
                        self.color(),
                        vec![vec![pt.x, pt.y, w, h]],
                        s,
                    )),
                    None,
                );
                return;
            }
        }
        if !cancel && !ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.note = Some((pt, s))
        }
    }
}
impl Viewer {
    fn welcome(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.5 - 160.).max(12.));
            let (area, _) = ui.allocate_exact_size(vec2(150., 138.), Sense::hover());
            let c = area.center();
            let p = ui.painter();
            p.circle_filled(c, 64., Color32::from_rgb(23, 43, 45));
            for (dx, dy, color) in [(-7., -4., Color32::from_rgb(48, 137, 119)), (4., 4., GREEN)] {
                let r = Rect::from_center_size(c + vec2(dx, dy), vec2(60., 78.));
                p.rect_filled(r, 8., color);
            }
            for (i, len) in [21., 35., 31., 25.].into_iter().enumerate() {
                let a = c + vec2(-13., -15. + i as f32 * 11.);
                p.line_segment([a, a + vec2(len, 0.)], Stroke::new(3_f32, ACTIVE));
            }
            ui.add_space(16.);
            ui.label(RichText::new("Перетащите документ сюда").size(29.).strong());
            ui.add_space(4.);
            ui.label(
                RichText::new("MD   ·   MARKDOWN   ·   PDF   ·   DOC   ·   DOCX   ·   TXT")
                    .color(MUTED)
                    .size(14.),
            );
            ui.add_space(19.);
            if primary(ui, "  Выбрать файл  ") {
                self.choose(ui.ctx())
            }
            ui.add_space(8.);
            ui.label(RichText::new("или нажмите Ctrl + O").size(13.).color(MUTED));
        });
    }
    fn navigate(&mut self, ctx: &Context, delta: isize) {
        if let Some(f) = &self.file {
            let target = self
                .page
                .saturating_add_signed(delta)
                .min(f.marks.len() - 1);
            if target != self.page {
                self.refresh(ctx, target)
            }
        }
    }
    fn zoom(&mut self, ctx: &Context, factor: f32) {
        self.zoom = if factor == 0. {
            1.
        } else {
            (self.zoom * factor).clamp(0.25, 4.)
        };
        self.refresh(ctx, self.page);
    }
    fn shortcuts(&mut self, ctx: &Context) {
        let key = |k| ctx.input(|i| i.key_pressed(k));
        if ctx.input(|i| i.modifiers.command) {
            if key(Key::O) {
                self.choose(ctx)
            }
            if key(Key::S) {
                self.save();
            }
            if key(Key::Z) {
                self.history(ctx, ctx.input(|i| i.modifiers.shift))
            }
            if key(Key::Y) {
                self.history(ctx, true)
            }
            if key(Key::A)
                && let Some(v) = &self.view
                && !v.page.chars.is_empty()
            {
                self.tool = 0;
                self.selection = Some((0, v.page.chars.len() - 1))
            }
            if key(Key::Equals) || key(Key::Plus) {
                self.zoom(ctx, 1.2)
            }
            if key(Key::Minus) {
                self.zoom(ctx, 1. / 1.2)
            }
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
            self.copy(ctx)
        }
        if key(Key::PageDown) {
            self.navigate(ctx, 1)
        }
        if key(Key::PageUp) {
            self.navigate(ctx, -1)
        }
        if key(Key::Escape) {
            self.tool = 0;
            self.preview = None;
            self.selection = None
        }
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            self.open(ctx, path)
        }
    }
}
impl eframe::App for Viewer {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.confirm() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose)
        }
        if self.note.is_none() {
            self.shortcuts(ctx)
        }
        let bar = Frame::new()
            .fill(PANEL)
            .inner_margin(Margin::symmetric(16, 8));
        TopBottomPanel::top("head").frame(bar).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.set_height(38.);
                ui.label(RichText::new("Лист").size(23.).color(GREEN).strong());
                ui.add_space(14.);
                if ui.button("Открыть").on_hover_text("Ctrl+O").clicked() {
                    self.choose(ctx)
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.file.is_some() && primary(ui, "Сохранить PDF") {
                        self.save();
                    }
                    if let Some(f) = &self.file {
                        let label = format!(
                            "{}{}",
                            if f.saved != f.marks { "●  " } else { "" },
                            f.path.file_name().unwrap_or_default().to_string_lossy()
                        );
                        ui.add_space(14.);
                        ui.add(Label::new(RichText::new(label).color(MUTED)).truncate())
                            .on_hover_text(f.path.display().to_string());
                    } else {
                        ui.label(RichText::new("1.0.0").color(MUTED));
                    }
                });
            });
        });
        if self.file.is_some() {
            TopBottomPanel::top("tools").frame(bar).show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in TOOLS.iter().enumerate() {
                        if chip(ui, name, self.tool == i) {
                            self.tool = i;
                            self.selection = None;
                            self.preview = None;
                            if i != 0 {
                                self.visible = true
                            }
                        }
                    }
                    if (1..=3).contains(&self.tool) {
                        ui.color_edit_button_srgb(if self.tool == 3 {
                            &mut self.marker
                        } else {
                            &mut self.ink
                        });
                    }
                    ui.separator();
                    if ui
                        .add_enabled(!self.undo.is_empty(), Button::new("Отменить"))
                        .on_hover_text("Отменить · Ctrl+Z")
                        .clicked()
                    {
                        self.history(ctx, false)
                    }
                    if ui
                        .add_enabled(!self.redo.is_empty(), Button::new("Повторить"))
                        .on_hover_text("Повторить · Ctrl+Shift+Z")
                        .clicked()
                    {
                        self.history(ctx, true)
                    }
                    if chip(ui, "Пометки", self.visible) {
                        self.visible = !self.visible;
                        self.tool = 0;
                        self.preview = None;
                    }
                    if self.selection.is_some()
                        && self.tool == 0
                        && ui.button("Копировать").clicked()
                    {
                        self.copy(ctx)
                    }
                });
            });
            TopBottomPanel::bottom("status").frame(bar).show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if chip(ui, "Тёмная страница", self.dark) {
                        self.dark = !self.dark;
                        self.refresh(ctx, self.page)
                    }
                    ui.separator();
                    if ui.button("‹").clicked() {
                        self.navigate(ctx, -1)
                    }
                    let count = self.file.as_ref().unwrap().marks.len();
                    let mut page = self.page + 1;
                    if ui.add(DragValue::new(&mut page).range(1..=count)).changed() {
                        self.refresh(ctx, page - 1)
                    }
                    ui.label(format!("из {count}"));
                    if ui.button("›").clicked() {
                        self.navigate(ctx, 1)
                    }
                    ui.separator();
                    if ui.button("−").clicked() {
                        self.zoom(ctx, 1. / 1.2)
                    }
                    ui.label(format!("{:.0} %", self.zoom * 100.));
                    if ui.button("+").clicked() {
                        self.zoom(ctx, 1.2)
                    }
                    if ui.button("По ширине").clicked() {
                        self.zoom(ctx, 0.)
                    }
                });
            });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(ctx, |ui| {
                if self.view.is_none() {
                    self.welcome(ui)
                } else {
                    self.canvas(ui)
                }
            });
        self.note_dialog(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::fs;

    #[test]
    fn reading_and_export() -> Result<()> {
        let engine = Engine::new()?;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        for ext in ["txt", "md", "markdown"] {
            let path = root.join(format!("Пример.{ext}"));
            fs::write(&path, "# Проект\n\nТестовая строка для проверки")?;
            let file = File::open(path)?;
            let page = engine.render(&file.bytes, 0, 1., true)?;
            let text: String = page.chars.iter().map(|g| g.ch).collect();
            assert!(text.contains("Тестовая строка"), "{text:?}");
            assert_eq!(text.starts_with('#'), ext == "txt");
            assert!(page.image.pixels[0].r() < 60);
            assert!(!boxes(&page.chars).is_empty());
            fs::write(root.join("base.pdf"), file.bytes)?;
        }
        let path = root.join("base.pdf");
        let mut f = File::open(path.clone())?;
        let orig = fs::read(&path)?;
        let base = engine.render(&f.bytes, 0, 1., false)?;
        assert_eq!(base.image.pixels[0], Color32::WHITE);
        let note = Mark(
            "text".into(),
            "#166cd8".into(),
            vec![vec![90., 150., 160., 22.]],
            "Заметка".into(),
        );
        let line = Mark(
            "pen".into(),
            "#ff0000".into(),
            vec![vec![50., 300.], vec![200., 300.]],
            String::new(),
        );
        assert!(hit(&line, pos2(125., 300.)));
        assert!(!hit(&line, pos2(125., 350.)));
        f.marks[0] = vec![
            note,
            line,
            Mark(
                "highlight".into(),
                "#ffaa00".into(),
                vec![vec![50., 90., 66., 14.]],
                String::new(),
            ),
        ];
        assert!(f.save(&path).is_err());
        assert_eq!(fs::read(&path)?, orig);
        let output = root.join("с пометками.pdf");
        f.save(&output)?;
        let data = fs::read(&output)?;
        let pdf = lopdf::Document::load_mem(&data)?;
        let oc = pdf
            .catalog()?
            .get(b"OCProperties")?
            .as_dict()?
            .get(b"OCGs")?
            .as_array()?;
        assert_eq!(oc.len(), 1);
        let page = engine.render(&data, 0, 1., false)?;
        assert!(
            page.chars
                .iter()
                .map(|g| g.ch)
                .collect::<String>()
                .contains("Заметка")
        );
        assert!(page.image[(120, 300)].g() < 32);
        let mut again = File::open(output)?;
        assert_eq!(again.marks, f.marks);
        assert_eq!(engine.render(&again.bytes, 0, 1., false)?.image, base.image);
        again.marks[0].remove(0);
        let page = engine.render(&again.pdf()?, 0, 1., false)?;
        assert!(
            !page
                .chars
                .iter()
                .map(|g| g.ch)
                .collect::<String>()
                .contains("Заметка")
        );
        Ok(())
    }
    #[test]
    fn pagination_and_rotation() -> Result<()> {
        let mut doc = text::create(&"Строка текста\n".repeat(90), false);
        let pages = doc.get_pages();
        assert!(pages.len() >= 2);
        doc.get_object_mut(pages[&2])?
            .as_dict_mut()?
            .set("Rotate", 90);
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("test.pdf");
        doc.save(&path)?;
        let mut f = File::open(path)?;
        f.marks[1].push(Mark(
            "pen".into(),
            "#ff0000".into(),
            vec![vec![10., 100.], vec![60., 100.]],
            String::new(),
        ));
        let output = tmp.path().join("export.pdf");
        f.save(&output)?;
        assert_eq!(File::open(output)?.marks, f.marks);
        Ok(())
    }
    #[test]
    #[ignore = "Требуется LibreOffice Writer"]
    fn word_documents() -> Result<()> {
        for ext in ["doc", "docx"] {
            let f = File::open(PathBuf::from(format!("tests/fixtures/example.{ext}")))?;
            assert_eq!(f.marks.len(), 1);
            let pdf = lopdf::Document::load_mem(&f.bytes)?;
            assert!(pdf.extract_text(&[1])?.contains("Пример"));
        }
        Ok(())
    }
}
