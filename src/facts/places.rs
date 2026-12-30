//! What the readers of all trees of a server share: how many of them run at once, whose turn it is, which content is
//! being read already, and that they end with the server.

use super::files::Stale;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// A reader that has just begun takes about as much more memory, in bytes.
const STILL_GROWS: u64 = 400 << 20;

/// How many programs may read at once. All trees of a server share it: many agents ask in as many trees, and each reader
/// takes a processor and up to 1.5 GB.
#[derive(Clone)]
pub struct Places {
    all: usize,
    taken: Arc<AtomicUsize>,
    turns: Arc<Mutex<Turns>>,
    readings: Arc<Mutex<Readings>>,
}

/// Which tree reads now. One reads after the other: first those that somebody has asked about, and of these as of the
/// others the one with the least left. So that none waits for ever behind small ones, each is due at a count of sources:
/// what the server had begun to read when it came, and its own. Whoever comes later goes before it only when due
/// earlier, so that at most as many sources go before it as it has itself.
#[derive(Default)]
struct Turns {
    /// How many sources the server has begun to read.
    begun: usize,
    /// The number the last tree got.
    last: usize,
    /// Number the lists across trees in the order their readers got a place.
    granted: usize,
    waiting: HashMap<usize, Waiting>,
}

struct Waiting {
    left: usize,
    due: usize,
    is_asked: bool,
}

/// A tree among those that wait for their turn.
pub(super) struct Turn {
    tree: usize,
    turns: Arc<Mutex<Turns>>,
}

/// What is being read, by the unit and the content of all that it reads.
type Readings = HashMap<(String, String), Arc<Reading>>;

/// One unit in one content, for every tree that has it.
#[derive(Default)]
pub(super) struct Reading {
    has_ended: AtomicBool,
}

/// Who reads a unit whose content another tree may want as well.
pub(super) enum Claim {
    Ours(Ours),
    Others(Arc<Reading>),
}

/// A reading that this tree does for all. It has ended when this is gone, and then stands in the store, if anything came
/// of it.
pub(super) struct Ours {
    key: (String, String),
    reading: Arc<Reading>,
    readings: Arc<Mutex<Readings>>,
}

impl Places {
    pub fn new(all: usize) -> Self {
        end_with_this_program();
        Self { all: all.max(1), taken: Arc::default(), turns: Arc::default(), readings: Arc::default() }
    }

    /// The same places for another project. What is being read stays apart, for two of them can call a unit the same.
    pub(super) fn apart(&self) -> Self {
        Self { readings: Arc::default(), ..self.clone() }
    }

    /// A tree that has nothing to read yet.
    pub(super) fn turn(&self) -> Turn {
        let mut turns = lock(&self.turns);
        turns.last += 1;
        Turn { tree: turns.last, turns: self.turns.clone() }
    }

    /// A place for a tree whose turn it is.
    pub(super) fn take_in(&self, turn: &Turn, first: bool) -> Option<(Place, usize)> {
        let mut turns = lock(&turn.turns);
        if turns.now() != Some(turn.tree) {
            return None;
        }
        let place = self.take(first)?;
        turns.granted += 1;
        Some((place, turns.granted))
    }

    fn background(&self) -> usize {
        self.all - self.all / 4
    }

    /// Each unused place leaves both the start of a reader and its growth to the others.
    /// Allow for the names reader or the last readers of another tree.
    pub(super) fn starting_room(&self, here: usize) -> usize {
        let others = self.taken.load(Ordering::Relaxed).saturating_sub(here);
        let each = 80 + (STILL_GROWS >> 20) as usize;
        (self.background() * each).saturating_sub(others * 1500)
    }

    /// A place, if one is free. What nobody has just changed leaves a quarter of them to the others, and some memory.
    /// While that is short one program reads at a time.
    pub(super) fn take(&self, first: bool) -> Option<Place> {
        let taken = self.taken.load(Ordering::Relaxed) as u64;
        let grows = if first { 0 } else { taken * STILL_GROWS };
        if taken > 0 && memory().is_some_and(|(free, all)| free < all / 8 + grows) {
            return None;
        }
        let most = if first { self.all } else { self.background() };
        let one_more = |taken| (taken < most).then_some(taken + 1);
        self.taken.try_update(Ordering::Relaxed, Ordering::Relaxed, one_more).ok()?;
        Some(Place(self.taken.clone()))
    }

