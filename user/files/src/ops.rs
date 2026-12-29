//! File operations on a worker thread: copy, move (rename on the same filesystem, copy then
//! delete across filesystems) and recursive delete, with progress, cancel and the first
//! error reported precisely. Trees are walked with explicit stacks (no recursion). A copy
//! leaves out what cannot be read (on a damaged disk, or a kind of file only its own system
//! reads) and goes on; any other error stops the operation. What a copy replaces stays until
//! the copy is whole.
//!
//! A damaged folder may have a name twice, and only one of them can be opened by it: the second
//! finds its place taken, and is left out too.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use files_core::names::unique_name;
use files_core::path::{file_name, join, parent};
use files_core::plan::{Mode, Step};
use sora_rt::Result;
use sora_rt::error::Error;
use sora_rt::fs::{self, File};
use sora_rt::time::Instant;

use crate::jobs::{Job, Notifier, Waker, spawn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    Delete,
}

impl OpKind {
    /// "copy" in "Couldn't copy ...".
    pub fn verb(self) -> &'static str {
        match self {
            OpKind::Copy => "copy",
            OpKind::Move => "move",
            OpKind::Delete => "delete",
        }
    }

    /// "Copying" in the progress bar.
    pub fn progressive(self) -> &'static str {
        match self {
            OpKind::Copy => "Copying",
            OpKind::Move => "Moving",
            OpKind::Delete => "Deleting",
        }
    }
}

/// Progress of an operation, shared with the UI.
pub struct OpState {
    pub kind: OpKind,
    /// Counting what there is to do.
    pub preparing: bool,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub items_total: u64,
    pub items_done: u64,
    /// Name of the item being worked on.
    pub current: String,
    /// The first error and the path it happened on (the operation stopped there).
    pub error: Option<(Error, String)>,
    /// Copying: what could not be read and was left out, how many, and the first of them with
    /// the reason. The others were copied.
    pub left_out: u64,
    pub left_out_first: Option<(Error, String)>,
    /// Copying: files copied whole of which the disk says that they may be damaged; the first.
    pub doubtful: u64,
    pub doubtful_first: Option<String>,
    /// The first copy that did not replace what it should have, as it is not whole, or may be
    /// damaged: it is beside it.
    pub beside: Option<String>,
    pub canceled: bool,
    pub done: bool,
    /// Top-level destinations completed (to select them afterwards).
    pub finished: Vec<String>,
    /// Top-level items in the request.
    pub top: usize,
    pub started_ns: u64,
    pub ended_ns: u64,
}

impl OpState {
    fn new(kind: OpKind, top: usize) -> OpState {
        OpState {
            kind,
            preparing: true,
            bytes_total: 0,
            bytes_done: 0,
            items_total: 0,
            items_done: 0,
            current: String::new(),
            error: None,
            left_out: 0,
            left_out_first: None,
            doubtful: 0,
            doubtful_first: None,
            beside: None,
            canceled: false,
            done: false,
            finished: Vec::new(),
            top,
            started_ns: Instant::now().as_nanos(),
            ended_ns: 0,
        }
    }

    /// 0..=1 for the progress bar. Each item also counts as 4 KiB of work, so thousands of
    /// small files advance the bar as steadily as one big file.
    pub fn fraction(&self) -> f32 {
        const ITEM: u64 = 4096;
        let total = self.bytes_total + self.items_total * ITEM;
        if total == 0 {
            return 0.0;
        }
        ((self.bytes_done + self.items_done * ITEM) as f64 / total as f64) as f32
    }
}

/// Copy buffer size: large enough to amortise syscalls, small enough to cancel promptly.
const CHUNK: usize = 256 * 1024;

struct Ctx<'a> {
    job: &'a Job<OpState>,
    n: &'a Notifier,
    buf: Vec<u8>,
}

