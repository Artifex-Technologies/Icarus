//! One Icarus window at a time. Two windows each wanted the one adapter (a Bluetooth OBD adapter takes one connection), and
//! two of the same made it unclear which to use; a second `icarus-app [ARGS]` now hands its arguments to the open one (over a
//! socket in the runtime folder, a named pipe on Windows) and ends, and the open one turns to the page asked for and comes to the front.
//!
//! The open one answers with a line: it took them, and whether it is read-only now. A start that asks for a read-only
//! session (ICA-192) waits for that answer, and when the open window does not say it is read-only (an Icarus from before
//! the answer says nothing) it says so and ends with an error, never quietly leaving a window that can still change a
//! vehicle. A start that asks for a guest session (ICA-172, `--guest`) must hear that the open window is a guest's now
//! the same way: one that is only read-only would still keep the vehicle's folder, history and reports.

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use way::Conn;

/// How long either end waits for the other.
const PATIENCE: Duration = Duration::from_secs(2);

/// The way between two starts: a socket in the runtime folder, which only this user may enter.
#[cfg(unix)]
mod way {
    use super::PATIENCE;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    pub type Conn = UnixStream;

    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("icarus-app.sock"))
    }

    pub fn connect() -> Option<Conn> {
        UnixStream::connect(path()?).ok()
    }

    /// Neither end waits longer than `PATIENCE` for the other.
    pub fn patient(conn: &Conn) {
        let _ = conn.set_read_timeout(Some(PATIENCE));
        let _ = conn.set_write_timeout(Some(PATIENCE));
    }

    /// The open window's answer (what came of it, when it did not come in time).
    pub fn answer(conn: Conn) -> String {
        let mut line = String::new();
        let _ = BufReader::new(conn).read_line(&mut line);
        line
    }

    pub fn answered(_: &Conn) {}

    /// Every later start's connection goes to `each`. A socket left by an Icarus that crashed is taken over (nothing
    /// answered on it).
    pub fn listen(each: impl Fn(Conn) + Send + Sync + 'static) {
        let Some(path) = path() else { return };
        let _ = std::fs::remove_file(&path);
        let Ok(listener) = UnixListener::bind(&path) else {
            return;
        };
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                each(conn);
            }
        });
    }

    #[cfg(test)]
    pub fn pair() -> (Conn, Conn) {
        Conn::pair().unwrap()
    }
}

/// The way between two starts on Windows (ICA-164): a named pipe of this sign-in's. Windows lets only this user (and the
/// computer's administrators) write to it, and it takes nothing from another computer.
#[cfg(windows)]
mod way {
    use super::PATIENCE;
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead, BufReader};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

    pub type Conn = File;

    /// Pipes are the whole computer's: the sign-in's number keeps two people's windows apart.
    fn name() -> Option<String> {
        let mut session = 0u32;
        // SAFETY: this process's own number, and a place for the answer
        let ok = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
        (ok != 0).then(|| format!(r"\\.\pipe\icarus-app-{session}"))
    }

    pub fn connect() -> Option<Conn> {
        connect_to(&name()?)
    }

    fn connect_to(name: &str) -> Option<Conn> {
        let by = Instant::now() + PATIENCE;
        loop {
            // whoever has the pipe may learn who asks, and not act as them
            let got = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(name);
            match got {
                Ok(f) => return Some(f),
                // another start is being served at this moment
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && Instant::now() < by =>
                {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(_) => return None,
            }
        }
    }

    /// A pipe has no time limit of its own: each connection is served on its own thread, and `answer` stops waiting.
    pub fn patient(_: &Conn) {}

    /// The open window's answer, nothing when it did not come in time.
    pub fn answer(conn: Conn) -> String {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(conn).read_line(&mut line);
            let _ = tx.send(line);
        });
        rx.recv_timeout(PATIENCE).unwrap_or_default()
    }

    /// Waits until the other end has read the answer (or is gone): what is not read yet may be lost with the pipe.
    pub fn answered(conn: &Conn) {
        let _ = conn.sync_all();
    }

    /// One end of the pipe `name`, waiting for the other; the first must be the only one of that name.
    fn instance(name: &str, first: bool) -> Option<Conn> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let open = PIPE_ACCESS_DUPLEX
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        // SAFETY: a name ending in zero, plain numbers, and Windows' own access rules (no attributes given)
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                open,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        // SAFETY: a handle just made, owned by nothing else
        (h != INVALID_HANDLE_VALUE).then(|| unsafe { File::from_raw_handle(h) })
    }

    /// Waits for a start to connect to `end`.
    fn taken(end: &Conn) -> bool {
        // SAFETY: an open pipe's handle, waited on without an overlapped call
        let ok = unsafe { ConnectNamedPipe(end.as_raw_handle(), std::ptr::null_mut()) };
        // one that connected before the wait began is there too
        ok != 0
            || std::io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32)
    }

    /// Every later start's connection goes to `each`, on a thread of its own.
    pub fn listen(each: impl Fn(Conn) + Send + Sync + 'static) {
        if let Some(name) = name() {
            listen_on(name, each);
        }
    }

    fn listen_on(name: String, each: impl Fn(Conn) + Send + Sync + 'static) {
        let Some(mut end) = instance(&name, true) else {
            return;
        };
        let each = Arc::new(each);
        std::thread::spawn(move || loop {
            let there = taken(&end);
            // the next end is made before this one is served, so there is always one to find
            let Some(next) = instance(&name, false) else {
                return;
            };
            let conn = std::mem::replace(&mut end, next);
            if there {
                let each = each.clone();
                std::thread::spawn(move || each(conn));
            }
        });
    }

    #[cfg(test)]
    fn test_name() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        format!(
            r"\\.\pipe\icarus-app-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[cfg(test)]
    pub fn pair() -> (Conn, Conn) {
        let name = test_name();
        let window = instance(&name, true).unwrap();
        let start = connect_to(&name).unwrap();
        assert!(taken(&window));
        (start, window)
    }

    /// The whole way over a real pipe: several starts at once are each heard and answered, a second window cannot take
    /// the name, and a name nobody has is no window.
    #[cfg(test)]
    #[test]
    fn starts_at_once_are_each_answered() {
        let name = test_name();
        assert!(connect_to(&name).is_none());
        listen_on(name.clone(), |c| super::serve(&c, &|a| a[0] == "ro"));
        assert!(instance(&name, true).is_none(), "the name is taken");
        let starts: Vec<_> = (0..8)
            .map(|n| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let word = if n % 2 == 0 { "ro" } else { "rw" };
                    let c = connect_to(&name).expect("a window is there");
                    (n, super::hand_over_on(c, &[word.to_string()], true))
                })
            })
            .collect();
        for s in starts {
            let (n, got) = s.join().unwrap();
            let want = if n % 2 == 0 {
                super::Handed::Taken
            } else {
                super::Handed::NotReadOnly
            };
            assert_eq!(got, want, "start {n}");
        }
    }
}