    /// Whether this unit has to be read here, or is read already with the same content for another tree. None when
    /// nobody knows yet what it reads.
    pub(super) fn claim(&self, unit: &Stale) -> Option<Claim> {
        let key = (unit.unit.clone(), unit.content.clone()?);
        let mut readings = lock(&self.readings);
        if let Some(reading) = readings.get(&key) {
            return Some(Claim::Others(reading.clone()));
        }
        let reading = Arc::new(Reading::default());
        readings.insert(key.clone(), reading.clone());
        Some(Claim::Ours(Ours { key, reading, readings: self.readings.clone() }))
    }
}

impl Reading {
    pub fn has_ended(&self) -> bool {
        self.has_ended.load(Ordering::Acquire)
    }
}

impl Turns {
    /// The tree that reads now.
    fn now(&self) -> Option<usize> {
        let first = self.waiting.iter().min_by_key(|(tree, one)| (!one.is_asked, one.due, **tree));
        first.map(|(tree, _)| *tree)
    }

    fn wait(&mut self, tree: usize, left: usize, is_asked: bool) {
        if left == 0 {
            self.waiting.remove(&tree);
            return;
        }
        let one = self.waiting.entry(tree).or_insert(Waiting { left: 0, due: self.begun, is_asked });
        // What came to it meanwhile makes it due later; what it has read does not.
        one.due += left.saturating_sub(one.left);
        (one.left, one.is_asked) = (left, is_asked);
    }
}

impl Turn {
    /// How many sources of this tree wait, and whether somebody has asked about them.
    pub(super) fn wait(&self, left: usize, is_asked: bool) {
        lock(&self.turns).wait(self.tree, left, is_asked);
    }

    pub(super) fn has_begun(&self, sources: usize) {
        lock(&self.turns).begun += sources;
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.wait(0, false);
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        lock(&self.readings).remove(&self.key);
        self.reading.has_ended.store(true, Ordering::Release);
    }
}

/// Is free again when the program has ended.
pub(super) struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The memory of this machine in bytes: what is free, and all. None where nobody says it.
#[cfg(windows)]
#[allow(unsafe_code)]
fn memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut told = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the structure lives through the call and says its size.
    let is_told = unsafe { GlobalMemoryStatusEx(&raw mut told) } != 0;
    is_told.then_some((told.ullAvailPhys.min(told.ullAvailPageFile), told.ullTotalPhys))
}

#[cfg(not(windows))]
fn memory() -> Option<(u64, u64)> {
    let told = std::fs::read_to_string("/proc/meminfo").ok()?;
    let of = |name: &str| {
        let line = told.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    Some((of("MemAvailable:")? * 1024, of("MemTotal:")? * 1024))
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Whatever this program starts from now on ends with it, also when it is killed: it stands in a job that only it
/// holds open, and what a program in a job starts is in the job from its first moment.
#[cfg(windows)]
#[allow(unsafe_code)]
fn end_with_this_program() {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        // SAFETY: the structure lives through the call and has the size that is given. The job is never closed: the
        // system does that when this program is gone.
        let is_in = unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            !job.is_null()
                && SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size,
                ) != 0
                && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
        };
        if !is_in {
            let error = std::io::Error::last_os_error();
            tracing::error!("readers would go on without this program, should it be killed: {error}");
        }
    });
}

/// The same where there are no jobs: readers, and what they start, stand in a group of processes, led by one that only
/// waits for this program to be gone and then ends all of them.
#[cfg(unix)]
static GROUP: std::sync::OnceLock<Option<(i32, UnixStream)>> = std::sync::OnceLock::new();

