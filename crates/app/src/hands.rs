//! An agent's eyes and hands in the window (AG-03): the tools `newpub_window_view` and `newpub_window_use`. The
//! controls come from the accessibility tree a screen reader gets, and each step is real pointer and keyboard
//! input, so an agent reaches exactly what a person can, and nothing needs a second implementation.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, Toggled, TreeId, TreeUpdate};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2};
use newpub_agent::ToolResult;
use newpub_engine::render::Pixmap;
use serde_json::{Map, Value, json};

use crate::{Dialog, NewpubApp};

/// Frames for windows to open and layouts to settle after a step.
const SETTLE: u32 = 4;
/// How long the person must have left the keyboard and mouse alone before an agent takes them, and how long an
/// agent waits for that, seconds.
const IDLE: f64 = 1.0;
const PATIENCE: f64 = 20.0;
/// Frames to wait for the window's picture.
const SHOT_FRAMES: u32 = 90;
/// The most names an error lists.
const HINTS: usize = 12;

/// Input for one frame.
type Frame = Vec<Event>;

/// The egui side: feeds an agent's input to the window, and keeps what the window shows.
#[derive(Default)]
pub(crate) struct Hands {
    frames: VecDeque<Frame>,
    tree: Option<TreeUpdate>,
    shot: Option<Arc<egui::ColorImage>>,
    /// A job is running: the pointer is the agent's.
    busy: bool,
    /// When the person last pressed something, and whether they did so during the running job.
    person_at: Option<f64>,
    person_joined: bool,
    now: f64,
    /// Take the agent's pointer off the window.
    leave: bool,
}

impl Hands {
    /// An agent's input is what the window acts on; not so once the person pressed something too.
    pub(crate) fn acting(ctx: &egui::Context) -> bool {
        let hands = ctx.plugin_or_default::<Hands>();
        let h = hands.lock();
        h.busy && !h.person_joined
    }

    /// The agent's job ended: the pointer goes back to the person.
    fn rest(&mut self) {
        *self = Hands { now: self.now, person_at: self.person_at, leave: self.busy, ..Hands::default() };
    }
}

impl egui::Plugin for Hands {
    fn debug_name(&self) -> &'static str {
        "newpub agent"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.now = input.time.unwrap_or_else(|| ctx.input(|i| i.time));
        for e in &input.events {
            match e {
                Event::Screenshot { image, .. } => self.shot = Some(image.clone()),
                Event::Key { .. }
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Ime(_)
                | Event::PointerButton { .. }
                | Event::MouseWheel { .. } => {
                    self.person_at = Some(self.now);
                    self.person_joined |= self.busy;
                }
                _ => {}
            }
        }
        if std::mem::take(&mut self.leave) {
            input.events.insert(0, Event::PointerGone);
        }
        if self.busy {
            // The mouse lying on the desk must not pull a drag away.
            input.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone));
            // Fields take text only in a focused window; the agent's may be behind the terminal it runs in.
            input.focused = true;
            input.events.extend(self.frames.pop_front().unwrap_or_default());
        }
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        if let Some(t) = &output.platform_output.accesskit_update {
            self.tree = Some(t.clone());
        }
    }
}

/// Something in the window a person can read or use.
struct Control {
    id: NodeId,
    role: Role,
    name: String,
    value: Option<String>,
    on: Option<bool>,
    disabled: bool,
    rect: Rect,
    /// The title of the window or dialog it is in.
    window: Option<String>,
}

impl Control {
    fn kind(&self) -> &'static str {
        match self.role {
            Role::Label => "text",
            Role::Link => "link",
            Role::TextInput | Role::MultilineTextInput => "field",
            Role::SpinButton => "number",
            Role::ComboBox => "list",
            Role::CheckBox => "checkbox",
            Role::RadioButton => "choice",
            Role::ColorWell => "color",
            Role::Slider => "slider",
            Role::Image => "picture",
            _ => "button",
        }
    }

    /// Of several with one name, the one a person means: the field or list, not its caption.
    fn rank(&self) -> u8 {
        match self.role {
            Role::TextInput | Role::MultilineTextInput | Role::SpinButton => 0,
            Role::ComboBox => 1,
            Role::Label => 3,
            _ => 2,
        }
    }

    /// One line, as the tools list it: `field "Font size" = "11"`, `button "Bold" on`.
    fn line(&self) -> String {
        let mut s = format!("{} {:?}", self.kind(), self.name);
        if let Some(v) = &self.value {
            s.push_str(&format!(" = {v:?}"));
        }
        if self.on == Some(true) {
            s.push_str(" on");
        }
        if self.disabled {
            s.push_str(" (greyed out)");
        }
        s
    }
}

