//! The way into a newpub window that is already open (AG-03). The app listens on this computer only and writes a
//! file with the port and a random key into its config folder, which only the user can read; whoever sends the key
//! speaks MCP on that connection. `newpub-agent window` and `--window` find the file and connect.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::{Hub, ToolResult};

/// How long a client has to send the key.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// How long newpub may take to open its window.
const START: Duration = Duration::from_secs(40);

fn folder(config: &Path) -> PathBuf {
    config.join("windows")
}

/// An open door; dropping it closes every connection made through it.
pub struct Door {
    file: PathBuf,
    port: u16,
    open: Arc<AtomicBool>,
    clients: Arc<Mutex<Vec<TcpStream>>>,
}

impl Door {
    /// Listens for agents and hands them to `hub`. `config` is newpub's config folder.
    pub fn open(config: &Path, hub: Hub) -> Result<Door> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| anyhow!("{e}"))?;
        let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let file = folder(config).join(format!("{}.json", std::process::id()));
        write_private(&file, &json!({"port": port, "key": key}).to_string())?;
        let door =
            Door { file, port, open: Arc::new(AtomicBool::new(true)), clients: Arc::new(Mutex::new(Vec::new())) };
        let (open, clients) = (door.open.clone(), door.clients.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if !open.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                let (key, hub, open, clients) = (key.clone(), hub.clone(), open.clone(), clients.clone());
                std::thread::spawn(move || {
                    let _ = admit(stream, &key, &hub, &open, &clients);
                });
            }
        });
        Ok(door)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
        // Wakes the listener, which then ends.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
        for c in self.clients.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            let _ = c.shutdown(Shutdown::Both);
        }
        let _ = std::fs::remove_file(&self.file);
    }
}

fn admit(
    stream: TcpStream,
    key: &str,
    hub: &Hub,
    open: &AtomicBool,
    clients: &Mutex<Vec<TcpStream>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(HANDSHAKE))?;
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut hello = Vec::new();
    reader.by_ref().take(256).read_until(b'\n', &mut hello)?;
    if hello.last() == Some(&b'\n') {
        hello.pop();
    }
    let same = hello.len() == key.len() && hello.iter().zip(key.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    if !same {
        return stream.shutdown(Shutdown::Both);
    }
    stream.set_read_timeout(None)?;
    {
        let mut clients = clients.lock().unwrap_or_else(|e| e.into_inner());
        if !open.load(Ordering::SeqCst) {
            return stream.shutdown(Shutdown::Both);
        }
        clients.retain(|c| c.peer_addr().is_ok());
        clients.push(stream.try_clone()?);
    }
    writeln!(out, "{}", hello_reply())?;
    hub.serve(reader, Box::new(out));
    stream.shutdown(Shutdown::Both)
}

fn hello_reply() -> Value {
    json!({"newpub": crate::SERVER_VERSION})
}

/// Writes a file only the user can read. On Windows the config folder already is the user's own.
fn write_private(file: &Path, text: &str) -> Result<()> {
    let dir = file.parent().context("no config folder")?;
    std::fs::create_dir_all(dir)?;
    let _ = std::fs::remove_file(file);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text.as_bytes())?;
    Ok(())
}

/// A connection to an open window.
pub struct Client {
    reader: BufReader<TcpStream>,
    out: TcpStream,
    calls: u64,
}

impl Client {
    /// The window opened last, or `None` when none is open (or agents are turned off in it).
    pub fn connect(config: &Path) -> Option<Client> {
        let files = std::fs::read_dir(folder(config)).ok()?.flatten();
        let mut files: Vec<(SystemTime, PathBuf)> =
            files.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
        files.sort();
        files.iter().rev().find_map(|(_, f)| Client::enter(f))
    }

    fn enter(file: &Path) -> Option<Client> {
        let door: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        let port = u16::try_from(door["port"].as_u64()?).ok()?;
        let Ok(mut out) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else {
            // Left behind by a newpub that did not end cleanly.
            let _ = std::fs::remove_file(file);
            return None;
        };
        let _ = out.set_nodelay(true);
        writeln!(out, "{}", door["key"].as_str()?).ok()?;
        out.set_read_timeout(Some(HANDSHAKE)).ok()?;
        let mut reader = BufReader::new(out.try_clone().ok()?);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        serde_json::from_str::<Value>(&line).ok()?.get("newpub")?;
        out.set_read_timeout(None).ok()?;
        Some(Client { reader, out, calls: 0 })
    }

