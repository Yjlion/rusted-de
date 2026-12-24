//! The desktop: PipeWire, the compositor, and once that is up the panel and the
//! polkit agent. Ends when the compositor ends.

use crate::children::{Running, wait_any};
use rde_common::{Config, desktop, labwc, locale, log, xdg};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs};

/// Variables the compositor sets for its clients.
const FROM_COMPOSITOR: [&str; 2] = ["WAYLAND_DISPLAY", "DISPLAY"];

fn log_file() -> PathBuf {
    let state = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    state.unwrap_or_else(|| xdg::home().join(".local/state")).join("rusted-de/session.log")
}

/// Sends the messages of the whole session to one file, new at every login.
fn redirect_output() -> io::Result<()> {
    let path = log_file();
    fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    let file = fs::File::create(path)?;
    rustix::stdio::dup2_stdout(&file)?;
    Ok(rustix::stdio::dup2_stderr(&file)?)
}

/// Runs ourselves again inside a new D-Bus session, which ends with us.
pub fn enter_bus() -> io::Result<()> {
    if env::var_os("XDG_RUNTIME_DIR").is_none() {
        return Err(io::Error::other(
            "XDG_RUNTIME_DIR is not set; is the elogind service running?",
        ));
    }
    if let Err(error) = redirect_output() {
        log!("no session log: {error}");
    }
    let own = env::current_exe()?;
    Err(Command::new("dbus-run-session").arg("--").arg(own).arg("--on-bus").exec())
}

pub fn run() -> io::Result<()> {
    let config = Config::load();
    labwc::write(&config, 0)?;
    // The compositor gives these to the programs it starts. Ours get them as well.
    let environment: Vec<(String, String)> = labwc::environment(&config, 0)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.into(), value.into()))
        .chain(rde_common::proxy::kept())
        .collect();
    let command = |program: &str| {
        let mut command = Command::new(program);
        command.envs(environment.iter().map(|(name, value)| (name, value)));
        command.current_dir(xdg::home());
        command
    };

    // Makes "Pictures", "Downloads" and so on in the user's language, once.
    if desktop::in_path("xdg-user-dirs-update")
        && let Err(error) = command("xdg-user-dirs-update").status()
    {
        log!("xdg-user-dirs-update: {error}");
    }
    let mut services = start_audio(&command);
    let mut compositor = command("labwc");
    crate::choose_renderer(&config, &mut compositor);
    let ready = Ready::new()?;
    compositor.arg("-C").arg(labwc::dir()).arg("-s").arg(ready.report_command());
    let mut compositor = Running::start(&mut compositor)?;
    let result = ready.wait(&mut compositor).and_then(|variables| {
        let id = compositor.id();
        tell_bus(&environment, &variables);
        let start = |program: &str| {
            let mut command = command(program);
            command.envs(variables.iter().map(|(name, value)| (name, value)));
            command.env("LABWC_PID", id.to_string());
            Running::start(&mut command)
        };
        services.extend(start("rde-polkit-agent").inspect_err(|e| log!("polkit agent: {e}")));
        autostart(&config, &variables, id);
        supervise(&mut compositor, || start("rde-panel"))
    });
    compositor.stop();
    services.into_iter().rev().for_each(Running::stop);
    result
}

/// Programs that D-Bus starts on demand, such as the portals, are no children of the
/// compositor and have to hear about the display in another way.
fn tell_bus(environment: &[(String, String)], variables: &[(String, OsString)]) {
    let mut command = Command::new("dbus-update-activation-environment");
    command.args(environment.iter().map(|(name, value)| format!("{name}={value}")));
    command.args(variables.iter().map(|(name, value)| {
        let mut text = OsString::from(format!("{name}="));
        text.push(value);
        text
    }));
    match command.status() {
        Ok(status) if status.success() => {}
        Ok(status) => log!("dbus-update-activation-environment: {status}"),
        Err(error) => log!("dbus-update-activation-environment: {error}"),
    }
}