/// `shown` as the tools report it: what is in the main window, and in each window or dialog over it.
fn listing(shown: &[&Control]) -> (Vec<String>, Map<String, Value>) {
    let mut main = Vec::new();
    let mut windows = Map::new();
    for c in shown {
        // A field's caption says nothing the field does not.
        let caption = |o: &&&Control| o.role != Role::Label && o.name == c.name && o.window == c.window;
        if c.role == Role::Label && shown.iter().any(|o| caption(&o)) {
            continue;
        }
        match &c.window {
            None => main.push(c.line()),
            Some(w) => {
                if let Value::Array(a) = windows.entry(w.clone()).or_insert_with(|| json!([])) {
                    a.push(json!(c.line()));
                }
            }
        }
    }
    (main, windows)
}

/// The controls of the last frame, in the order they are drawn.
fn controls(tree: &TreeUpdate) -> Vec<Control> {
    let nodes: HashMap<NodeId, &Node> = tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let own = |n: &Node| {
        let text = if n.role() == Role::Label { n.value() } else { n.label() };
        text.map(str::to_string).filter(|t| !t.is_empty())
    };
    let mut out = Vec::new();
    let mut stack: Vec<(NodeId, Option<String>)> = tree.tree.as_ref().map(|t| (t.root, None)).into_iter().collect();
    let root = stack.first().map(|(id, _)| *id);
    while let Some((id, mut window)) = stack.pop() {
        let Some(n) = nodes.get(&id) else { continue };
        let name = own(n).or_else(|| {
            let by: Vec<String> = n.labelled_by().iter().filter_map(|l| own(nodes.get(l)?)).collect();
            (!by.is_empty()).then(|| by.join(" "))
        });
        if n.role() == Role::Window && Some(id) != root {
            window = name.clone().or(window);
        }
        stack.extend(n.children().iter().rev().map(|c| (*c, window.clone())));
        let shown = !matches!(
            n.role(),
            Role::Window | Role::Pane | Role::GenericContainer | Role::Unknown | Role::ScrollBar | Role::Splitter
        );
        let (Some(name), Some(b), true) = (name, n.bounds(), shown) else { continue };
        // Icons are letters of a private font: no name for them.
        if name.chars().all(|c| ('\u{e000}'..='\u{f8ff}').contains(&c) || c.is_whitespace()) {
            continue;
        }
        out.push(Control {
            id,
            role: n.role(),
            name,
            value: if n.role() == Role::Label { None } else { n.value().map(str::to_string) }
                .or_else(|| n.numeric_value().map(|v| v.to_string())),
            on: n.toggled().map(|t| t == Toggled::True),
            disabled: n.is_disabled(),
            rect: Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)),
            window,
        });
    }
    out
}

/// The control called `name`: the same name, else (when only one does) one that contains it.
fn find<'a>(list: &'a [Control], name: &str, nth: Option<usize>) -> Result<&'a Control> {
    let wanted = name.trim().to_lowercase();
    let mut hits: Vec<&Control> = list.iter().filter(|c| c.name.trim().to_lowercase() == wanted).collect();
    if hits.is_empty() {
        let near: Vec<&Control> =
            list.iter().filter(|c| c.role != Role::Label && c.name.to_lowercase().contains(&wanted)).collect();
        if near.len() != 1 || wanted.is_empty() {
            let words: Vec<&str> = wanted.split_whitespace().collect();
            let alike = |c: &&Control| words.iter().any(|w| c.name.to_lowercase().contains(w));
            let mut names: Vec<&str> =
                list.iter().filter(|c| c.role != Role::Label).filter(alike).map(|c| c.name.as_str()).collect();
            names.dedup();
            names.truncate(HINTS);
            let hint = if names.is_empty() {
                "newpub_window_view lists what is there (other tabs' buttons only after clicking the tab)".to_string()
            } else {
                format!("alike: {}", names.join(", "))
            };
            bail!("nothing called {name:?} is showing; {hint}");
        }
        hits = near;
    }
    if let Some(n) = nth {
        let count = hits.len();
        return hits.into_iter().nth(n).ok_or_else(|| anyhow!("only {count} called {name:?}; nth counts from 0"));
    }
    // An open window or dialog is in front of what has the same name behind it.
    hits.sort_by_key(|c| (c.rank(), c.window.is_none()));
    Ok(hits[0])
}