#[cfg(unix)]
fn end_with_this_program() {
    GROUP.get_or_init(|| {
        let group = watched();
        if let Err(error) = &group {
            tracing::error!("readers would go on without this program, should it be killed: {error}");
        }
        group.ok()
    });
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn watched() -> std::io::Result<(i32, UnixStream)> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    // The system closes this program's end when it is gone, however that comes about.
    let (gone, mut here) = UnixStream::pair()?;
    // SAFETY: the new process makes only calls that are allowed after a fork of a program with threads.
    let group = unsafe { libc::fork() };
    if group < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if group == 0 {
        // SAFETY: only this thread remains. The child uses only its end of the connection and
        // calls _exit without dropping the other handles. The byte lives through both calls.
        unsafe {
            // We never exec. Keeping even a close-on-exec pipe for git would leave the server
            // waiting for the end of its output. Free a slot for /dev/fd where it is needed.
            let fd = gone.as_raw_fd();
            libc::close(here.as_raw_fd());
            close_fds::close_open_fds(0, &[fd]);
            let mut byte = 0_u8;
            if libc::setpgid(0, 0) != 0 || libc::write(fd, (&raw const byte).cast(), 1) != 1 {
                libc::_exit(1);
            }
            while libc::read(fd, (&raw mut byte).cast(), 1) < 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {}
            libc::kill(0, libc::SIGKILL);
            libc::_exit(0);
        }
    }
    // Let readers join only when the leader has made the group.
    drop(gone);
    here.read_exact(&mut [0])?;
    Ok((group, here))
}

/// Starts a reader, tied to this program. One that nobody waits for gives way to the work of others: its priority is a
/// step below normal.
#[cfg(windows)]
pub fn start(command: &mut Command, is_asked: bool) -> std::io::Result<Child> {
    use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
    let priority = if is_asked { 0 } else { BELOW_NORMAL_PRIORITY_CLASS };
    std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW | priority);
    command.spawn()
}

#[cfg(unix)]
#[allow(unsafe_code)]
pub fn start(command: &mut Command, is_asked: bool) -> std::io::Result<Child> {
    if let Some(Some((group, _))) = GROUP.get() {
        std::os::unix::process::CommandExt::process_group(command, *group);
    }
    let child = command.spawn()?;
    if !is_asked {
        // SAFETY: it takes numbers. The child is not waited for yet, so its number is its own.
        unsafe { libc::setpriority(libc::PRIO_PROCESS, child.id(), 5) };
    }
    Ok(child)
}

/// Somebody waits for this reader now.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn raise(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{NORMAL_PRIORITY_CLASS, SetPriorityClass};
    // SAFETY: the handle is the child's and open as long as it is.
    unsafe { SetPriorityClass(child.as_raw_handle(), NORMAL_PRIORITY_CLASS) };
}

/// Linux lets only those with the right to it do this. Without it a reader ends as it began.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(super) fn raise(child: &Child) {
    // SAFETY: as when it was lowered.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, child.id(), 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Has the tree whose turn it is begin with one source, and says which it was.
    fn one(turns: &mut Turns) -> usize {
        let tree = turns.now().unwrap();
        turns.begun += 1;
        let (left, is_asked) = (turns.waiting[&tree].left, turns.waiting[&tree].is_asked);
        turns.wait(tree, left - 1, is_asked);
        tree
    }

    #[test]
    fn a_tree_waits_for_no_more_sources_than_it_has() {
        let mut turns = Turns::default();
        turns.wait(1, 100, false);
        let mut before = 0;
        // Whenever a small one is done, the next one comes.
        for small in 2.. {
            turns.wait(small, 10, false);
            while turns.waiting.contains_key(&small) && turns.now() != Some(1) {
                assert_eq!(one(&mut turns), small);
                before += 1;
            }
            if turns.waiting.contains_key(&small) {
                break;
            }
        }
        assert!((90..=100).contains(&before), "{before}");
    }

    #[test]
    fn what_comes_to_a_tree_makes_it_later_and_a_question_first() {
        let mut turns = Turns::default();
        turns.wait(1, 5, false);
        turns.wait(2, 6, false);
        assert_eq!(turns.now(), Some(1));
        turns.wait(1, 7, false);
        assert_eq!(turns.now(), Some(2));
        turns.wait(3, 50, true);
        assert_eq!(turns.now(), Some(3));
        turns.wait(3, 0, true);
        assert_eq!(turns.now(), Some(2));
    }
}
