//! Keeps a TCP connection to JS8Call's API (normally 127.0.0.1:2442) open in
//! a background thread, reconnecting when JS8Call is closed or restarted.
//!
//! It only ever sends the information requests in [`api::SAFE_REQUESTS`].

use crate::api;
use crate::model::{Model, now_ms};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const RECONNECT: Duration = Duration::from_secs(10);
/// Ask JS8Call for its station lists this often, so stations decoded while
/// nothing new arrives still show up.
const POLL: Duration = Duration::from_secs(30);
/// JS8Call only answers the first of several requests that arrive together,
/// so they are sent one at a time with this gap.
const GAP: Duration = Duration::from_millis(300);

pub struct Client {
    stop: Arc<AtomicBool>,
    refresh: Arc<AtomicBool>,
}

pub type OnChange = Arc<dyn Fn() + Send + Sync>;

impl Client {
    /// Start the background connection. `on_change` is called after each
    /// update (the map uses it to redraw). `dump` saves every line JS8Call
    /// sends, for checking message formats.
    pub fn start(host: String, port: u16, model: Arc<Mutex<Model>>, on_change: OnChange, dump: Option<std::path::PathBuf>) -> Client {
        let stop = Arc::new(AtomicBool::new(false));
        let refresh = Arc::new(AtomicBool::new(false));
        let (stop2, refresh2) = (stop.clone(), refresh.clone());
        thread::Builder::new()
            .name("js8call".into())
            .spawn(move || run(&host, port, &model, &on_change, dump.as_deref(), &stop2, &refresh2))
            .expect("start JS8Call thread");
        Client { stop, refresh }
    }

    /// Ask JS8Call for fresh station lists now.
    pub fn refresh(&self) {
        self.refresh.store(true, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn send(stream: &mut TcpStream, kind: &str) -> std::io::Result<()> {
    match api::request_line(kind) {
        Some(line) => stream.write_all(line.as_bytes()),
        None => Ok(()),
    }
}

fn set_status(model: &Arc<Mutex<Model>>, on_change: &OnChange, up: bool, msg: &str) {
    model.lock().unwrap().set_connected(up, msg);
    on_change();
}

fn run(host: &str, port: u16, model: &Arc<Mutex<Model>>, on_change: &OnChange, dump: Option<&std::path::Path>, stop: &AtomicBool, refresh: &AtomicBool) {
    let mut dump_file = dump.and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
    let mut last_purge = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let addr = (host, port).to_socket_addrs().ok().and_then(|mut a| a.next());
        let stream = addr.and_then(|a| TcpStream::connect_timeout(&a, Duration::from_secs(5)).ok());
        // Stopped while connecting (the address was changed in Settings):
        // don't overwrite the new connection's status.
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Some(mut stream) = stream else {
            set_status(model, on_change, false, &format!("Not connected — JS8Call on {host}:{port} not answering, retrying (address: Settings > Connection and User)"));
            sleep_unless_stopped(RECONNECT, stop);
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let _ = stream.set_nodelay(true);
        set_status(model, on_change, true, &format!("Connected to JS8Call ({host}:{port})"));
        let mut queue: VecDeque<&str> = api::SAFE_REQUESTS.iter().copied().collect();
        let mut last_send = Instant::now() - GAP;
        let mut reader = BufReader::new(stream.try_clone().expect("clone socket"));
        let mut last_poll = Instant::now();
        // Bytes of a line still being received; kept across read timeouts.
        let mut buf: Vec<u8> = Vec::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break, // JS8Call closed the connection
                Ok(_) if buf.ends_with(b"\n") => {
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    buf.clear();
                    if let Some(f) = dump_file.as_mut() {
                        let _ = writeln!(f, "{} {}", now_ms(), line.trim_end());
                    }
                    if let Some(ev) = api::parse_line(&line) {
                        let closed = ev == api::Event::Close;
                        model.lock().unwrap().apply(ev, now_ms());
                        on_change();
                        if closed {
                            break;
                        }
                    }
                }
                Ok(_) => {} // part of a line; the rest comes next read
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => {}
                Err(_) => break,
            }
            if last_poll.elapsed() >= POLL || refresh.swap(false, Ordering::Relaxed) {
                last_poll = Instant::now();
                queue.extend(["RIG.GET_FREQ", "RX.GET_BAND_ACTIVITY", "RX.GET_CALL_ACTIVITY"]);
            }
            if last_send.elapsed() >= GAP
                && let Some(k) = queue.pop_front()
            {
                last_send = Instant::now();
                if send(&mut stream, k).is_err() {
                    break;
                }
            }
            if last_purge.elapsed() >= Duration::from_secs(3600) {
                last_purge = Instant::now();
                model.lock().unwrap().purge(now_ms());
            }
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        set_status(model, on_change, false, "JS8Call connection lost — reconnecting");
        sleep_unless_stopped(RECONNECT, stop);
    }
}

fn sleep_unless_stopped(d: Duration, stop: &AtomicBool) {
    let end = Instant::now() + d;
    while Instant::now() < end && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(200));
    }
}
