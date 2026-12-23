//! One shell with its screen.

use crate::font::Metrics;
use alacritty_terminal::event::{Event, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, Options, Shell};
use rde_common::desktop;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub columns: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

impl Size {
    pub fn window(&self, metrics: Metrics) -> WindowSize {
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.columns as u16,
            cell_width: metrics.width as u16,
            cell_height: metrics.height as u16,
        }
    }
}

/// Forwards events to the UI thread. A flood of output causes one redraw at a
/// time: `pending` stays set until the UI has caught up.
#[derive(Clone)]
pub struct Listener {
    id: u64,
    pending: Arc<AtomicBool>,
    send: fn(u64, Event),
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::Wakeup) && self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        (self.send)(self.id, event);
    }
}

pub struct Tab {
    pub id: u64,
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub title: String,
    notifier: Notifier,
    pending: Arc<AtomicBool>,
}

impl Tab {
    pub fn new(
        id: u64,
        command: &[String],
        directory: Option<PathBuf>,
        size: Size,
        metrics: Metrics,
        scrollback: usize,
        send: fn(u64, Event),
    ) -> io::Result<Self> {
        let pending = Arc::new(AtomicBool::new(false));
        let listener = Listener { id, pending: pending.clone(), send };
        let config = Config { scrolling_history: scrollback, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        let options = Options {
            shell: command
                .split_first()
                .map(|(program, args)| Shell::new(program.clone(), args.to_vec())),
            working_directory: directory,
            drain_on_exit: true,
            env: [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .into_iter()
                .chain(desktop::session_bus().map(|(name, address)| {
                    (name.to_string(), address.to_string_lossy().into_owned())
                }))
                .collect(),
        };
        let pty = tty::new(&options, size.window(metrics), id)?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();
        let title = command.first().cloned().unwrap_or_default();
        Ok(Self { id, term, title, notifier, pending })
    }

    pub fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        self.notifier.notify(bytes);
    }

    pub fn resize(&mut self, size: Size, metrics: Metrics) {
        self.term.lock().resize(size);
        self.notifier.on_resize(size.window(metrics));
    }

    /// To be called before reading the screen, so that later output wakes us again.
    pub fn caught_up(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}