/// What an agent asked the window for.
pub(crate) struct Job {
    steps: VecDeque<Value>,
    done: usize,
    /// Frames to let pass before going on.
    wait: u32,
    /// When it was asked for: it waits for the person's hands to rest.
    since: Option<f64>,
    started: bool,
    /// Where the control of the current step was last frame, while it scrolls into view.
    aim: Option<Rect>,
    tries: u32,
    /// Only a look: the search words, if any.
    view: Option<Option<String>>,
    /// The controls that were there before the first step.
    before: HashSet<NodeId>,
    shot: bool,
    shot_frames: Option<u32>,
}

impl Job {
    pub(crate) fn new(tool: &str, args: &Value) -> Result<Job> {
        let steps = if tool == "newpub_window_use" {
            let list = args["steps"].as_array().filter(|s| !s.is_empty());
            let list = list.ok_or_else(|| anyhow!("`steps` (a list of at least one step) is required"))?;
            for (i, s) in list.iter().enumerate() {
                verb(s).map_err(|e| anyhow!("step {}: {e}", i + 1))?;
            }
            list.iter().cloned().collect()
        } else {
            VecDeque::new()
        };
        Ok(Job {
            view: steps.is_empty().then(|| args["search"].as_str().map(str::to_lowercase)),
            steps,
            done: 0,
            wait: 2,
            since: None,
            started: false,
            aim: None,
            tries: 0,
            before: HashSet::new(),
            shot: args["screenshot"].as_bool().unwrap_or(false),
            shot_frames: None,
        })
    }
}

const VERBS: [&str; 9] = ["page", "select", "click", "fill", "type", "key", "drag", "scroll", "hover"];
const OPTIONS: [&str; 7] = ["text", "button", "double", "nth", "shift", "command", "alt"];

/// The one thing a step does.
fn verb(step: &Value) -> Result<(&'static str, &Value)> {
    let m = step.as_object().ok_or_else(|| anyhow!("a step is an object such as {{\"click\": \"Print\"}}"))?;
    if let Some(k) = m.keys().find(|k| !VERBS.contains(&k.as_str()) && !OPTIONS.contains(&k.as_str())) {
        bail!("unknown field {k:?}; a step has one of {} and options {}", VERBS.join(", "), OPTIONS.join(", "));
    }
    let mut found = VERBS.iter().filter_map(|v| m.get(*v).map(|a| (*v, a)));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        _ => bail!("a step has exactly one of {}", VERBS.join(", ")),
    }
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(newpub_engine::core::units::parse_length))
}

/// `[x, y]`, points or lengths with a unit.
fn point(v: &Value) -> Result<(f64, f64)> {
    match v.as_array().map(Vec::as_slice) {
        Some([x, y]) => number(x).zip(number(y)),
        _ => None,
    }
    .ok_or_else(|| anyhow!("expected [x, y], got {v}"))
}

fn text_of<'a>(v: &'a Value, what: &str) -> Result<&'a str> {
    v.as_str().ok_or_else(|| anyhow!("{what} must be a string, got {v}"))
}

fn modifiers(step: &Value) -> Modifiers {
    let on = |k: &str| step[k].as_bool().unwrap_or(false);
    let mut m = Modifiers { alt: on("alt"), shift: on("shift"), ..Modifiers::NONE };
    if on("command") {
        // Ctrl, or Cmd on a Mac.
        m.command = true;
        m.ctrl = !cfg!(target_os = "macos");
        m.mac_cmd = cfg!(target_os = "macos");
    }
    m
}

fn key_frames(key: Key, modifiers: Modifiers) -> Vec<Frame> {
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    vec![
        vec![Event::ModifiersChanged(modifiers), event(true)],
        vec![event(false), Event::ModifiersChanged(Modifiers::NONE)],
    ]
}