/// Keeps the panel alive until the compositor ends.
fn supervise(
    compositor: &mut Running,
    start_panel: impl Fn() -> io::Result<Running>,
) -> io::Result<()> {
    let start = || start_panel().inspect_err(|error| log!("panel: {error}")).ok();
    let mut panel = start();
    let mut quick_ends = 0;
    while !compositor.ended() {
        if panel.as_mut().is_some_and(Running::ended) {
            log!("the panel has ended");
            // One that cannot start at all must not be restarted for ever.
            let quick = panel.is_some_and(|p| p.started.elapsed() < Duration::from_secs(10));
            quick_ends = if quick { quick_ends + 1 } else { 0 };
            panel = if quick_ends < 3 { start() } else { None };
        }
        match &panel {
            Some(running) => wait_any(&[compositor, running])?,
            None => wait_any(&[compositor])?,
        }
    }
    if let Some(panel) = panel {
        panel.stop();
    }
    Ok(())
}

fn start_audio(command: &impl Fn(&str) -> Command) -> Vec<Running> {
    if !desktop::in_path("pipewire") {
        return Vec::new();
    }
    let mut services = Vec::new();
    for program in ["pipewire", "wireplumber", "pipewire-pulse"] {
        match Running::start(&mut command(program)) {
            Ok(running) => services.push(running),
            Err(error) => log!("{program}: {error}"),
        }
        if program == "pipewire" {
            // The others give up if they cannot connect.
            let runtime = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());
            let socket = runtime.join("pipewire-0");
            for _ in 0..60 {
                if socket.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    services
}

/// Programs the user chose to start at login. The system-wide list in
/// `/etc/xdg/autostart` is left out on purpose: it starts services nobody asked for.
fn autostart(config: &Config, variables: &[(String, OsString)], compositor: u32) {
    let Ok(entries) = fs::read_dir(xdg::config_home().join("autostart")) else { return };
    // SAFETY: this process has only one thread.
    unsafe {
        variables.iter().for_each(|(name, value)| env::set_var(name, value));
        env::set_var("LABWC_PID", compositor.to_string());
    }
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().is_none_or(|e| e != "desktop") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        let app = desktop::parse("autostart", &text, locale::current(config));
        let Some(app) = app.filter(|app| !app.hidden) else { continue };
        if let Err(error) = desktop::launch(&app, &[]) {
            log!("{}: {error}", path.display());
        }
    }
}

/// The compositor runs a startup command when clients can connect. Ours writes the
/// names of the displays into a pipe.
struct Ready {
    path: PathBuf,
    pipe: fs::File,
}

impl Ready {
    fn new() -> io::Result<Self> {
        use rustix::fs::{CWD, Mode, OFlags, mkfifoat, open};
        let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());
        let path = dir.join(format!("rde-session-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR)?;
        // Without blocking: there is no writer yet.
        let pipe = open(&path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
        Ok(Self { path, pipe: pipe.into() })
    }

    fn report_command(&self) -> String {
        let variables = FROM_COMPOSITOR.map(|name| format!("\"{name}=${name}\"")).join(" ");
        // The path is a number below a directory elogind made.
        format!("sh -c 'printf \"%s\\n\" {variables} > {}'", self.path.display())
    }

    fn wait(self, compositor: &mut Running) -> io::Result<Vec<(String, OsString)>> {
        use rustix::event::{PollFd, PollFlags, poll};
        let mut variables = Vec::new();
        // Old machines take their time, so this gives up only with the compositor.
        while variables.len() < FROM_COMPOSITOR.len() {
            if compositor.ended() {
                return Err(io::Error::other("the compositor did not start"));
            }
            let second = Duration::from_secs(1).try_into().unwrap();
            let mut fds = [PollFd::new(&self.pipe, PollFlags::IN)];
            if poll(&mut fds, Some(&second)).is_ok_and(|n| n > 0) {
                let lines = BufReader::new(&self.pipe).lines().map_while(Result::ok);
                variables.extend(lines.filter_map(|line| {
                    let (name, value) = line.split_once('=')?;
                    Some((name.to_string(), OsString::from(value)))
                }));
                if variables.is_empty() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        variables.retain(|(_, value)| !value.is_empty());
        Ok(variables)
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
