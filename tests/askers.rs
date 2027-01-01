//! A program that asks is found at the other end of its connection, and is seen to end also when it is killed. This program
//! is its own agent, and its own hook.

use forma::askers::{Asker, Connection};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn main() {
    let words: Vec<String> = std::env::args().collect();
    match words.get(1).map(String::as_str) {
        // The command an agent runs when a session begins ends as soon as it is answered.
        Some("hook") => return ask(&words[2]),
        Some("agent") => {
            let own = std::env::current_exe().unwrap();
            let mut hook = Command::new(own).args(["hook", &words[2], "forma_start.py"]).spawn().unwrap();
            hook.wait().unwrap();
            ask(&words[2]);
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        _ => {}
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _inside = runtime.enter();
    whoever_asks_is_known_until_it_ends();
    println!("test result: ok. 1 passed; 0 failed; 0 ignored");
}

/// Asks, and waits for the answer.
fn ask(port: &str) {
    let mut line = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    line.write_all(b"?").unwrap();
    line.read_exact(&mut [0]).unwrap();
}

/// An agent that is ended with the test.
struct Agent(Child);

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn whoever_asks_is_known_until_it_ends() {
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = door.local_addr().unwrap().port().to_string();
    let start =
        || Agent(Command::new(std::env::current_exe().unwrap()).args(["agent", &port]).spawn().unwrap());
    let next = || {
        let (mut line, peer) = door.accept().unwrap();
        line.read_exact(&mut [0]).unwrap();
        let asker = Connection::new(peer, line.local_addr().unwrap()).asker();
        line.write_all(b"!").unwrap();
        asker
    };
    let one = start();
    let (hook, own) = (next(), next());
    assert_eq!(hook, own, "the hook asks for the agent that has started it");
    if cfg!(not(any(windows, target_os = "linux"))) {
        assert_eq!(own, Asker::UNSEEN);
        return;
    }
    assert_ne!(own, Asker::UNSEEN);
    let two = start();
    let other = (next(), next()).1;
    assert_ne!(own, other);
    assert!(own.is_alive() && other.is_alive());
    drop(one);
    let end = Instant::now() + Duration::from_secs(20);
    while own.is_alive() {
        assert!(Instant::now() < end, "nobody has seen it end");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(other.is_alive() && Asker::UNSEEN.is_alive());
    drop(two);
}