/// Text as typed: a line break is the Enter key.
fn text_frames(text: &str) -> Vec<Frame> {
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.extend(key_frames(Key::Enter, Modifiers::NONE));
        }
        if !line.is_empty() {
            out.push(vec![Event::Text(line.to_string())]);
        }
    }
    out
}

fn press(pos: Pos2, button: PointerButton, modifiers: Modifiers, times: u32) -> Vec<Frame> {
    let mut out = vec![vec![Event::PointerMoved(pos), Event::ModifiersChanged(modifiers)]];
    for _ in 0..times {
        for pressed in [true, false] {
            out.push(vec![Event::PointerButton { pos, button, pressed, modifiers }]);
        }
    }
    out.push(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    out
}

fn request(target_node: NodeId, action: Action) -> Event {
    Event::AccessKitActionRequest(ActionRequest { action, target_tree: TreeId::ROOT, target_node, data: None })
}

/// What a step came to this frame.
enum Progress {
    /// Its input is queued.
    Done(Vec<Frame>),
    /// Look again after the input and a few frames: the control is still moving into view.
    Again(Vec<Frame>),
}

impl NewpubApp {
    /// True while the window acts on an agent's input rather than the person's.
    pub(crate) fn agent_acts(&self) -> bool {
        self.job.is_some() && self.agent_ctx.as_ref().is_some_and(Hands::acting)
    }

    /// Goes on with an agent's job; called once per frame, before anything is drawn.
    pub(crate) fn job_tick(&mut self, ctx: &egui::Context) {
        let Some(mut job) = self.job.take() else { return };
        self.agent_ctx = Some(ctx.clone());
        ctx.enable_accesskit();
        // A window in the taskbar draws nothing to see or click.
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.request_repaint();
        let result = self.job_step(ctx, &mut job);
        let result = match result {
            Ok(None) => {
                self.job = Some(job);
                return;
            }
            Ok(Some(r)) => r,
            Err(e) if job.view.is_some() => ToolResult::error(format!("{e:#}")),
            Err(e) => ToolResult::error(format!("step {}: {e:#}", job.done + 1)),
        };
        self.job_result = Some(result);
        ctx.plugin_or_default::<Hands>().lock().rest();
    }

    fn job_step(&mut self, ctx: &egui::Context, job: &mut Job) -> Result<Option<ToolResult>> {
        let hands = ctx.plugin_or_default::<Hands>();
        if job.view.is_none() && !job.started {
            let h = hands.lock();
            let (now, person) = (h.now, h.person_at);
            let since = *job.since.get_or_insert(now);
            if person.is_some_and(|p| now - p < IDLE) {
                if now - since > PATIENCE {
                    bail!("the person is using the window; nothing was done, try again later");
                }
                return Ok(None);
            }
        }
        if !job.started {
            job.started = true;
            let mut h = hands.lock();
            h.busy = job.view.is_none();
            h.tree = None;
        }
        if !hands.lock().frames.is_empty() {
            return Ok(None);
        }
        if job.wait > 0 {
            job.wait -= 1;
            return Ok(None);
        }
        let list = hands.lock().tree.as_ref().map(controls);
        let Some(list) = list else { return Ok(None) };
        if let Some(step) = job.steps.front().cloned() {
            if job.done == 0 && job.tries == 0 {
                job.before = list.iter().map(|c| c.id).collect();
            }
            match self.step(&list, job, &step)? {
                Progress::Done(frames) => {
                    hands.lock().frames.extend(frames);
                    job.steps.pop_front();
                    job.done += 1;
                    (job.aim, job.tries, job.wait) = (None, 0, SETTLE);
                }
                Progress::Again(frames) => {
                    hands.lock().frames.extend(frames);
                    // The scroll asked for shows two frames later.
                    job.wait = 3;
                }
            }
            return Ok(None);
        }
        let mut png = None;
        if job.shot {
            let frames = job.shot_frames.get_or_insert(0);
            if *frames == 0 {
                hands.lock().shot = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            *frames += 1;
            let shot = hands.lock().shot.take();
            match shot {
                Some(image) => png = Some(encode(&image)?),
                None if *frames < SHOT_FRAMES => return Ok(None),
                None => bail!("the window gave no picture of itself; newpub_render_page shows the page"),
            }
        }
        Ok(Some(self.job_report(job, &list, png)))
    }

    /// The input for a step, from what the window shows now.
    fn step(&mut self, list: &[Control], job: &mut Job, step: &Value) -> Result<Progress> {
        let (what, arg) = verb(step)?;
        let mods = modifiers(step);
        match what {
            "page" => {
                let n = self.session.doc().pages.len();
                let page = arg.as_u64().map(|p| p as usize).filter(|p| *p < n);
                let page = page.ok_or_else(|| anyhow!("no page {arg}; there are {n}, counted from 0"))?;
                if page != self.page {
                    self.end_text_edit();
                    self.selection.clear();
                    self.page = page;
                }
                Ok(Progress::Done(vec![]))
            }
            "select" => {
                let ids: Vec<newpub_engine::core::Id> = serde_json::from_value(arg.clone())
                    .map_err(|_| anyhow!("select takes a list of object ids, got {arg}"))?;
                let here = self.session.doc().pages.get(self.page).map(|p| p.objects.clone()).unwrap_or_default();
                if let Some(id) = ids.iter().find(|id| !here.contains(id)) {
                    bail!("object {} is not on page {}, the one showing", id.0, self.page);
                }
                self.end_text_edit();
                self.selection = ids;
                Ok(Progress::Done(vec![]))
            }
            "type" => Ok(Progress::Done(text_frames(text_of(arg, "type")?))),
            "key" => {
                let name = text_of(arg, "key")?;
                let key = Key::from_name(name).ok_or_else(|| {
                    anyhow!("unknown key {name:?}; use names such as Enter, Escape, Tab, Delete, ArrowLeft, A, F5")
                })?;
                Ok(Progress::Done(key_frames(key, mods)))
            }
            "drag" => {
                let ends = arg.as_array().filter(|a| a.len() == 2);
                let ends = ends.ok_or_else(|| anyhow!("drag takes [[x, y], [x, y]], page points"))?;
                let (a, b) = (self.on_page(&ends[0])?, self.on_page(&ends[1])?);
                let button = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: mods,
                };
                let mut frames =
                    vec![vec![Event::PointerMoved(a), Event::ModifiersChanged(mods)], vec![button(a, true)]];
                frames.extend((1..=6).map(|i| vec![Event::PointerMoved(a + (b - a) * (i as f32 / 6.0))]));
                frames.push(vec![button(b, false)]);
                frames.push(vec![Event::ModifiersChanged(Modifiers::NONE)]);
                Ok(Progress::Done(frames))
            }
            "scroll" => {
                let (dx, dy) = point(arg)?;
                Ok(Progress::Done(vec![
                    vec![Event::PointerMoved(self.canvas_rect.center())],
                    vec![Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(-dx as f32, -dy as f32),
                        modifiers: mods,
                        phase: egui::TouchPhase::Move,
                    }],
                ]))
            }
            "click" | "hover" | "fill" => {
                let button = match step["button"].as_str() {
                    None | Some("left") => PointerButton::Primary,
                    Some("right") => PointerButton::Secondary,
                    Some(other) => bail!("button is \"left\" or \"right\", not {other:?}"),
                };
                let times = if step["double"].as_bool().unwrap_or(false) { 2 } else { 1 };
                let input = |pos| match what {
                    "hover" => vec![vec![Event::PointerMoved(pos)]],
                    _ => press(pos, button, mods, times),
                };
                if arg.is_array() && what != "fill" {
                    return Ok(Progress::Done(input(self.on_page(arg)?)));
                }
                let name = text_of(arg, what)?;
                let nth = step["nth"].as_u64().map(|n| n as usize);
                let c = find(list, name, nth)?;
                if c.disabled {
                    bail!("{:?} is greyed out now", c.name);
                }
                // First into view, then once it rests.
                if job.aim != Some(c.rect) && job.tries < 40 {
                    let first = job.aim.is_none();
                    (job.aim, job.tries) = (Some(c.rect), job.tries + 1);
                    let scroll = first.then(|| vec![request(c.id, Action::ScrollIntoView)]);
                    return Ok(Progress::Again(scroll.into_iter().collect()));
                }
                if what != "fill" {
                    return Ok(Progress::Done(input(c.rect.center())));
                }
                if c.rank() > 0 {
                    bail!("{:?} is a {}, not a field to fill", c.name, c.kind());
                }
                let text = text_of(&step["text"], "text")?;
                let mut frames = vec![vec![request(c.id, Action::Focus)], vec![]];
                frames.extend(key_frames(Key::A, modifiers(&json!({"command": true}))));
                match text {
                    "" => frames.extend(key_frames(Key::Delete, Modifiers::NONE)),
                    text => frames.push(vec![Event::Text(text.to_string())]),
                }
                Ok(Progress::Done(frames))
            }
            _ => unreachable!("verb() knows them all"),
        }
    }

    /// A page point's place on the screen, which must show it.
    fn on_page(&self, v: &Value) -> Result<Pos2> {
        let (x, y) = point(v)?;
        let pos = self.page_to_screen(x, y);
        if !self.canvas_rect.contains(pos) {
            bail!("{v} is not in view; zoom out ({{\"click\": \"Fit Page\"}}) or scroll the canvas first");
        }
        Ok(pos)
    }

    fn job_report(&self, job: &Job, list: &[Control], png: Option<Vec<u8>>) -> ToolResult {
        let state = self.view_state();
        let mut view = Map::new();
        for k in ["page", "selection", "zoom", "tool", "editing", "text_selection"] {
            view.insert(k.into(), state[k].clone());
        }
        view.insert("title".into(), json!(self.doc_title()));
        view.insert("message".into(), json!(self.status));
        view.insert("dialog_open".into(), json!(self.dialog != Dialog::None || self.unsaved.is_some()));
        let shown: Vec<&Control> = match &job.view {
            Some(search) => {
                list.iter().filter(|c| search.as_ref().is_none_or(|s| c.name.to_lowercase().contains(s))).collect()
            }
            // What a person would look at next: the open windows, and what has just appeared.
            None => {
                let next = |c: &&Control| c.window.is_some() || !job.before.contains(&c.id);
                list.iter().filter(next).collect()
            }
        };
        let (main, windows) = listing(&shown);
        view.insert("windows".into(), Value::Object(windows));
        view.insert("controls".into(), json!(main));
        let summary = match job.done {
            0 => "The window shows:".to_string(),
            1 => "Did 1 step. The window now shows:".to_string(),
            n => format!("Did {n} steps. The window now shows:"),
        };
        ToolResult::window(&summary, Value::Object(view), png)
    }
}

