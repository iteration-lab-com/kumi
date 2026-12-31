//! The system asking the process to stop: `SIGTERM`, `SIGINT` and `SIGHUP`.
//!
//! On Unix a signal writes one byte into a socket pair, and whoever owns the other end reads
//! it: the server's accept loop among everything else it waits for, so that waiting for a
//! signal costs an idle server no thread of its own. Elsewhere a thread waits (`ctrlc`).

/// The reading end: readable once the process was asked to stop. Dropped, the signals no
/// longer reach it; they then do nothing, and do not kill a process that is still draining.
#[cfg(unix)]
pub struct Stop {
    pub sock: mio::net::UnixStream,
    ids: Vec<signal_hook::SigId>,
}

#[cfg(unix)]
impl Stop {
    pub fn new() -> std::io::Result<Stop> {
        let (sock, ids) = pair()?;
        sock.set_nonblocking(true)?;
        Ok(Stop { sock: mio::net::UnixStream::from_std(sock), ids })
    }
}

#[cfg(unix)]
impl Drop for Stop {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

/// A socket each of the three signals writes to, and what takes the signals away from it.
#[cfg(unix)]
fn pair() -> std::io::Result<(std::os::unix::net::UnixStream, Vec<signal_hook::SigId>)> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let (read, write) = std::os::unix::net::UnixStream::pair()?;
    let mut ids = Vec::with_capacity(3);
    for signal in [SIGTERM, SIGINT, SIGHUP] {
        ids.push(signal_hook::low_level::pipe::register(signal, write.try_clone()?)?);
    }
    Ok((read, ids))
}

/// Call `hook` every time the process is asked to stop, on a thread that waits for it.
#[cfg(unix)]
pub fn on_stop(hook: impl Fn() + Send + 'static) -> std::io::Result<()> {
    let (mut sock, _ids) = pair()?;
    std::thread::Builder::new().name("kumi-signals".into()).stack_size(64 * 1024).spawn(move || {
        let mut byte = [0u8; 1];
        while std::io::Read::read_exact(&mut sock, &mut byte).is_ok() {
            hook();
        }
    })?;
    Ok(())
}

/// Call `hook` every time the process is asked to stop. A later call takes the place of an
/// earlier one: the system lets a process name one handler.
#[cfg(not(unix))]
pub fn on_stop(hook: impl Fn() + Send + 'static) -> std::io::Result<()> {
    type Hook = Box<dyn Fn() + Send>;
    static HOOK: std::sync::Mutex<Option<Hook>> = std::sync::Mutex::new(None);
    static SET: std::sync::Once = std::sync::Once::new();
    if let Ok(mut now) = HOOK.lock() {
        *now = Some(Box::new(hook));
    }
    let mut said = Ok(());
    SET.call_once(|| {
        said = ctrlc::set_handler(|| {
            if let Ok(hook) = HOOK.lock()
                && let Some(hook) = hook.as_ref()
            {
                hook();
            }
        })
        .map_err(std::io::Error::other);
    });
    said
}