    /// The open window, or a new one.
    pub fn connect_or_start(config: &Path) -> Result<Client> {
        if let Some(c) = Client::connect(config) {
            return Ok(c);
        }
        if std::fs::read_to_string(config.join("agents")).is_ok_and(|s| s.trim() == "off") {
            bail!("the person turned agents off in newpub; they can turn View > Let Agents Connect on again");
        }
        let app = app_program()?;
        let mut child = std::process::Command::new(&app)
            .arg("--no-start-screen")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .with_context(|| format!("could not start {}", app.display()))?;
        let until = Instant::now() + START;
        while Instant::now() < until {
            if let Some(c) = Client::connect(config) {
                return Ok(c);
            }
            if let Some(status) = child.try_wait()? {
                bail!("newpub could not open its window ({status}); is there a desktop to show it on?");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("newpub started but did not let an agent in within {} seconds", START.as_secs())
    }

    /// Sends one JSON-RPC request and waits for its answer.
    pub fn request(&mut self, msg: &Value) -> Result<Value> {
        writeln!(self.out, "{msg}")?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            bail!("the newpub window was closed, or agents were turned off in it");
        }
        Ok(serde_json::from_str(&line)?)
    }

    pub fn call_tool(&mut self, name: &str, args: &Value) -> Result<ToolResult> {
        self.calls += 1;
        let r = self.request(&json!({"jsonrpc": "2.0", "id": self.calls, "method": "tools/call",
            "params": {"name": name, "arguments": args}}))?;
        match r.get("error") {
            Some(e) => bail!("{}", e["message"].as_str().unwrap_or("the call failed")),
            None => Ok(ToolResult::from_json(&r["result"])),
        }
    }
}

/// The app, next to this program under its installed name or the one it is built as.
fn app_program() -> Result<PathBuf> {
    let dir = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
    ["newpub", "newpub-app"]
        .iter()
        .map(|n| dir.join(format!("{n}{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("no newpub window is open, and newpub is not in {} to start it", dir.display()))
}

/// Serves MCP on stdin and stdout for the open window. Only a tool call needs the window: it is looked for (or
/// newpub is started) then, so a client that merely starts its servers opens nothing.
pub fn serve_window(config: &Path) -> Result<()> {
    struct Window(newpub_engine::Session);
    impl crate::Host for Window {
        fn session(&mut self) -> &mut newpub_engine::Session {
            &mut self.0
        }
        fn has_window(&self) -> bool {
            true
        }
    }
    let mut local = Window(newpub_engine::Session::bundled());
    let mut client: Option<Client> = None;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(e) => Some(crate::parse_error(e)),
            Ok(msg) => {
                let single = msg["method"] == "tools/call" && msg.get("id").is_some();
                let batch = msg
                    .as_array()
                    .is_some_and(|b| b.iter().any(|m| m["method"] == "tools/call" && m.get("id").is_some()));
                if single || batch {
                    Some(forward(&mut client, config, &msg).unwrap_or_else(|e| {
                        client = None;
                        let r = ToolResult::error(format!("{e:#}"));
                        json!({"jsonrpc": "2.0", "id": msg["id"], "result": r.to_json()})
                    }))
                } else {
                    crate::handle(&mut local, &msg)
                }
            }
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn forward(client: &mut Option<Client>, config: &Path, msg: &Value) -> Result<Value> {
    // A window that was closed since the last call shows here, before anything was sent to it.
    if client.as_ref().is_some_and(Client::gone) {
        *client = None;
    }
    if client.is_none() {
        *client = Some(Client::connect_or_start(config)?);
    }
    client.as_mut().context("not connected")?.request(msg)
}

impl Client {
    fn gone(&self) -> bool {
        let mut b = [0u8; 1];
        let _ = self.out.set_nonblocking(true);
        let gone = match self.out.peek(&mut b) {
            Ok(n) => n == 0,
            Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
        };
        let _ = self.out.set_nonblocking(false);
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_key_opens_the_door() {
        let config = std::env::temp_dir().join(format!("newpub-door-{}", std::process::id()));
        let (hub, mut link) = crate::link(Arc::new(Mutex::new(None)));
        assert!(Client::connect(&config).is_none(), "no window is open");
        let door = Door::open(&config, hub).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&door.file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Without the key: closed, nothing answered (a web page can only send something like this).
        let mut bad = TcpStream::connect((Ipv4Addr::LOCALHOST, door.port)).unwrap();
        bad.write_all(b"POST / HTTP/1.1\nHost: localhost\n\n").unwrap();
        let mut got = Vec::new();
        let _ = bad.read_to_end(&mut got);
        assert!(got.is_empty());

        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        let host = std::thread::spawn(move || {
            let mut session = newpub_engine::Session::bundled();
            while !done.load(Ordering::SeqCst) {
                link.pump(&mut session);
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let (mut a, mut b) = (Client::connect(&config).unwrap(), Client::connect(&config).unwrap());
        let count = json!({"query": "page_count"});
        assert_eq!(a.call_tool("newpub_query", &count).unwrap().structured, Some(json!({"result": 1})));
        a.call_tool("newpub_action", &json!({"action": "duplicate_page", "args": {"page": 0}})).unwrap();
        assert_eq!(b.call_tool("newpub_query", &count).unwrap().structured, Some(json!({"result": 2})));
        assert!(b.call_tool("newpub_window_view", &json!({})).unwrap().is_error, "this host has no window");
        assert!(!a.gone());
        drop(door);
        assert!(a.call_tool("newpub_query", &count).is_err(), "closing the door ends the connections");
        assert!(Client::connect(&config).is_none());
        stop.store(true, Ordering::SeqCst);
        host.join().unwrap();
        let _ = std::fs::remove_dir_all(&config);
    }
}
