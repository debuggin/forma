//! Who asks: the program at the other end of a connection. The system knows which one that is and when it ends, also when it
//! is killed, so no agent has to say when its session is over. What is known of a tree stays in memory for as long as
//! somebody lives who has asked about it.

use std::cell::Cell;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// A program that has asked. Its number is given once; the system gives that of a process again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Asker(u64);

/// Stands in the command that an agent runs when a session begins. The programs of that command end at once; the one that
/// goes on is the agent that started them.
const HOOK: &str = "forma_start.py";

/// Those that live, by the number of their process.
static ALIVE: Mutex<Option<HashMap<u32, Asker>>> = Mutex::new(None);

thread_local! {
    /// For whom this thread works. A question is answered by one thread, and its trees are found deep in the answer.
    static NOW: Cell<Asker> = const { Cell::new(Asker::UNSEEN) };
}

impl Asker {
    /// One whose end nobody can see: it asks through a relay, as from WSL, or on a system that doesn't tell.
    pub const UNSEEN: Self = Self(0);

    /// The one for whom this thread works.
    pub(crate) fn now() -> Self {
        NOW.get()
    }

    /// Works for this one.
    pub fn during<T>(self, does: impl FnOnce() -> T) -> T {
        /// The thread works for others afterwards, also when this breaks off.
        struct Before(Asker);
        impl Drop for Before {
            fn drop(&mut self) {
                NOW.set(self.0);
            }
        }
        let _before = Before(NOW.replace(self));
        does()
    }

    pub fn is_alive(self) -> bool {
        self == Self::UNSEEN || alive().as_ref().is_some_and(|all| all.values().any(|one| *one == self))
    }

    /// The program of a process.
    fn of(process: u32) -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let mut process = process;
        while system::command(process).is_some_and(|command| command.contains(HOOK)) {
            let Some(parent) = system::parent(process) else { break };
            process = parent;
        }
        let mut all = alive();
        let all = all.get_or_insert_default();
        if let Some(known) = all.get(&process) {
            return *known;
        }
        let new = Self(LAST.fetch_add(1, Ordering::Relaxed) + 1);
        let Some(running) = system::Running::open(process) else {
            // One that has ended already keeps nothing.
            return if system::command(process).is_some() { Self::UNSEEN } else { new };
        };
        all.insert(process, new);
        tokio::spawn(async move {
            running.ended().await;
            // Whoever comes after this sees that it is gone.
            alive().get_or_insert_default().remove(&process);
            let _ = tokio::task::spawn_blocking(move || crate::calls::let_go(new)).await;
        });
        new
    }
}

fn alive() -> MutexGuard<'static, Option<HashMap<u32, Asker>>> {
    ALIVE.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// A connection by its two ends: that of the one who asks, and ours.
#[derive(Debug)]
pub struct Connection {
    pub peer: SocketAddr,
    pub here: SocketAddr,
    asker: OnceLock<Asker>,
}

impl Connection {
    pub fn new(peer: SocketAddr, here: SocketAddr) -> Self {
        Self { peer, here, asker: OnceLock::new() }
    }

    /// Who asks over it. To be called in the runtime, while the other end waits for an answer; it asks the system once.
    pub fn asker(&self) -> Asker {
        *self.asker.get_or_init(|| {
            let process = self.peer.ip().to_canonical().is_loopback();
            let process = process.then(|| system::process(self.peer.port(), self.here.port())).flatten();
            process.map_or(Asker::UNSEEN, Asker::of)
        })
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use tokio::sync::oneshot::{Receiver, Sender, channel};
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, PROCESSINFOCLASS, ProcessBasicInformation, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, UNICODE_STRING};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::System::Threading::{
        INFINITE, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_BASIC_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, RegisterWaitForSingleObject, UnregisterWait,
        WT_EXECUTEONLYONCE,
    };