/// The arguments as one line (unit separators between them; control characters left out).
pub fn encode(args: &[String]) -> String {
    let clean: Vec<String> = args
        .iter()
        .map(|a| a.chars().filter(|c| !c.is_control()).take(300).collect())
        .collect();
    format!("{}\n", clean.join("\u{1f}"))
}

pub fn decode(line: &str) -> Vec<String> {
    line.trim_end_matches('\n')
        .split('\u{1f}')
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .collect()
}

/// The open Icarus's answers: it took the arguments, and it is read-only now too.
const TAKEN: &str = "taken";
const TAKEN_READ_ONLY: &str = "taken read-only";
/// Read-only, and a guest session for the rest of its run (ICA-172).
const TAKEN_GUEST: &str = "taken read-only guest";

/// How handing a start's arguments over went.
#[derive(Debug, PartialEq, Eq)]
pub enum Handed {
    /// No Icarus is open (or it could not be reached): this one opens the window.
    NoWindow,
    /// The open one took them (and said it is read-only now, when that was asked).
    Taken,
    /// A read-only session was asked for, and the open one took the arguments without saying it is read-only: it may still
    /// change a vehicle. Or a guest session was asked for (`--guest` on the line), and it did not say it is a guest's: it
    /// may still keep the vehicle's files.
    NotReadOnly,
}

/// Hands `args` to the Icarus already open; with `read_only` (the start asks for the session floor), the open one must say
/// it holds it.
pub fn hand_over(args: &[String], read_only: bool) -> Handed {
    match way::connect() {
        Some(s) => hand_over_on(s, args, read_only),
        None => Handed::NoWindow,
    }
}

/// `hand_over` on a connection to the open Icarus.
fn hand_over_on(mut s: Conn, args: &[String], read_only: bool) -> Handed {
    way::patient(&s);
    if s.write_all(encode(args).as_bytes()).is_err() {
        return Handed::NoWindow;
    }
    if !read_only {
        return Handed::Taken;
    }
    let answer = way::answer(s);
    let answer = answer.trim_end();
    // a guest session asked for (ICA-172): only a window that says it is one will do; read-only alone: either answer
    let guest = icarus_obd::guest::asked(args);
    if answer == TAKEN_GUEST || (!guest && answer == TAKEN_READ_ONLY) {
        Handed::Taken
    } else {
        Handed::NotReadOnly
    }
}

/// This is the open Icarus: each later start's arguments go to `on_args` (on a thread of its own), which says whether this
/// window is read-only now, and the start is answered so.
pub fn listen(on_args: impl Fn(Vec<String>) -> bool + Send + Sync + 'static) {
    way::listen(move |conn| serve(&conn, &on_args));
}

/// One later start: its line to `on_args`, and the answer back.
fn serve(conn: &Conn, on_args: &dyn Fn(Vec<String>) -> bool) {
    way::patient(conn);
    let mut line = String::new();
    if BufReader::new(conn).read_line(&mut line).is_ok() {
        // (a guest session for the run is held on this thread by `on_args`, when the line asked for one)
        let answer = match on_args(decode(&line)) {
            true if icarus_obd::guest::held() => TAKEN_GUEST,
            true => TAKEN_READ_ONLY,
            false => TAKEN,
        };
        // a start that does not wait for the answer has gone already: nothing to tell
        let mut w = conn;
        let _ = w.write_all(format!("{answer}\n").as_bytes());
        way::answered(conn);
    }
}