impl Ctx<'_> {
    fn update(&self, f: impl FnOnce(&mut OpState)) {
        f(&mut self.job.state.lock());
        self.n.tick();
    }

    fn check(&self) -> Result<()> {
        if self.job.canceled() {
            Err(Error::CANCELED)
        } else {
            Ok(())
        }
    }

    /// Notes something to copy that cannot be read; the operation goes on. Not for a move,
    /// which would then remove it: that one stops.
    fn leave_out(&self, e: Error, path: &str) -> Result<()> {
        if e == Error::CANCELED || self.job.state.lock().kind != OpKind::Copy {
            return Err(self.fail(e, path));
        }
        self.update(|st| {
            st.left_out += 1;
            st.left_out_first.get_or_insert((e, String::from(path)));
        });
        Ok(())
    }

    fn fail(&self, e: Error, path: &str) -> Error {
        if e != Error::CANCELED {
            let mut st = self.job.state.lock();
            if st.error.is_none() {
                st.error = Some((e, String::from(path)));
            }
        }
        e
    }
}

/// Counts bytes and items below `path` (itself included).
fn measure(cx: &Ctx<'_>, path: &str, is_dir: bool) -> Result<(u64, u64)> {
    // What a copy cannot read it says when it gets there.
    let copying = cx.job.state.lock().kind == OpKind::Copy;
    if !is_dir {
        return match fs::metadata(path) {
            Err(_) if copying => Ok((0, 1)),
            r => r.map(|m| (m.size, 1)).map_err(|e| cx.fail(e, path)),
        };
    }
    let (mut bytes, mut items) = (0, 1);
    let mut stack = vec![String::from(path)];
    while let Some(d) = stack.pop() {
        cx.check()?;
        let rd = match fs::read_dir(&d) {
            Err(_) if copying => continue,
            r => r.map_err(|e| cx.fail(e, &d))?,
        };
        for e in rd {
            let e = match e {
                Err(_) if copying => break,
                r => r.map_err(|e| cx.fail(e, &d))?,
            };
            items += 1;
            if e.is_dir() {
                stack.push(join(&d, &e.name));
            } else {
                bytes += e.size;
            }
        }
    }
    Ok((bytes, items))
}

fn copy_file(cx: &mut Ctx<'_>, src: &str, dst: &str) -> Result<()> {
    let s = match File::open(src) {
        Ok(s) => s,
        Err(e) => {
            cx.update(|st| st.items_done += 1);
            return cx.leave_out(e, src);
        }
    };
    let (size, mtime, mode) = s.metadata().map_or((u64::MAX, 0, 0o644), |m| {
        (m.size, m.mtime, m.mode_for_copy())
    });
    // Never clobber: what a copy replaces is removed after it.
    let d = match fs::create_as(dst, mode) {
        Err(e @ Error::ALREADY_EXISTS) => {
            cx.update(|st| st.items_done += 1);
            return cx.leave_out(e, src);
        }
        r => r.map_err(|e| cx.fail(e, dst))?,
    };
    cx.update(|st| st.current = String::from(file_name(src)));
    // Not by the sizes in the folders: those of a damaged one may all be 0.
    if cx.buf.is_empty() {
        cx.buf = vec![0; CHUNK];
    }
    let (mut unread, mut done) = (None, 0);
    let r = (|| -> Result<()> {
        loop {
            cx.check()?;
            let n = s.read(&mut cx.buf).inspect_err(|&e| unread = Some(e))?;
            if n == 0 {
                return Ok(());
            }
            d.write_all(&cx.buf[..n]).map_err(|e| cx.fail(e, dst))?;
            done += n as u64;
            cx.update(|st| st.bytes_done += n as u64);
        }
    })();
    cx.update(|st| st.items_done += 1);
    // An error after the last byte: the disk has more of the file, or less, than its size says.
    // All there is of it is worth keeping, but not worth losing the source for.
    let copying = cx.job.state.lock().kind == OpKind::Copy;
    let doubtful = copying && unread == Some(Error::IO) && done == size;
    if r.is_ok() || doubtful {
        if mtime != 0 {
            let _ = d.set_modified(mtime);
        }
        if doubtful {
            cx.update(|st| {
                st.doubtful += 1;
                st.doubtful_first.get_or_insert_with(|| String::from(src));
            });
        }
        return Ok(());
    }
    // No half-copied files left behind.
    drop(d);
    let _ = fs::remove_file(dst);
    match unread {
        Some(e) => cx.leave_out(e, src),
        None => r,
    }
}