    /// The process with the end of a connection on this machine that has this port, and the other end that.
    pub fn process(port: u16, other: u16) -> Option<u32> {
        // They stand there as they go over the net.
        let is_it = |local: u32, remote: u32| (local as u16, remote as u16) == (port.to_be(), other.to_be());
        let four = rows(AF_INET, |row: &MIB_TCPROW_OWNER_PID| {
            is_it(row.dwLocalPort, row.dwRemotePort).then_some(row.dwOwningPid)
        });
        four.or_else(|| {
            rows(AF_INET6, |row: &MIB_TCP6ROW_OWNER_PID| {
                is_it(row.dwLocalPort, row.dwRemotePort).then_some(row.dwOwningPid)
            })
        })
    }

    /// Looks through the connections of the machine. `Row` is what the table of this family has.
    fn rows<Row>(family: u16, find: impl Fn(&Row) -> Option<u32>) -> Option<u32> {
        let mut size = 0_u32;
        let mut table: Vec<u32> = Vec::new();
        loop {
            // SAFETY: the table has room for as many bytes as are said.
            let told = unsafe {
                let kind = TCP_TABLE_OWNER_PID_CONNECTIONS;
                GetExtendedTcpTable(table.as_mut_ptr().cast(), &raw mut size, 0, family.into(), kind, 0)
            };
            match told {
                0 if !table.is_empty() => break,
                0 | ERROR_INSUFFICIENT_BUFFER => table.resize((size as usize).div_ceil(4).max(1), 0),
                _ => return None,
            }
            size = (table.len() * 4) as u32;
        }
        let room = (table.len() - 1) * 4 / size_of::<Row>();
        // SAFETY: behind their number stand that many rows, which are made of whole numbers and bytes alone.
        let rows = unsafe {
            std::slice::from_raw_parts(table.as_ptr().add(1).cast::<Row>(), room.min(table[0] as usize))
        };
        rows.iter().find_map(find)
    }

