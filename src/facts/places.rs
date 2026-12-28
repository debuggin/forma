//! What the readers of all trees of a server share: how many of them run at once, which content is being read already,
//! and that they end with the server.

use super::files::Stale;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// A reader that has just begun takes about as much more memory, in bytes.
const STILL_GROWS: u64 = 400 << 20;

/// How many programs may read at once. All trees of a server share it: many agents ask in as many trees, and each reader
/// takes a processor and up to 1.5 GB.
#[derive(Clone)]
pub struct Places {
    all: usize,
    taken: Arc<AtomicUsize>,
    readings: Arc<Mutex<Readings>>,
}

/// What is being read or waits for it, by the unit and the content of all that it reads.
type Readings = HashMap<(String, String), Arc<Reading>>;

/// What came of one unit: the lines of its reader, or why there are none.
pub(super) type Told = Result<Vec<u8>, String>;

/// One unit in one content, for every tree that has it.
#[derive(Default)]
pub(super) struct Reading {
    told: OnceLock<Told>,
    /// An answer waits for it, be it in another tree.
    urgent: AtomicBool,
}

/// Who reads a unit whose content another tree may want as well.
pub(super) enum Claim {
    Ours(Ours),
    Others(Arc<Reading>),
}

/// A reading that this tree does for all. It is told in any case, also when nothing comes of it.
pub(super) struct Ours {
    key: (String, String),
    reading: Arc<Reading>,
    readings: Arc<Mutex<Readings>>,
}

impl Places {
    pub fn new(all: usize) -> Self {
        end_with_this_program();
        Self { all: all.max(1), taken: Arc::default(), readings: Arc::default() }
    }

    /// The same places for another project. What is being read stays apart, for two of them can call a unit the same.
    pub(super) fn apart(&self) -> Self {
        Self { readings: Arc::default(), ..self.clone() }
    }

    pub(super) fn all(&self) -> usize {
        self.all
    }

    /// A place, if one is free. What nobody waits for leaves a quarter of them to the others. While memory is short one
    /// program reads at a time.
    pub(super) fn take(&self, first: bool) -> Option<Place> {
        let taken = self.taken.load(Ordering::Relaxed) as u64;
        if taken > 0 && memory().is_some_and(|(free, all)| free < all / 8 + taken * STILL_GROWS) {
            return None;
        }
        let most = if first { self.all } else { self.all - self.all / 4 };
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
            reading.urgent.fetch_or(unit.first, Ordering::Relaxed);
            return Some(Claim::Others(reading.clone()));
        }
        let reading = Arc::new(Reading::default());
        readings.insert(key.clone(), reading.clone());
        Some(Claim::Ours(Ours { key, reading, readings: self.readings.clone() }))
    }
}

impl Reading {
    pub fn told(&self) -> Option<&Told> {
        self.told.get()
    }
}

impl Ours {
    pub fn is_urgent(&self) -> bool {
        self.reading.urgent.load(Ordering::Relaxed)
    }

    /// Gives what came of it to all who wait. Whoever comes later reads for itself.
    pub fn tell(&self, told: impl FnOnce() -> Told) {
        let mut readings = lock(&self.readings);
        readings.remove(&self.key);
        // With nobody else holding it there is nobody to tell.
        if Arc::strong_count(&self.reading) > 1 {
            let _ = self.reading.told.set(told());
        }
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        let mut readings = lock(&self.readings);
        if readings.get(&self.key).is_some_and(|one| Arc::ptr_eq(one, &self.reading)) {
            readings.remove(&self.key);
        }
        let _ = self.reading.told.set(Err("its reading was given up".to_string()));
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
    is_told.then_some((told.ullAvailPhys, told.ullTotalPhys))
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

fn lock(readings: &Mutex<Readings>) -> MutexGuard<'_, Readings> {
    readings.lock().unwrap_or_else(|broken| broken.into_inner())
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
static GROUP: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();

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
fn watched() -> std::io::Result<i32> {
    use std::os::fd::{AsRawFd, IntoRawFd};
    // The system closes this program's end when it is gone, however that comes about.
    let (gone, here) = std::io::pipe()?;
    // SAFETY: the new process makes only calls that are allowed after a fork of a program with threads.
    let group = unsafe { libc::fork() };
    if group < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if group == 0 {
        // SAFETY: as above; the byte lives through the call.
        unsafe {
            libc::close(here.as_raw_fd());
            if libc::setpgid(0, 0) != 0 {
                libc::_exit(1);
            }
            let mut byte = 0_u8;
            while libc::read(gone.as_raw_fd(), (&raw mut byte).cast(), 1) < 0
                && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {}
            libc::kill(0, libc::SIGKILL);
            libc::_exit(0);
        }
    }
    // SAFETY: a plain call. Both sides do it, so that the group is there for whoever comes first.
    unsafe { libc::setpgid(group, group) };
    let _ = here.into_raw_fd();
    Ok(group)
}

/// Ties a program to this one, where that is done for each of them.
pub(super) fn tie(command: &mut Command) {
    #[cfg(unix)]
    if let Some(Some(group)) = GROUP.get() {
        std::os::unix::process::CommandExt::process_group(command, *group);
    }
    #[cfg(windows)]
    let _ = command;
}
