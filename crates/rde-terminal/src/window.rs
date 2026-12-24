use crate::Options;
use crate::font::Fonts;
use crate::input::{self, Modifiers, Mouse};
use crate::paint::{Palette, Row, paint};
use crate::tab::{Size, Tab};
use alacritty_terminal::event::Event;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{TermDamage, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::CursorShape;
use rde_common::config::{self, Config, Theme as ThemeChoice};
use rde_common::{apply_theme, keys, log};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedPixelBuffer, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;

slint::include_modules!();

struct App {
    window: TerminalWindow,
    config: Config,
    fonts: RefCell<Fonts>,
    palette: Palette,
    tabs: RefCell<Vec<Tab>>,
    current: Cell<usize>,
    next_id: Cell<u64>,
    size: Cell<Size>,
    zoom: Cell<i32>,
    scale: Cell<f32>,
    focused: Cell<bool>,
    rows: Rc<VecModel<Image>>,
    /// Row the cursor was painted on; moving it damages that row too.
    selecting: Cell<bool>,
    /// Fractions of a row left over from smooth scrolling.
    wheel: Cell<f32>,
    repaint_all: Cell<bool>,
    last_cell: Cell<(usize, usize)>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn app() -> Option<Rc<App>> {
    APP.with_borrow(|app| app.clone())
}

fn on_event(id: u64, event: Event) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = app() {
            app.event(id, event);
        }
    });
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let config = Config::load();
    let window = TerminalWindow::new()?;
    // Lets the panel find the icon of the window.
    slint::set_xdg_app_id(env!("CARGO_PKG_NAME"))?;
    apply_theme!(&window, Theme, &config);
    let accent = config::parse_color(&config.appearance.accent).unwrap_or([200, 85, 61]);
    let palette = Palette::new(config.appearance.theme == ThemeChoice::Dark, accent);
    let paper = palette.background;
    window.set_menu_bar(config.menu_bar.terminal);
    window.set_paper(slint::Color::from_rgb_u8(paper.r, paper.g, paper.b));

    let fonts = Fonts::new(config.terminal.font_size as f32)
        .ok_or("no monospace font found; is fontconfig installed?")?;
    let rows = Rc::new(VecModel::default());
    window.set_rows(ModelRc::from(rows.clone()));
    let app = Rc::new(App {
        window,
        config,
        fonts: RefCell::new(fonts),
        palette,
        tabs: RefCell::default(),
        current: Cell::new(0),
        next_id: Cell::new(1),
        size: Cell::new(Size { columns: 80, rows: 24 }),
        zoom: Cell::new(0),
        scale: Cell::new(1.0),
        focused: Cell::new(true),
        rows,
        selecting: Cell::new(false),
        wheel: Cell::new(0.0),
        repaint_all: Cell::new(true),
        last_cell: Cell::new((0, 0)),
    });
    APP.set(Some(app.clone()));
    app.connect();
    app.open(&options.command, options.directory)?;
    app.window.show()?;
    app.layout();
    slint::run_event_loop()?;
    // Ends the shells before the process does.
    app.tabs.borrow_mut().clear();
    Ok(())
}