    fn open(process: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
        // SAFETY: it takes numbers, and the handle is nobody else's.
        unsafe {
            let handle = OpenProcess(rights, 0, process);
            (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
        }
    }

    fn ask(process: u32, what: PROCESSINFOCLASS, told: &mut [u64]) -> Option<()> {
        let process = open(process, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let (into, size) = (told.as_mut_ptr().cast(), size_of_val(told) as u32);
        // SAFETY: there is room for as many bytes as are said.
        let status = unsafe {
            NtQueryInformationProcess(process.as_raw_handle(), what, into, size, std::ptr::null_mut())
        };
        (status >= 0).then_some(())
    }

    pub fn parent(process: u32) -> Option<u32> {
        let mut told = [0_u64; size_of::<PROCESS_BASIC_INFORMATION>().div_ceil(8)];
        ask(process, ProcessBasicInformation, &mut told)?;
        // SAFETY: the system has written this structure there.
        let told = unsafe { told.as_ptr().cast::<PROCESS_BASIC_INFORMATION>().read() };
        Some(told.InheritedFromUniqueProcessId as u32)
    }

    pub fn command(process: u32) -> Option<String> {
        // A command of Windows has at most 32,767 signs of two bytes.
        let mut told = vec![0_u64; (size_of::<UNICODE_STRING>() + (2 << 15)).div_ceil(8)];
        ask(process, ProcessCommandLineInformation, &mut told)?;
        // SAFETY: the system has written the structure there, and behind it the text it points to.
        let text = unsafe {
            let head = told.as_ptr().cast::<UNICODE_STRING>().read();
            if head.Buffer.is_null() {
                return Some(String::new());
            }
            std::slice::from_raw_parts(head.Buffer, usize::from(head.Length) / 2)
        };
        Some(String::from_utf16_lossy(text))
    }

    /// A process that is watched. While its handle is open no other process gets its number.
    pub struct Running {
        process: OwnedHandle,
        told: Receiver<()>,
        /// The handle of the wait, as a number so that another thread may have it.
        wait: usize,
    }

    /// Called once, by a thread of the system, when the process has ended.
    unsafe extern "system" fn tell(whom: *mut core::ffi::c_void, _: bool) {
        // SAFETY: it was made for this one call.
        let whom = unsafe { Box::from_raw(whom.cast::<Sender<()>>()) };
        let _ = whom.send(());
    }

    impl Running {
        pub fn open(process: u32) -> Option<Self> {
            let process = open(process, PROCESS_SYNCHRONIZE)?;
            let (whom, told) = channel::<()>();
            let whom = Box::into_raw(Box::new(whom));
            let mut wait: HANDLE = std::ptr::null_mut();
            // SAFETY: the process stays open until the wait is over, and `whom` lives until it is told.
            let is_waited_for = unsafe {
                let handle = process.as_raw_handle();
                RegisterWaitForSingleObject(
                    &raw mut wait,
                    handle,
                    Some(tell),
                    whom.cast(),
                    INFINITE,
                    WT_EXECUTEONLYONCE,
                )
            } != 0;
            if !is_waited_for {
                tracing::error!("a program is not seen to end: {}", std::io::Error::last_os_error());
                // SAFETY: nobody else has it.
                drop(unsafe { Box::from_raw(whom) });
                return None;
            }
            Some(Self { process, told, wait: wait as usize })
        }

        pub async fn ended(self) {
            let _ = self.told.await;
            // SAFETY: it is the wait from above, and is given up once.
            unsafe { UnregisterWait(self.wait as HANDLE) };
            drop(self.process);
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod system {
    use std::fs::{read, read_dir, read_link, read_to_string};
    use std::os::fd::{FromRawFd, OwnedFd};
    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    /// The process with the end of a connection on this machine that has this port, and the other end that.
    pub fn process(port: u16, other: u16) -> Option<u32> {
        let port_of = |end: &str| u16::from_str_radix(end.rsplit_once(':')?.1, 16).ok();
        let inode = ["/proc/net/tcp", "/proc/net/tcp6"].iter().find_map(|table| {
            read_to_string(table).ok()?.lines().skip(1).find_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let ends = (port_of(fields.get(1)?)?, port_of(fields.get(2)?)?);
                (ends == (port, other)).then(|| fields.get(9).map(ToString::to_string))?
            })
        })?;
        let socket = format!("socket:[{inode}]");
        read_dir("/proc").ok()?.flatten().find_map(|process| {
            let number: u32 = process.file_name().to_str()?.parse().ok()?;
            // Those of others don't tell.
            let mut open = read_dir(process.path().join("fd")).ok()?.flatten();
            open.any(|one| read_link(one.path()).is_ok_and(|to| to.as_os_str() == &*socket)).then_some(number)
        })
    }

    pub fn parent(process: u32) -> Option<u32> {
        // The name in brackets can have any sign.
        let told = read_to_string(format!("/proc/{process}/stat")).ok()?;
        told.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn command(process: u32) -> Option<String> {
        let words = read(format!("/proc/{process}/cmdline")).ok()?;
        Some(String::from_utf8_lossy(&words).replace('\0', " "))
    }

    /// A process that is watched.
    pub struct Running(AsyncFd<OwnedFd>);

    impl Running {
        pub fn open(process: u32) -> Option<Self> {
            // SAFETY: it takes numbers, and the file it opens is nobody else's.
            let file = unsafe {
                let file = libc::syscall(libc::SYS_pidfd_open, process as libc::pid_t, 0);
                if file < 0 {
                    return None;
                }
                OwnedFd::from_raw_fd(file as i32)
            };
            // SAFETY: the file is open and stays the same for as long as this has it.
            unsafe { AsyncFd::register_with_interest(file, Interest::READABLE) }.ok().map(Self)
        }

        /// The file can be read once the process has ended.
        pub async fn ended(self) {
            let _ = self.0.readable().await;
        }
    }
}

/// Here nobody is seen, so what was asked about stays until its folder is gone.
#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    pub fn process(_port: u16, _other: u16) -> Option<u32> {
        None
    }

    pub fn parent(_process: u32) -> Option<u32> {
        None
    }

    pub fn command(_process: u32) -> Option<String> {
        None
    }

    pub struct Running;

    impl Running {
        pub fn open(_process: u32) -> Option<Self> {
            None
        }

        pub async fn ended(self) {}
    }
}
