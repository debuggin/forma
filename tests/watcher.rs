//! A process of its own so that this is the first tree to start the watcher.

#[cfg(unix)]
#[test]
fn the_watcher_does_not_hold_another_programs_output_open() {
    use forma::facts::Places;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    // As when another thread has made the pipes for git but not yet started it.
    let (mut from, to) = UnixStream::pair().unwrap();
    let _places = Places::new(1);
    drop(to);
    from.set_nonblocking(true).unwrap();
    assert_eq!(from.read(&mut [0]).unwrap(), 0);
}