/// Brings the window to the front: the window asks itself, and on Hyprland (which may not let a window raise itself) the
/// compositor is asked too.
pub fn raise(ctx: &eframe::egui::Context) {
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Focus);
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        std::thread::spawn(|| {
            // Hyprland's Lua dispatchers (0.57 and later), then the older word form
            for d in [
                "hl.dsp.focus({ window = \"class:icarus\" })",
                "focuswindow class:icarus",
            ] {
                let ok = std::process::Command::new("hyprctl")
                    .args(["dispatch", d])
                    .output()
                    .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "ok");
                if ok {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// The open window, on one end of a socket pair: `serve` with its answer (whether it is read-only now); what it was
    /// handed comes back from the thread.
    fn window(read_only: bool) -> (Conn, std::thread::JoinHandle<Vec<String>>) {
        let (start, window) = way::pair();
        let t = std::thread::spawn(move || {
            let got = std::sync::Mutex::new(Vec::new());
            serve(&window, &|a| {
                *got.lock().unwrap() = a;
                read_only
            });
            got.into_inner().unwrap()
        });
        (start, t)
    }

    /// ICA-192: a start that asks for read-only hears from the open window that it holds the floor; a window that took
    /// the line without saying so (one not read-only, or an Icarus from before the answer, which reads the line and says
    /// nothing) is said to be one that may still change a vehicle. A start that does not ask waits for nothing.
    #[test]
    fn a_window_open_must_say_it_is_read_only() {
        let asked = line(&["--read-only", "--page", "live"]);
        let (s, w) = window(true);
        assert_eq!(hand_over_on(s, &asked, true), Handed::Taken);
        assert_eq!(w.join().unwrap(), asked, "the window had the line");
        let (s, w) = window(false);
        assert_eq!(hand_over_on(s, &asked, true), Handed::NotReadOnly);
        w.join().unwrap();
        // an older Icarus: the line read, no answer
        let (s, old) = way::pair();
        let t = std::thread::spawn(move || {
            let mut l = String::new();
            let _ = BufReader::new(&old).read_line(&mut l);
            l
        });
        assert_eq!(hand_over_on(s, &asked, true), Handed::NotReadOnly);
        assert!(t.join().unwrap().starts_with("--read-only"));
        // read-only not asked: taken once written
        let (s, w) = window(false);
        assert_eq!(
            hand_over_on(s, &line(&["--page", "live"]), false),
            Handed::Taken
        );
        w.join().unwrap();
    }

    /// The open window as `App::new` answers a later start: read-only when the line asks for it or for a guest session,
    /// a guest for the rest of its run when the line has `--guest` (`guest::hold` on the serving thread, as `take_guest`
    /// does); `knows_guest` false stands in for an Icarus from before guest mode, which only holds the floor.
    fn window_taking(knows_guest: bool) -> (Conn, std::thread::JoinHandle<()>) {
        let (start, window) = way::pair();
        let t = std::thread::spawn(move || {
            serve(&window, &|a| {
                if knows_guest && icarus_obd::guest::asked(&a) {
                    icarus_obd::guest::hold();
                }
                a.iter()
                    .any(|x| x == icarus_obd::lock::SESSION_FLAG || x == icarus_obd::guest::FLAG)
            });
        });
        (start, t)
    }

    /// ICA-172: a start that asks for a guest session hears from the open window that it is a guest's now; a window
    /// that only says it is read-only (an Icarus from before guest mode) would still keep the vehicle's files, so the
    /// start says so and ends. A start asking only for read-only takes a guest window's answer too.
    #[test]
    fn a_window_open_must_say_it_is_a_guests() {
        let asked = line(&["--guest", "--connect", "--read-only"]);
        let (s, w) = window_taking(true);
        assert_eq!(hand_over_on(s, &asked, true), Handed::Taken);
        w.join().unwrap();
        let (s, w) = window_taking(false);
        assert_eq!(hand_over_on(s, &asked, true), Handed::NotReadOnly);
        w.join().unwrap();
        // a window that is a guest's already, asked only for read-only by a later start
        let (start, window) = way::pair();
        let t = std::thread::spawn(move || {
            icarus_obd::guest::hold();
            serve(&window, &|_| true);
        });
        assert_eq!(
            hand_over_on(start, &line(&["--read-only"]), true),
            Handed::Taken
        );
        t.join().unwrap();
        assert!(!icarus_obd::guest::on(), "each thread's own in tests");
    }

    #[test]
    fn arguments_go_over_as_one_line() {
        let a: Vec<String> = ["--page", "live", "--mark", "pulled\nover"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let line = super::encode(&a);
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(
            super::decode(&line),
            ["--page", "live", "--mark", "pulledover"]
        );
        assert!(super::decode(&super::encode(&[])).is_empty());
    }
}
