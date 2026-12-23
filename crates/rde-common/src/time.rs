//! Local time through the C library, which knows `/etc/localtime`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    pub year: i32,
    /// 1 to 12
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 is Sunday
    pub weekday: u32,
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn local(unix: i64) -> Local {
    // SAFETY: `tm` is plain data and `localtime_r` only writes to it.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(unix as _), &mut tm);
        tm
    };
    Local {
        year: tm.tm_year + 1900,
        month: tm.tm_mon as u32 + 1,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday: tm.tm_wday as u32,
    }
}

pub fn now() -> Local {
    local(unix_now())
}

impl Local {
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn clock(&self, use_24h: bool) -> String {
        if use_24h {
            return format!("{:02}:{:02}", self.hour, self.minute);
        }
        let hour = if self.hour.is_multiple_of(12) { 12 } else { self.hour % 12 };
        format!("{hour}:{:02} {}", self.minute, if self.hour < 12 { "AM" } else { "PM" })
    }
}

/// The moment a local wall clock shows this time; `None` for impossible dates.
pub fn to_unix(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Option<i64> {
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
    {
        return None;
    }
    // SAFETY: `tm` is plain data that `mktime` reads and normalises.
    let unix = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month as i32 - 1;
        tm.tm_mday = day as i32;
        tm.tm_hour = hour as i32;
        tm.tm_min = minute as i32;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm)
    };
    Some(unix as i64)
}

/// The C library reads the time zone once. Programs that show a clock for a long
/// time call this first to notice when another zone was chosen.
pub fn follow_zone() {
    use std::os::unix::fs::MetadataExt;
    use std::sync::Mutex;
    // The inner `None` is a system where nobody has chosen a zone yet.
    static LAST: Mutex<Option<Option<(u64, i64)>>> = Mutex::new(None);
    let now = std::fs::symlink_metadata("/etc/localtime").ok().map(|m| (m.ino(), m.mtime()));
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|last| last != now) {
        let Some(next) = other_spelling(std::env::var("TZ").ok().as_deref()) else { return };
        // SAFETY: Rust code reads the environment under the lock `set_var` takes;
        // C code of ours only looks at it inside the time functions, which run on
        // this same thread.
        unsafe { std::env::set_var("TZ", next) };
    }
    *last = Some(now);
}

/// musl reads the zone again only when the text of `TZ` changes. These two mean the same
/// file, and without `TZ` it takes the first one. `None` for a zone somebody has set.
fn other_spelling(now: Option<&str>) -> Option<&'static str> {
    match now {
        None | Some("/etc/localtime") => Some(":/etc/localtime"),
        Some(":/etc/localtime") => Some("/etc/localtime"),
        Some(_) => None,
    }
}

/// Calls back at every full minute, and at once when the computer wakes up or somebody
/// sets the clock: the timers of a program stand still while the computer sleeps.
pub fn every_minute(changed: impl Fn() + Send + 'static) {
    use rustix::time::{
        Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
        timerfd_settime,
    };
    let run = move || -> rustix::io::Result<()> {
        let timer = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC)?;
        let flags = TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET;
        loop {
            let next = Timespec { tv_sec: next_minute(unix_now()), tv_nsec: 0 };
            let once = Timespec { tv_sec: 0, tv_nsec: 0 };
            timerfd_settime(&timer, flags, &Itimerspec { it_interval: once, it_value: next })?;
            match rustix::io::read(&timer, &mut [0; 8]) {
                // Somebody has set the clock.
                Ok(_) | Err(rustix::io::Errno::CANCELED) => changed(),
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error),
            }
        }
    };
    let spawned = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        if let Err(error) = run() {
            crate::log!("the clock stands still: {error}");
        }
    });
    if let Err(error) = spawned {
        crate::log!("the clock stands still: {error}");
    }
}

fn next_minute(unix: i64) -> i64 {
    unix - unix.rem_euclid(60) + 60
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 is Sunday (Sakamoto's method).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const OFFSET: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    (y + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + OFFSET[month as usize - 1]
        + day as i32)
        .rem_euclid(7) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_zone() {
        // What musl uses without `TZ` would change nothing.
        assert_eq!(other_spelling(None), Some(":/etc/localtime"));
        assert_eq!(other_spelling(Some(":/etc/localtime")), Some("/etc/localtime"));
        assert_eq!(other_spelling(Some("/etc/localtime")), Some(":/etc/localtime"));
        assert_eq!(other_spelling(Some("Asia/Tokyo")), None);
    }

    #[test]
    fn full_minutes() {
        assert_eq!(next_minute(0), 60);
        assert_eq!(next_minute(59), 60);
        assert_eq!(next_minute(60), 120);
    }

    #[test]
    fn calendar() {
        assert_eq!(weekday(2026, 12, 22), 2);
        assert_eq!(weekday(2000, 2, 29), 2);
        assert_eq!((days_in_month(1900, 2), days_in_month(2000, 2)), (28, 29));
    }

    #[test]
    fn wall_clock_and_back() {
        let unix = to_unix(2026, 12, 22, 18, 5).unwrap();
        let there = local(unix);
        assert_eq!((there.date().as_str(), there.hour, there.minute), ("2026-12-22", 18, 5));
        assert_eq!(to_unix(2026, 2, 29, 0, 0), None);
        assert_eq!(to_unix(2026, 13, 1, 0, 0), None);
        assert_eq!(to_unix(2026, 1, 1, 24, 0), None);
    }

    #[test]
    fn twelve_hour_clock() {
        let at =
            |hour| Local { year: 2026, month: 1, day: 1, hour, minute: 5, second: 0, weekday: 0 };
        assert_eq!(at(0).clock(false), "12:05 AM");
        assert_eq!(at(12).clock(false), "12:05 PM");
        assert_eq!(at(23).clock(true), "23:05");
    }
}