/// Copies a file or a whole tree to `dst` (which must not exist).
fn copy_tree(cx: &mut Ctx<'_>, src: &str, dst: &str, is_dir: bool) -> Result<()> {
    if !is_dir {
        return copy_file(cx, src, dst);
    }
    let mut stack = vec![(String::from(src), String::from(dst))];
    // The modes of the folders made, given at the end: one may not let anything be made in it.
    let mut modes = Vec::new();
    while let Some((s, d)) = stack.pop() {
        cx.check()?;
        let made = fs::create_dir(&d);
        cx.update(|st| st.items_done += 1);
        match made {
            Err(e @ Error::ALREADY_EXISTS) if d != dst => {
                cx.leave_out(e, &s)?;
                continue;
            }
            r => r.map_err(|e| cx.fail(e, &d))?,
        }
        if let Ok(m) = fs::metadata(&s) {
            modes.push((d.clone(), m.mode_for_copy()));
        }
        let mut entries: Vec<fs::DirEntry> = Vec::new();
        match fs::read_dir(&s) {
            Ok(rd) => {
                for e in rd {
                    match e {
                        Ok(e) => entries.push(e),
                        Err(e) => cx.leave_out(e, &s)?,
                    }
                }
            }
            Err(e) => cx.leave_out(e, &s)?,
        }
        for e in entries {
            let (sp, dp) = (join(&s, &e.name), join(&d, &e.name));
            if e.is_dir() {
                stack.push((sp, dp));
            } else if e.is_dir_link(&s) {
                cx.leave_out(Error::UNSUPPORTED, &sp)?;
            } else {
                copy_file(cx, &sp, &dp)?;
            }
        }
    }
    for (d, mode) in modes.iter().rev() {
        fs::chmod(d, *mode).map_err(|e| cx.fail(e, d))?;
    }
    Ok(())
}

/// Removes a file or a whole tree.
fn remove_tree(cx: &Ctx<'_>, path: &str, is_dir: bool) -> Result<()> {
    if !is_dir {
        fs::remove_file(path).map_err(|e| cx.fail(e, path))?;
        cx.update(|st| st.items_done += 1);
        return Ok(());
    }
    // Depth-first: a directory is removed once everything below it is gone.
    let mut stack: Vec<(String, bool)> = vec![(String::from(path), false)];
    while let Some((d, emptied)) = stack.pop() {
        cx.check()?;
        if emptied {
            fs::remove_dir(&d).map_err(|e| cx.fail(e, &d))?;
            cx.update(|st| {
                st.items_done += 1;
                st.current = String::from(file_name(&d));
            });
            continue;
        }
        stack.push((d.clone(), true));
        let entries: Vec<fs::DirEntry> = fs::read_dir(&d)
            .map_err(|e| cx.fail(e, &d))?
            .collect::<Result<_>>()
            .map_err(|e| cx.fail(e, &d))?;
        for e in entries {
            let p = join(&d, &e.name);
            if e.is_dir() {
                stack.push((p, false));
            } else {
                cx.check()?;
                fs::remove_file(&p).map_err(|e| cx.fail(e, &p))?;
                cx.update(|st| st.items_done += 1);
            }
        }
    }
    Ok(())
}

/// Copies the source of `s` to its destination. What it replaces goes once the copy is whole;
/// until then, and otherwise, the copy is beside it. Returns where the copy is, if there is one,
/// and whether it is whole.
fn copy_step(cx: &mut Ctx<'_>, s: &Step) -> Result<(Option<String>, bool)> {
    let flaws = |cx: &Ctx<'_>| {
        let st = cx.job.state.lock();
        (st.left_out, st.doubtful)
    };
    let old = fs::metadata(&s.dst).ok().filter(|_| s.replace);
    let mut to = s.dst.clone();
    if old.is_some() {
        let dir = parent(&s.dst).unwrap_or("/");
        to = join(
            dir,
            &unique_name(file_name(&s.dst), s.is_dir, |n| fs::exists(&join(dir, n))),
        );
    }
    let before = flaws(cx);
    copy_tree(cx, &s.src, &to, s.is_dir)?;
    // A file that takes the place of another keeps that one's mode and owner.
    if !s.is_dir
        && s.replace
        && let Ok(m) = fs::metadata(&s.dst)
        && !m.is_dir()
        && fs::exists(&to)
    {
        fs::keep(&to, &m).map_err(|e| cx.fail(e, &to))?;
    }
    let after = flaws(cx);
    if !s.is_dir && after.0 > before.0 {
        return Ok((None, false)); // a file that could not be read
    }
    let whole = after == before;
    if let Some(old) = old {
        if !whole {
            cx.update(|st| {
                st.beside.get_or_insert_with(|| to.clone());
            });
        } else {
            let items = cx.job.state.lock().items_done;
            remove_tree(cx, &s.dst, old.is_dir())?;
            cx.job.state.lock().items_done = items;
            fs::rename(&to, &s.dst).map_err(|e| cx.fail(e, &to))?;
            to = s.dst.clone();
        }
    }
    Ok((Some(to), whole))
}

