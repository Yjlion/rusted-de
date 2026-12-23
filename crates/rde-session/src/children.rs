//! Child processes that never outlive us.

use rustix::event::{PollFd, PollFlags, poll};
use rustix::process::{Pid, PidfdFlags, Signal, kill_process, pidfd_open};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub struct Running {
    child: Child,
    /// Becomes readable when the process ends, so nobody has to poll.
    fd: OwnedFd,
    pub started: Instant,
}

impl Running {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        // SAFETY: only a system call between fork and exec.
        unsafe {
            command.pre_exec(|| {
                rustix::process::set_parent_process_death_signal(Some(Signal::TERM))?;
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
            Ok(fd) => Ok(Self { child, fd, started: Instant::now() }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error.into())
            }
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Asks politely, then insists.
    pub fn stop(mut self) {
        if !self.ended() {
            let _ = kill_process(Pid::from_child(&self.child), Signal::TERM);
            let timeout = Duration::from_secs(2).try_into().unwrap();
            let _ = poll(&mut [PollFd::new(&self.fd, PollFlags::IN)], Some(&timeout));
            if !self.ended() {
                let _ = self.child.kill();
            }
        }
        let _ = self.child.wait();
    }
}

/// Sleeps until one of them ends.
pub fn wait_any(running: &[&Running]) -> io::Result<()> {
    let mut fds: Vec<PollFd> = running.iter().map(|r| PollFd::new(&r.fd, PollFlags::IN)).collect();
    loop {
        match poll(&mut fds, None) {
            Err(rustix::io::Errno::INTR) => {}
            result => return Ok(result.map(drop)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_the_end_and_stops_the_rest() {
        let start = |time: &str| Running::start(Command::new("sleep").arg(time)).unwrap();
        let (mut long, mut short) = (start("30"), start("0.05"));
        let begin = Instant::now();
        wait_any(&[&long, &short]).unwrap();
        assert!(short.ended() && !long.ended());
        long.stop();
        assert!(begin.elapsed() < Duration::from_secs(2));
    }
}
