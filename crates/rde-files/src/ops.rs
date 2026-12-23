//! Copying, moving and deleting on a worker thread.

use crate::trash;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Copy { sources: Vec<PathBuf>, target: PathBuf },
    Move { sources: Vec<PathBuf>, target: PathBuf },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Restore(Vec<PathBuf>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Replace,
    KeepBoth,
    Skip,
    Cancel,
}

#[derive(Debug)]
pub enum Report {
    Progress {
        done: u64,
        total: u64,
        name: String,
    },
    /// Waits for an answer: the target already exists.
    Conflict {
        name: String,
        both_folders: bool,
    },
    Finished {
        errors: Vec<(PathBuf, io::Error)>,
    },
}

/// Answers a conflict; `true` applies the answer to all further ones.
pub type Reply = (Answer, bool);

pub struct Worker<F: Fn(Report)> {
    report: F,
    replies: Receiver<Reply>,
    pub cancel: Arc<AtomicBool>,
    remembered: Option<Answer>,
    total: u64,
    done: u64,
    last_report: Instant,
    /// Something was copied that may not be on the disk yet.
    unwritten: bool,
    errors: Vec<(PathBuf, io::Error)>,
}

impl<F: Fn(Report)> Worker<F> {
    pub fn new(report: F, replies: Receiver<Reply>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            report,
            replies,
            cancel,
            remembered: None,
            total: 0,
            done: 0,
            last_report: Instant::now(),
            unwritten: false,
            errors: Vec::new(),
        }
    }

    pub fn run(mut self, job: Job) {
        match job {
            Job::Copy { sources, target } => self.transfer(&sources, &target, false),
            Job::Move { sources, target } => self.transfer(&sources, &target, true),
            Job::Trash(paths) => self.each(&paths, trash::put),
            Job::Restore(paths) => self.each(&paths, trash::restore),
            Job::Delete(paths) => self.each(&paths, |path| {
                remove(path)?;
                if trash::holds(path) {
                    trash::forget(path);
                }
                Ok(())
            }),
        }
        (self.report)(Report::Finished { errors: self.errors });
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn each(&mut self, paths: &[PathBuf], action: impl Fn(&Path) -> io::Result<()>) {
        self.total = paths.len() as u64;
        for path in paths {
            if self.cancelled() {
                return;
            }
            self.progress(path, 1);
            if let Err(error) = action(path) {
                self.errors.push((path.clone(), error));
            }
        }
    }

    fn progress(&mut self, path: &Path, amount: u64) {
        self.done += amount;
        // Often enough to look alive without keeping an old CPU busy drawing.
        if self.last_report.elapsed() >= Duration::from_millis(150) {
            self.last_report = Instant::now();
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            (self.report)(Report::Progress { done: self.done, total: self.total, name });
        }
    }

    fn transfer(&mut self, sources: &[PathBuf], target: &Path, moving: bool) {
        self.transfer_all(sources, target, moving);
        // Once for everything: waiting for the disk after each of many small files takes
        // minutes on an old one. "Finished" has to mean that a stick can be pulled out.
        if std::mem::take(&mut self.unwritten)
            && let Err(error) = fs::File::open(target).and_then(|dir| Ok(rustix::fs::syncfs(dir)?))
        {
            self.errors.push((target.to_path_buf(), error));
        }
    }

    fn transfer_all(&mut self, sources: &[PathBuf], target: &Path, moving: bool) {
        self.total = sources.iter().map(|s| tree_size(s)).sum();
        for source in sources {
            if self.cancelled() {
                return;
            }
            let Some(name) = source.file_name() else { continue };
            if target.starts_with(source) {
                self.errors.push((source.clone(), io::ErrorKind::InvalidInput.into()));
                continue;
            }
            let destination = target.join(name);
            if destination == *source {
                if moving {
                    continue;
                }
                // Copying into the same folder makes a duplicate.
                self.place(source, &free_name(&destination), false);
                continue;
            }
            self.place(source, &destination, moving);
        }
    }

    fn ask(&mut self, destination: &Path, both_folders: bool) -> Answer {
        if let Some(answer) = self.remembered {
            return answer;
        }
        let name = destination.file_name().unwrap_or_default().to_string_lossy().into_owned();
        (self.report)(Report::Conflict { name, both_folders });
        // The window is gone if nobody can answer.
        let (answer, always) = self.replies.recv().unwrap_or((Answer::Cancel, true));
        if always {
            self.remembered = Some(answer);
        }
        answer
    }

    /// Copies or moves one item, asking when something is in the way.
    /// Returns whether the source was completely dealt with.
    fn place(&mut self, source: &Path, destination: &Path, moving: bool) -> bool {
        if self.cancelled() {
            return false;
        }
        let result = self.try_place(source, destination, moving);
        result.unwrap_or_else(|error| {
            if !self.cancelled() {
                self.errors.push((source.to_path_buf(), error));
            }
            false
        })
    }

    fn try_place(&mut self, source: &Path, destination: &Path, moving: bool) -> io::Result<bool> {
        let meta = fs::symlink_metadata(source)?;
        let mut destination = destination.to_path_buf();
        let mut replace = false;
        if let Ok(existing) = fs::symlink_metadata(&destination) {
            if (existing.dev(), existing.ino()) == (meta.dev(), meta.ino()) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            let both_folders = meta.is_dir() && existing.is_dir();
            match self.ask(&destination, both_folders) {
                // Folders are merged, asking again for the files inside.
                Answer::Replace if both_folders => {
                    return self.place_children(source, &destination, moving);
                }
                // A file never silently takes the place of a whole folder.
                Answer::Replace if existing.is_dir() => {
                    return Err(io::ErrorKind::IsADirectory.into());
                }
                Answer::Replace => replace = true,
                Answer::KeepBoth => destination = free_name(&destination),
                Answer::Skip => return Ok(false),
                Answer::Cancel => {
                    self.cancel.store(true, Ordering::Relaxed);
                    return Ok(false);
                }
            }
        }
        if moving {
            let size = tree_size(source);
            let moved = if replace && meta.is_dir() {
                // `rename` cannot put a folder over a file.
                fs::remove_file(&destination).and_then(|()| fs::rename(source, &destination))
            } else {
                fs::rename(source, &destination)
            };
            match moved {
                Ok(()) => {
                    self.progress(source, size);
                    return Ok(true);
                }
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
                Err(error) => return Err(error),
            }
        }
        if meta.is_dir() {
            if replace {
                fs::remove_file(&destination).or_else(ignore_missing)?;
            }
            fs::create_dir(&destination)?;
            let complete = self.place_children(source, &destination, moving)?;
            fs::set_permissions(&destination, meta.permissions())?;
            Ok(complete)
        } else {
            // The old file, or the original, is gone right after this.
            self.copy_file(source, &destination, &meta, moving || replace)?;
            if moving {
                fs::remove_file(source)?;
            }
            Ok(true)
        }
    }

    fn place_children(
        &mut self,
        source: &Path,
        destination: &Path,
        moving: bool,
    ) -> io::Result<bool> {
        let mut complete = true;
        // Collected first: the folder changes while its content moves away.
        let children = fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()?;
        for child in children {
            complete &= self.place(&child.path(), &destination.join(child.file_name()), moving);
        }
        if moving && complete {
            fs::remove_dir(source)?;
        }
        Ok(complete)
    }

    /// Writes next to the destination and renames, so that an interrupted copy
    /// neither destroys the old file nor leaves half a new one.
    fn copy_file(
        &mut self,
        source: &Path,
        destination: &Path,
        meta: &fs::Metadata,
        write_now: bool,
    ) -> io::Result<()> {
        let mut name = std::ffi::OsString::from(".");
        name.push(destination.file_name().ok_or(io::ErrorKind::InvalidInput)?);
        name.push(".rde-part");
        let part = destination.with_file_name(name);
        if meta.is_symlink() {
            fs::remove_file(&part).or_else(ignore_missing)?;
            symlink(fs::read_link(source)?, &part)?;
            return fs::rename(&part, destination);
        }
        if !meta.is_file() {
            // Devices, sockets and pipes have no content to copy.
            return Err(io::ErrorKind::Unsupported.into());
        }
        let result = self.copy_content(source, &part, meta, write_now);
        let result = result.and_then(|()| fs::rename(&part, destination));
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }

    fn copy_content(
        &mut self,
        source: &Path,
        part: &Path,
        meta: &fs::Metadata,
        write_now: bool,
    ) -> io::Result<()> {
        let mut input = fs::File::open(source)?;
        let mut output = fs::File::create(part)?;
        let mut buffer = vec![0; 256 * 1024];
        loop {
            if self.cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let count = match input.read(&mut buffer) {
                Ok(0) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                count => count?,
            };
            output.write_all(&buffer[..count])?;
            self.progress(source, count as u64);
        }
        // Not the setuid bits: the copy belongs to somebody else.
        output.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))?;
        if let Ok(modified) = meta.modified() {
            let _ = output.set_modified(modified);
        }
        if write_now {
            return output.sync_all();
        }
        self.unwritten = true;
        Ok(())
    }
}

