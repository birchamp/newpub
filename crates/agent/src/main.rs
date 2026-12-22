//! `newpub-agent`: the MCP server (default) and a command line over the engine. See docs/agent.md.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};
use newpub_agent::ToolResult;
use newpub_agent::door::{self, Client};
use newpub_engine::Session;
use newpub_engine::layout::FontStore;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "newpub-agent", version, about = "Agent access to newpub: an MCP server and a command line")]
struct Cli {
    /// Use only the bundled fonts (deterministic output, as in journeys) instead of the system's fonts.
    #[arg(long, global = true)]
    bundled_fonts: bool,
    /// Work on the publication in the open newpub window (started if none is open) instead of one of its own.
    #[arg(long, global = true)]
    window: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve MCP (JSON-RPC 2.0, one message per line) on stdin/stdout. This is the default.
    Serve {
        /// Open this publication first.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Serve MCP on stdin/stdout for the open newpub window; the first tool call starts newpub if none is open.
    Window,
    /// Run any MCP tool by name with its arguments as JSON, e.g. `--window call newpub_window_use '{"steps": …}'`.
    Call {
        /// The publication to open first (omit to start blank, or to use the window's).
        #[arg(long)]
        file: Option<PathBuf>,
        /// Write the picture the tool returns to this PNG file.
        #[arg(long)]
        image: Option<PathBuf>,
        tool: String,
        #[arg(default_value = "{}")]
        args: String,
    },
    /// List the MCP tools with what they take.
    Tools,
    /// Print how to connect newpub to Claude Code and other MCP clients on this computer.
    Setup,
    /// Run actions ({"cmd": ...} JSON objects, or "name" followed by its fields as JSON) on a publication.
    Exec {
        /// The publication to open first (omit to start blank).
        #[arg(long)]
        file: Option<PathBuf>,
        /// Save afterwards: `--save` writes back to --file, `--save=other.newspub` elsewhere.
        #[arg(long, require_equals = true, num_args = 0..=1, default_missing_value = "")]
        save: Option<String>,
        /// Actions, each a JSON object with a "cmd" field.
        actions: Vec<String>,
    },
    /// Answer a query ({"q": ...} JSON) about a publication.
    Query {
        #[arg(long)]
        file: Option<PathBuf>,
        query: String,
    },
    /// Render a page to a PNG file.
    Render {
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        page: usize,
        #[arg(long, default_value_t = 96.0)]
        dpi: f64,
        #[arg(long)]
        out: PathBuf,
    },
    /// Print the publication status (what newpub_status returns).
    Status {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Print the action and query reference (optionally only entries mentioning a word).
    Reference { search: Option<String> },
}

fn session(bundled: bool) -> Session {
    let fonts = if bundled { FontStore::bundled() } else { FontStore::with_system() };
    let mut s = Session::new(Arc::new(fonts));
    s.base_dir = std::env::current_dir().unwrap_or_default();
    s
}

/// What a command works on.
enum Target {
    Own(Box<Session>),
    Window(Client),
}

impl Target {
    /// Runs a tool; a failure is printed to stderr and ends the program with exit status 1.
    fn tool(&mut self, name: &str, args: Value) -> Result<ToolResult> {
        let r = match self {
            Target::Own(s) => newpub_agent::call_tool(&mut **s, name, &args)?,
            Target::Window(c) => c.call_tool(name, &args)?,
        };
        if r.is_error {
            eprintln!("{}", r.text_of());
            std::process::exit(1);
        }
        Ok(r)
    }

    fn open(&mut self, file: &Option<PathBuf>) -> Result<()> {
        if let Some(f) = file {
            // The window has a folder of its own; the file was named from this one.
            let path = std::path::absolute(f)?;
            self.tool("newpub_open", json!({"path": path.to_string_lossy()}))?;
        }
        Ok(())
    }
}

fn config() -> Result<PathBuf> {
    newpub_agent::config_dir().ok_or_else(|| anyhow!("this user has no config folder"))
}

fn setup() -> Result<()> {
    let program = std::env::current_exe()?;
    let program = program.to_string_lossy();
    let json = |name: &str, args: &[&str]| {
        let servers = json!({"mcpServers": {name: {"command": program, "args": args}}});
        serde_json::to_string_pretty(&servers).expect("plain JSON")
    };
    println!(
        "Claude Code, to work in the newpub window with you:\n  claude mcp add newpub -- \"{program}\" window\n\n\
         Claude Code, to work on files without a window:\n  claude mcp add newpub-files -- \"{program}\"\n\n\
         Claude Desktop and other MCP clients (their JSON configuration):\n{}\n\n\
         An agent with a shell needs no setup: \"{program}\" tools lists what it can call.",
        json("newpub", &["window"])
    );
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(if cli.window { Cmd::Window } else { Cmd::Serve { file: None } });
    match &command {
        Cmd::Window => return door::serve_window(&config()?),
        Cmd::Serve { file } => {
            let mut s = session(cli.bundled_fonts);
            if let Some(f) = file {
                let args = json!({"path": f.to_string_lossy()});
                let r = newpub_agent::call_tool(&mut s, "newpub_open", &args)?;
                if r.is_error {
                    bail!("{}", r.text_of());
                }
            }
            return newpub_agent::serve_stdio(&mut s);
        }
        Cmd::Setup => return setup(),
        Cmd::Tools => {
            for t in newpub_agent::tools(true) {
                let text = |k: &str| t[k].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
                println!("{}\n  {}\n  {}\n", text("name"), text("description"), t["inputSchema"]["properties"]);
            }
            return Ok(());
        }
        Cmd::Reference { search } => {
            let args = match search {
                Some(w) => json!({"search": w}),
                None => json!({}),
            };
            println!("{}", newpub_agent::call_tool(&mut Session::bundled(), "newpub_reference", &args)?.text_of());
            return Ok(());
        }
        _ => {}
    }
    if !cli.window && matches!(&command, Cmd::Render { file: None, .. } | Cmd::Status { file: None }) {
        bail!("name the publication with --file, or use --window for the open one");
    }
    let mut s = if cli.window {
        Target::Window(Client::connect_or_start(&config()?)?)
    } else {
        Target::Own(Box::new(session(cli.bundled_fonts)))
    };
    match command {
        Cmd::Serve { .. } | Cmd::Window | Cmd::Setup | Cmd::Tools | Cmd::Reference { .. } => unreachable!("done above"),
        Cmd::Call { file, image, tool, args } => {
            s.open(&file)?;
            let r = s.tool(&tool, serde_json::from_str(&args)?)?;
            println!("{}", r.text_of());
            if let Some(out) = image {
                std::fs::write(&out, r.image().ok_or_else(|| anyhow!("{tool} returned no picture"))?)?;
            }
            Ok(())
        }
        Cmd::Exec { file, save, actions } => {
            s.open(&file)?;
            let mut i = 0;
            while i < actions.len() {
                let a = &actions[i];
                let (name, args): (String, Value) = if a.trim_start().starts_with('{') {
                    let v: Value = serde_json::from_str(a)?;
                    let name = v.get("cmd").and_then(|c| c.as_str()).ok_or_else(|| anyhow!("{a}: no \"cmd\""))?;
                    (name.to_string(), strip(v, "cmd"))
                } else {
                    // "name" then, optionally, its fields as a JSON object.
                    // An object with a "cmd" is the next action, not this one's fields.
                    let next = actions.get(i + 1).filter(|n| {
                        !n.trim_start().starts_with(|c: char| c.is_alphabetic())
                            && serde_json::from_str::<Value>(n).ok().is_none_or(|v| v.get("cmd").is_none())
                    });
                    let args = match next {
                        Some(n) => {
                            i += 1;
                            let v: Value = serde_json::from_str(n)?;
                            if !v.is_object() {
                                bail!("the fields of {a} must be a JSON object, got {n}");
                            }
                            v
                        }
                        None => Value::Null,
                    };
                    (a.clone(), args)
                };
                let r = s.tool("newpub_action", json!({"action": name, "args": args, "overwrite": true}))?;
                println!("{}", r.text_of());
                i += 1;
            }
            if let Some(path) = save {
                // On the command line the person named the file themselves.
                let mut args = json!({"overwrite": true});
                if !path.is_empty() {
                    args["path"] = path.into();
                }
                println!("{}", s.tool("newpub_save", args)?.text_of());
            }
            Ok(())
        }
        Cmd::Query { file, query } => {
            s.open(&file)?;
            let v: Value = serde_json::from_str(&query)?;
            let name = v.get("q").and_then(|q| q.as_str()).ok_or_else(|| anyhow!("{query}: no \"q\""))?.to_string();
            let r = s.tool("newpub_query", json!({"query": name, "args": strip(v, "q")}))?;
            match &r.structured {
                Some(v) => println!("{}", serde_json::to_string_pretty(v)?),
                None => println!("{}", r.text_of()),
            }
            Ok(())
        }
        Cmd::Render { file, page, dpi, out } => {
            s.open(&file)?;
            if !(newpub_agent::MIN_DPI..=newpub_agent::MAX_DPI).contains(&dpi) {
                bail!("--dpi must be between {} and {}", newpub_agent::MIN_DPI, newpub_agent::MAX_DPI);
            }
            let r = s.tool("newpub_render_page", json!({"page": page, "dpi": dpi}))?;
            std::fs::write(&out, r.image().ok_or_else(|| anyhow!("no picture came back"))?)?;
            println!("wrote {}", out.display());
            Ok(())
        }
        Cmd::Status { file } => {
            s.open(&file)?;
            println!("{}", serde_json::to_string_pretty(&s.tool("newpub_status", json!({}))?.structured)?);
            Ok(())
        }
    }
}

fn strip(mut v: Value, key: &str) -> Value {
    if let Some(m) = v.as_object_mut() {
        m.remove(key);
    }
    v
}