fn encode(image: &egui::ColorImage) -> Result<Vec<u8>> {
    let [w, h] = image.size;
    let mut pm = Pixmap::new(w as u32, h as u32).ok_or_else(|| anyhow!("an empty picture"))?;
    for (to, from) in pm.data_mut().chunks_exact_mut(4).zip(&image.pixels) {
        to.copy_from_slice(&from.to_array());
    }
    pm.encode_png().map_err(|e| anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_does_one_thing() {
        assert_eq!(verb(&json!({"click": "Print", "double": true})).unwrap().0, "click");
        for bad in [json!({}), json!("Print"), json!({"click": "A", "key": "B"}), json!({"clik": "Print"})] {
            assert!(verb(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_find_the_control_a_person_means() {
        let c = |role, name: &str, window: Option<&str>| Control {
            id: NodeId(0),
            role,
            name: name.into(),
            value: None,
            on: None,
            disabled: false,
            rect: Rect::ZERO,
            window: window.map(str::to_string),
        };
        let list = [
            c(Role::Label, "Font size", None),
            c(Role::TextInput, "Font size", None),
            c(Role::Button, "Export", None),
            c(Role::Button, "Export", Some("Export PDF")),
            c(Role::Button, "Dark Mode", None),
        ];
        assert_eq!(find(&list, "font size", None).unwrap().role, Role::TextInput);
        assert!(find(&list, "Export", None).unwrap().window.is_some(), "the open dialog's");
        assert!(find(&list, "Export", Some(0)).unwrap().window.is_none());
        assert_eq!(find(&list, "Dark", None).unwrap().name, "Dark Mode");
        let e = find(&list, "Font family", None).err().unwrap().to_string();
        assert!(e.contains("Font size"), "{e}");
        assert!(find(&list, "", None).is_err());
        let (main, windows) = listing(&list.iter().collect::<Vec<_>>());
        assert_eq!(main, ["field \"Font size\"", "button \"Export\"", "button \"Dark Mode\""]);
        assert_eq!(windows["Export PDF"], json!(["button \"Export\""]));
    }
}