fn ignore_missing(error: io::Error) -> io::Result<()> {
    if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) }
}

fn remove(path: &Path) -> io::Result<()> {
    // `remove_dir_all` does not follow links, also not below the folder.
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries.flatten().map(|e| tree_size(&e.path())).sum()
}

/// `name (2).ext`, `name (3).ext`, … whichever is unused.
pub fn free_name(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (stem, extension) = split_name(&name);
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){extension}")))
        .find(|candidate| fs::symlink_metadata(candidate).is_err())
        .expect("the range does not end")
}

/// The extension includes the dot; `.bashrc` has none and `a.tar.gz` a double one.
pub fn split_name(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&i| i > 0) else { return (name, "") };
    let double = name[..dot].strip_suffix(".tar").filter(|stem| !stem.is_empty());
    name.split_at(double.map_or(dot, str::len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// Runs a job with prepared answers and returns the names it asked about.
    fn run(job: Job, answers: &[Reply]) -> (Vec<String>, usize) {
        let (sender, replies) = channel();
        answers.iter().for_each(|a| sender.send(*a).unwrap());
        drop(sender);
        let (reports, received) = channel();
        let worker =
            Worker::new(move |r| drop(reports.send(r)), replies, Arc::new(AtomicBool::new(false)));
        worker.run(job);
        let (mut asked, mut errors) = (Vec::new(), 0);
        for report in received {
            match report {
                Report::Conflict { name, .. } => asked.push(name),
                Report::Finished { errors: e } => errors = e.len(),
                Report::Progress { .. } => {}
            }
        }
        (asked, errors)
    }

    fn tree(name: &str) -> PathBuf {
        let dir = crate::test_dir(name);
        for (path, text) in [("a/x", "new"), ("a/sub/y", "y"), ("b/a/x", "old"), ("b/a/z", "z")] {
            fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            fs::write(dir.join(path), text).unwrap();
        }
        dir
    }
    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn merge_and_replace() {
        let d = tree("merge");
        let job = Job::Move { sources: vec![d.join("a")], target: d.join("b") };
        assert_eq!(run(job, &[(Answer::Replace, true)]), (vec!["a".into()], 0));
        assert_eq!(read(d.join("b/a/x")), "new");
        assert_eq!(read(d.join("b/a/z")), "z");
        assert_eq!(read(d.join("b/a/sub/y")), "y");
        assert!(!d.join("a").exists());
    }

    #[test]
    fn skipped_files_stay_where_they_are() {
        let d = tree("skip");
        let job = Job::Move { sources: vec![d.join("a")], target: d.join("b") };
        let (asked, errors) = run(job, &[(Answer::Replace, false), (Answer::Skip, false)]);
        assert_eq!((asked, errors), (vec!["a".into(), "x".into()], 0));
        assert_eq!(read(d.join("a/x")), "new");
        assert_eq!(read(d.join("b/a/x")), "old");
        assert!(d.join("b/a/sub/y").exists());
    }

    #[test]
    fn keep_both_and_duplicate() {
        let d = tree("both");
        let job = Job::Copy { sources: vec![d.join("a/x")], target: d.join("b/a") };
        run(job, &[(Answer::KeepBoth, false)]);
        assert_eq!(read(d.join("b/a/x (2)")), "new");
        run(Job::Copy { sources: vec![d.join("a/x")], target: d.join("a") }, &[]);
        assert_eq!(read(d.join("a/x (2)")), "new");
    }

    #[test]
    fn copying_over_a_file() {
        let d = tree("over");
        let job = Job::Copy { sources: vec![d.join("a")], target: d.join("b") };
        assert_eq!(run(job, &[(Answer::Replace, true)]), (vec!["a".into()], 0));
        assert_eq!((read(d.join("a/x")), read(d.join("b/a/x"))), ("new".into(), "new".into()));
        assert_eq!(read(d.join("b/a/sub/y")), "y");
        // Nothing half finished stays behind.
        assert_eq!(fs::read_dir(d.join("b/a")).unwrap().count(), 3);
    }

    #[test]
    fn no_folder_into_itself() {
        let d = tree("itself");
        let job = Job::Copy { sources: vec![d.join("a")], target: d.join("a/sub") };
        assert_eq!(run(job, &[]).1, 1);
        assert!(!d.join("a/sub/a").exists());
    }

    #[test]
    fn cancel_keeps_everything() {
        let d = tree("cancel");
        run(Job::Move { sources: vec![d.join("a")], target: d.join("b") }, &[]);
        assert_eq!((read(d.join("a/x")), read(d.join("b/a/x"))), ("new".into(), "old".into()));
    }

    #[test]
    fn deleting_a_link_keeps_its_target() {
        let d = tree("link");
        symlink(d.join("a"), d.join("l")).unwrap();
        assert_eq!(run(Job::Delete(vec![d.join("l")]), &[]).1, 0);
        assert!(!d.join("l").exists() && d.join("a/x").exists());
    }

    #[test]
    fn names() {
        assert_eq!(split_name("a.tar.gz"), ("a", ".tar.gz"));
        assert_eq!(split_name(".bashrc"), (".bashrc", ""));
        assert_eq!(split_name("a.b.c"), ("a.b", ".c"));
        assert_eq!(split_name(".tar.gz"), (".tar", ".gz"));
    }
}