fn same_fs(a: &str, b_dir: &str) -> bool {
    match (fs::metadata(a), fs::metadata(b_dir)) {
        (Ok(x), Ok(y)) => x.fs_id == y.fs_id,
        _ => false,
    }
}

fn finish(job: &Job<OpState>, r: Result<()>) {
    let mut st = job.state.lock();
    st.canceled = r == Err(Error::CANCELED);
    st.done = true;
    st.ended_ns = Instant::now().as_nanos();
}

/// Copies or moves the planned `steps` (conflicts already resolved).
pub fn paste(steps: Vec<Step>, mode: Mode, waker: &Waker) -> Result<Arc<Job<OpState>>> {
    let kind = if mode == Mode::Copy {
        OpKind::Copy
    } else {
        OpKind::Move
    };
    let top = steps.len();
    spawn(OpState::new(kind, top), waker, 80, move |job, n| {
        let mut cx = Ctx {
            job,
            n,
            buf: Vec::new(),
        };
        let r = (|| -> Result<()> {
            // Moves within one filesystem are renames: nothing to measure or copy.
            let renames: Vec<bool> = steps
                .iter()
                .map(|s| mode == Mode::Move && same_fs(&s.src, parent(&s.dst).unwrap_or("/")))
                .collect();
            let (mut bytes, mut items) = (0, 0);
            for (s, &rn) in steps.iter().zip(&renames) {
                if rn {
                    items += 1;
                } else {
                    let (b, i) = measure(&cx, &s.src, s.is_dir)?;
                    bytes += b;
                    items += i;
                }
            }
            cx.update(|st| {
                st.preparing = false;
                st.bytes_total = bytes;
                st.items_total = items;
            });
            for (s, &rn) in steps.iter().zip(&renames) {
                cx.check()?;
                cx.update(|st| st.current = String::from(file_name(&s.src)));
                let mut to = Some(s.dst.clone());
                if rn {
                    fs::metadata(&s.src).map_err(|e| cx.fail(e, &s.src))?;
                    if s.replace
                        && let Ok(m) = fs::metadata(&s.dst)
                    {
                        remove_tree(&cx, &s.dst, m.is_dir())?;
                    }
                    match fs::rename(&s.src, &s.dst) {
                        Ok(()) => cx.update(|st| st.items_done += 1),
                        Err(e) => return Err(cx.fail(e, &s.src)),
                    }
                } else {
                    let whole;
                    (to, whole) = copy_step(&mut cx, s)?;
                    if mode == Mode::Move && whole {
                        // The copy is complete: only now does the source go.
                        let before = cx.job.state.lock().items_done;
                        remove_tree(&cx, &s.src, s.is_dir)?;
                        cx.job.state.lock().items_done = before;
                    }
                }
                cx.update(|st| st.finished.extend(to));
            }
            Ok(())
        })();
        finish(job, r);
    })
}

/// Deletes `paths` (files or whole trees) permanently.
pub fn delete(paths: Vec<(String, bool)>, waker: &Waker) -> Result<Arc<Job<OpState>>> {
    let top = paths.len();
    spawn(
        OpState::new(OpKind::Delete, top),
        waker,
        80,
        move |job, n| {
            let cx = Ctx {
                job,
                n,
                buf: Vec::new(),
            };
            let r = (|| -> Result<()> {
                let mut items = 0;
                for (p, d) in &paths {
                    items += if *d { measure(&cx, p, true)?.1 } else { 1 };
                }
                cx.update(|st| {
                    st.preparing = false;
                    st.items_total = items;
                });
                for (p, d) in &paths {
                    cx.update(|st| st.current = String::from(file_name(p)));
                    remove_tree(&cx, p, *d)?;
                    cx.update(|st| st.finished.push(p.clone()));
                }
                Ok(())
            })();
            finish(job, r);
        },
    )
}