impl App {
    fn connect(&self) {
        let window = &self.window;
        window.on_key(|text, ctrl, alt, shift| {
            app().is_some_and(|app| app.key(&text, Modifiers { ctrl, alt, shift }))
        });
        window.on_pointer(|kind, button, x, y, shift, ctrl| {
            if let Some(app) = app() {
                app.pointer(kind, button, x, y, Modifiers { ctrl, alt: false, shift });
            }
        });
        window.on_wheel(|delta, x, y, shift| {
            if let Some(app) = app() {
                app.scroll_wheel(delta, x, y, shift);
            }
        });
        let connect = |action: fn(&App)| {
            move || {
                if let Some(app) = app() {
                    action(&app);
                }
            }
        };
        window.on_area_changed(connect(|app| app.layout()));
        window.on_copy(connect(|app| app.copy()));
        window.on_paste(connect(|app| app.paste()));
        window.on_new_tab(connect(|app| app.new_tab()));
        window.on_menu_bar_switched(|shown| {
            if let Err(error) = Config::update(|config| config.menu_bar.terminal = shown) {
                rde_common::log!("cannot save the configuration: {error}");
            }
        });
        window.on_select_tab(|index| {
            if let Some(app) = app() {
                app.select(index as usize);
            }
        });
        window.on_close_tab(|index| {
            // The callback belongs to an element that closing the tab destroys.
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                if let Some(app) = app() {
                    app.close(index as usize);
                }
            });
        });
        window.on_zoom(|step| {
            if let Some(app) = app() {
                app.zoom(step);
            }
        });
        window.on_scroll_to(|position| {
            if let Some(app) = app() {
                app.scroll_to(position);
            }
        });
        window.on_active_changed(|focused| {
            if let Some(app) = app() {
                app.focused.set(focused);
                app.with_tab(|tab| {
                    if tab.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
                        tab.write(if focused { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
                    }
                });
                app.repaint_all.set(true);
                app.paint();
            }
        });
    }

    fn with_tab<R>(&self, action: impl FnOnce(&Tab) -> R) -> Option<R> {
        self.tabs.borrow().get(self.current.get()).map(action)
    }

    fn mode(&self) -> TermMode {
        self.with_tab(|tab| *tab.term.lock().mode()).unwrap_or(TermMode::NONE)
    }

    // Tabs

    fn open(&self, command: &[String], directory: Option<PathBuf>) -> std::io::Result<()> {
        let id = self.next_id.replace(self.next_id.get() + 1);
        let tab = Tab::new(
            id,
            command,
            directory,
            self.size.get(),
            self.fonts.borrow().metrics,
            self.config.terminal.scrollback as usize,
            on_event,
        )?;
        self.tabs.borrow_mut().push(tab);
        self.select(self.tabs.borrow().len() - 1);
        Ok(())
    }

    fn new_tab(&self) {
        if let Err(error) = self.open(&[], None) {
            log!("cannot start a shell: {error}");
        }
    }

    fn select(&self, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        self.current.set(index);
        self.selecting.set(false);
        self.show_titles();
        self.repaint_all.set(true);
        self.paint();
    }

    fn close(&self, index: usize) {
        if index >= self.tabs.borrow().len() {
            return;
        }
        let tab = self.tabs.borrow_mut().remove(index);
        drop(tab);
        let left = self.tabs.borrow().len();
        if left == 0 {
            let _ = self.window.hide();
            let _ = slint::quit_event_loop();
            return;
        }
        let current = self.current.get();
        self.select(if index < current { current - 1 } else { current.min(left - 1) });
    }

    fn show_titles(&self) {
        let tabs = self.tabs.borrow();
        let titles: Vec<SharedString> = tabs.iter().map(|tab| (&tab.title).into()).collect();
        if let Some(title) = titles.get(self.current.get()) {
            self.window.set_heading(title.clone());
        }
        self.window.set_current(self.current.get() as i32);
        self.window.set_tabs(ModelRc::new(VecModel::from(titles)));
    }

    // Size

    /// Adapts the grid to the window, the scale factor and the zoom level.
    fn layout(&self) {
        let scale = self.window.window().scale_factor();
        let mut fonts = self.fonts.borrow_mut();
        let points = (self.config.terminal.font_size as i32 + self.zoom.get()).clamp(6, 72);
        fonts.set_size(points as f32 * scale);
        let metrics = fonts.metrics;
        drop(fonts);
        self.scale.set(scale);
        self.window.set_row_height(metrics.height as f32 / scale);
        let (width, height) = (self.window.get_area_width(), self.window.get_area_height());
        let size = Size {
            columns: ((width * scale) as usize / metrics.width).clamp(2, 1000),
            rows: ((height * scale) as usize / metrics.height).clamp(1, 1000),
        };
        self.size.set(size);
        for tab in self.tabs.borrow_mut().iter_mut() {
            tab.resize(size, metrics);
        }
        self.rows.set_vec(vec![Image::default(); size.rows]);
        self.repaint_all.set(true);
        self.paint();
    }

    fn zoom(&self, step: i32) {
        self.zoom.set(if step == 0 { 0 } else { (self.zoom.get() + step).clamp(-20, 40) });
        self.layout();
    }

    // Painting

    fn paint(&self) {
        let tabs = self.tabs.borrow();
        let Some(tab) = tabs.get(self.current.get()) else { return };
        tab.caught_up();
        let mut term = tab.term.lock();
        let size = Size { columns: term.columns(), rows: term.screen_lines() };
        if size.rows != self.rows.row_count() {
            // A resize is on its way.
            return;
        }
        let mut damaged = vec![self.repaint_all.take(); size.rows];
        match term.damage() {
            TermDamage::Full => damaged.fill(true),
            TermDamage::Partial(lines) => {
                for line in lines {
                    if let Some(row) = damaged.get_mut(line.line) {
                        *row = true;
                    }
                }
            }
        }
        term.reset_damage();

        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        let shape = match cursor.shape {
            CursorShape::Hidden => CursorShape::Hidden,
            _ if !self.focused.get() => CursorShape::HollowBlock,
            shape => shape,
        };
        let mut fonts = self.fonts.borrow_mut();
        let (width, height) = (size.columns * fonts.metrics.width, fonts.metrics.height);
        for (index, _) in damaged.iter().enumerate().filter(|(_, damaged)| **damaged) {
            let line = Line(index as i32 - offset);
            let on_row = cursor.point.line == line && shape != CursorShape::Hidden;
            let row = Row {
                line,
                cells: &term.grid()[line],
                columns: size.columns,
                selection: content.selection,
                cursor: on_row.then_some((cursor.point.column.0, shape)),
                colors: content.colors,
            };
            let mut buffer = SharedPixelBuffer::new(width as u32, height as u32);
            paint(&row, &self.palette, &mut fonts, buffer.make_mut_slice());
            self.rows.set_row_data(index, Image::from_rgb8(buffer));
        }

        let history = term.history_size() as f32;
        let total = history + size.rows as f32;
        self.window.set_scroll_size(size.rows as f32 / total);
        self.window.set_scroll_position(if history > 0.0 {
            1.0 - offset as f32 / history
        } else {
            1.0
        });
        self.window.set_has_selection(term.selection.as_ref().is_some_and(|s| !s.is_empty()));
        self.window.set_mouse_captured(term.mode().intersects(TermMode::MOUSE_MODE));
    }

    // Events from the shell

    fn event(&self, id: u64, event: Event) {
        let Some(index) = self.tabs.borrow().iter().position(|tab| tab.id == id) else { return };
        let write = |text: String| {
            if let Some(tab) = self.tabs.borrow().get(index) {
                tab.write(text.into_bytes());
            }
        };
        match event {
            Event::Wakeup if index == self.current.get() => self.paint(),
            Event::Title(_) | Event::ResetTitle => {
                if let Some(tab) = self.tabs.borrow_mut().get_mut(index) {
                    tab.title = match event {
                        Event::Title(title) => title,
                        _ => String::new(),
                    };
                }
                self.show_titles();
            }
            Event::PtyWrite(text) => write(text),
            Event::ColorRequest(color, format) => write(format(self.palette.index(color))),
            Event::TextAreaSizeRequest(format) => {
                write(format(self.size.get().window(self.fonts.borrow().metrics)));
            }
            Event::ClipboardStore(_, text) => self.window.invoke_to_clipboard(text.into()),
            Event::ChildExit(_) | Event::Exit => self.close(index),
            _ => {}
        }
    }

    // Input

    fn key(&self, text: &str, mods: Modifiers) -> bool {
        use slint::platform::Key;
        let is = |key: Key| text.starts_with(char::from(key));
        if mods.ctrl && mods.shift && !mods.alt {
            match keys::latin(text).as_str() {
                "c" => return self.done(Self::copy),
                "v" => return self.done(Self::paste),
                "t" => return self.done(Self::new_tab),
                "w" => {
                    self.window.invoke_close_tab(self.current.get() as i32);
                    return true;
                }
                _ => {}
            }
        }
        if mods.ctrl && !mods.alt {
            match text {
                "+" | "=" => return self.done(|app| app.zoom(1)),
                "-" => return self.done(|app| app.zoom(-1)),
                "0" => return self.done(|app| app.zoom(0)),
                _ => {}
            }
            let count = self.tabs.borrow().len();
            if is(Key::PageUp) && count > 1 {
                return self.done(|app| app.select((app.current.get() + count - 1) % count));
            }
            if is(Key::PageDown) && count > 1 {
                return self.done(|app| app.select((app.current.get() + 1) % count));
            }
        }
        if mods.shift && !mods.ctrl && !mods.alt {
            if is(Key::PageUp) {
                return self.done(|app| app.scroll(Scroll::PageUp));
            }
            if is(Key::PageDown) {
                return self.done(|app| app.scroll(Scroll::PageDown));
            }
        }
        // Ctrl+C has to interrupt a program in every keyboard layout.
        let latin = if mods.ctrl { keys::latin(text) } else { String::new() };
        let text = if latin.is_empty() { text } else { &latin };
        let Some(bytes) = input::key(text, mods, self.mode()) else { return false };
        self.with_tab(|tab| {
            let mut term = tab.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
            drop(term);
            tab.write(bytes);
        });
        true
    }

    fn done(&self, action: impl FnOnce(&Self)) -> bool {
        action(self);
        true
    }

    fn copy(&self) {
        let text = self.with_tab(|tab| tab.term.lock().selection_to_string()).flatten();
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            self.window.invoke_to_clipboard(text.into());
        }
    }

    fn paste(&self) {
        let text = self.window.invoke_from_clipboard();
        self.window.invoke_focus_terminal();
        if !text.is_empty() {
            let mode = self.mode();
            self.with_tab(|tab| tab.write(input::paste(&text, mode)));
        }
    }

    fn scroll(&self, scroll: Scroll) {
        self.with_tab(|tab| tab.term.lock().scroll_display(scroll));
        self.repaint_all.set(true);
        self.paint();
    }

    fn scroll_to(&self, position: f32) {
        let delta = self.with_tab(|tab| {
            let term = tab.term.lock();
            let wanted = ((1.0 - position) * term.history_size() as f32).round() as i32;
            wanted - term.grid().display_offset() as i32
        });
        if let Some(delta) = delta.filter(|d| *d != 0) {
            self.scroll(Scroll::Delta(delta));
        }
    }

    /// Cell below a position, and which half of it.
    fn cell_at(&self, x: f32, y: f32) -> (usize, usize, Side) {
        let metrics = self.fonts.borrow().metrics;
        let (size, scale) = (self.size.get(), self.scale.get());
        let x = (x * scale).max(0.0) / metrics.width as f32;
        let row = (y * scale).max(0.0) as usize / metrics.height;
        let column = (x as usize).min(size.columns - 1);
        let side = if x - column as f32 > 0.5 { Side::Right } else { Side::Left };
        (column, row.min(size.rows - 1), side)
    }

    fn pointer(&self, kind: i32, button: i32, x: f32, y: f32, mods: Modifiers) {
        let (column, row, side) = self.cell_at(x, y);
        let mode = self.mode();
        // Shift always selects, also when the program wants the mouse.
        if mode.intersects(TermMode::MOUSE_MODE) && !mods.shift && !self.selecting.get() {
            let moved = self.last_cell.replace((column, row)) != (column, row);
            let held = u8::try_from(button).ok();
            let event = match (kind, held) {
                (0, Some(button)) => Mouse::Press(button),
                (1, Some(button)) => Mouse::Release(button),
                (2, held) if moved => Mouse::Move(held),
                _ => return,
            };
            if let Some(bytes) = input::mouse(event, column, row, mods, mode) {
                self.with_tab(|tab| tab.write(bytes));
            }
            return;
        }
        if kind == 1 {
            self.selecting.set(false);
            return;
        }
        if button != 0 {
            return;
        }
        self.with_tab(|tab| {
            let mut term = tab.term.lock();
            let offset = term.grid().display_offset();
            let point: Point = viewport_to_point(offset, Point::new(row, Column(column)));
            match kind {
                0 => {
                    let kind = if mods.ctrl { SelectionType::Block } else { SelectionType::Simple };
                    term.selection = Some(Selection::new(kind, point, side));
                    self.selecting.set(true);
                }
                2 if self.selecting.get() => {
                    if let Some(selection) = &mut term.selection {
                        selection.update(point, side);
                    }
                }
                3 => term.selection = Some(Selection::new(SelectionType::Semantic, point, side)),
                _ => {}
            }
        });
        if kind != 2 || self.selecting.get() {
            self.repaint_all.set(true);
            self.paint();
        }
    }

    fn scroll_wheel(&self, delta: f32, x: f32, y: f32, shift: bool) {
        let row_height = self.fonts.borrow().metrics.height as f32 / self.scale.get();
        let rows = self.wheel.get() + delta / row_height;
        self.wheel.set(rows.fract());
        let rows = rows.trunc() as i32;
        if rows == 0 {
            return;
        }
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !shift {
            let (column, row, _) = self.cell_at(x, y);
            let event = if rows > 0 { Mouse::WheelUp } else { Mouse::WheelDown };
            if let Some(bytes) = input::mouse(event, column, row, Modifiers::default(), mode) {
                self.with_tab(|tab| tab.write(bytes.repeat(rows.unsigned_abs().min(5) as usize)));
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !shift {
            // Pagers and editors without mouse support scroll with the arrow keys.
            let key = if rows > 0 { b"\x1bOA" } else { b"\x1bOB" };
            self.with_tab(|tab| tab.write(key.repeat(rows.unsigned_abs() as usize)));
        } else {
            self.scroll(Scroll::Delta(rows));
        }
    }
}
