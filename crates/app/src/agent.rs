//! The desktop app as an MCP host (AG-02): `newpub --agent` serves the protocol on stdin/stdout while the window
//! shows the publication, so a person watches an agent work and can take over at any time. The tools and their
//! dispatch live in `newpub-agent`; this file keeps the view in step and protects the person's unsaved work.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use newpub_agent::door::Door;
use newpub_agent::{Host, Hub, Link, ToolResult, Waker};
use newpub_engine::Action;

use crate::text_edit::Caret;
use crate::{Dialog, NewpubApp, hands};

/// The agents' connections: reader threads queue requests and wake the UI, which answers them each frame.
pub struct Live {
    link: Link,
    hub: Hub,
    wake: Waker,
    /// Open to agents that find this window (`newpub-agent window`); `None` with "Let Agents Connect" off.
    door: Option<Door>,
}

const PERSONS_WORK: &str = "the publication has unsaved changes the person made; ask them to save or discard their \
    work first (saving it yourself does not count)";

/// What the app keeps about an agent working in its window.
#[derive(Default)]
pub(crate) struct Guard {
    /// The person changed the publication since they last saved, opened or started one themselves. An agent's
    /// save does not end this: until the person has dealt with their work, nothing may replace it.
    pub(crate) person_work: bool,
    /// Folders the agent may read and write besides the start folder and the publication's own (`--agent-dir`).
    pub(crate) dirs: Vec<PathBuf>,
    /// The caret and its story's text as they were before the agent's actions.
    caret: Option<(Caret, Vec<char>)>,
}

/// `path` without `.` and `..`, its existing part resolved through links, so it can be compared with a folder.
fn resolved(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                // Resolved first: `link/..` is the parent of what the link points at.
                plain = plain.canonicalize().unwrap_or(plain);
                plain.pop();
            }
            c => plain.push(c),
        }
    }
    let mut rest = vec![];
    let mut head = plain.as_path();
    loop {
        if let Ok(real) = head.canonicalize() {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (head.parent(), head.file_name()) {
            (Some(up), Some(name)) => {
                rest.push(name.to_os_string());
                head = up;
            }
            _ => return plain,
        }
    }
}

/// Where position `pos` of `old` is in `new`, when one stretch of the text changed: before the change it stays,
/// after it it moves along, inside it it goes to where the change starts.
fn moved_pos(old: &[char], new: &[char], pos: usize) -> usize {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if pos <= prefix {
        return pos;
    }
    let room = old.len().min(new.len()) - prefix;
    let suffix = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    if pos >= old.len() - suffix { new.len() - (old.len() - pos) } else { prefix }
}

impl Host for NewpubApp {
    fn session(&mut self) -> &mut newpub_engine::Session {
        &mut self.session
    }

    fn has_window(&self) -> bool {
        true
    }

    fn window_start(&mut self, tool: &str, args: &serde_json::Value) -> Result<()> {
        self.job = Some(hands::Job::new(tool, args)?);
        Ok(())
    }

    fn window_result(&mut self) -> Option<ToolResult> {
        self.job_result.take()
    }

    fn before_action(&mut self, name: &str, args: &serde_json::Value) -> Result<()> {
        self.agent_may(name, args)?;
        if self.agent_guard.caret.is_none()
            && let Some(c) = self.caret
        {
            self.agent_guard.caret = Some((c, self.story_chars(c.frame)));
        }
        Ok(())
    }

    /// The person's unsaved work is never replaced behind their back (UI-16): they save or discard it themselves.
    fn before_replace(&mut self) -> Result<()> {
        if self.agent_guard.person_work {
            bail!(PERSONS_WORK);
        }
        if self.session.dirty {
            bail!("the publication has unsaved changes; call newpub_save first");
        }
        Ok(())
    }

    fn after_save(&mut self) {
        self.remember_recent();
    }

    /// A new or opened publication: back to page 1 with nothing selected, as the app's own Open does.
    fn after_replace(&mut self) {
        self.agent_guard.caret = None;
        self.page = 0;
        self.selection.clear();
        self.end_text_edit();
        self.view.reset_transient();
        self.reset_gesture();
        self.thumbs.clear();
        if matches!(self.dialog, Dialog::Picker(_)) {
            self.dialog = Dialog::None;
        }
        if self.session.path.is_some() {
            self.remember_recent();
        }
    }

    /// After an agent changed the document: the person's caret stays at the text it was in (editing ends only when
    /// that text is gone), the page and selection stay valid, and the status bar says what happened.
    fn after_actions(&mut self, summary: &str) {
        self.sync_after_change();
        if let Some((c, old)) = self.agent_guard.caret.take() {
            if self.story_id(c.frame).is_some() && self.selection.contains(&self.holder(c.frame)) {
                let new = self.story_chars(c.frame);
                let (pos, anchor) = (moved_pos(&old, &new, c.pos), moved_pos(&old, &new, c.anchor));
                self.caret = Some(Caret { pos, anchor, ..c });
            } else {
                self.end_text_edit();
            }
        }
        self.status = summary.to_string();
    }
}

impl NewpubApp {
    /// What an agent may not do in the person's window, whichever way it asks.
    fn agent_may(&self, name: &str, args: &serde_json::Value) -> Result<()> {
        if matches!(name, "set_autosave" | "recover_autosave") {
            bail!("{name}: AutoRecover belongs to the person at the window and cannot be changed by an agent");
        }
        for key in ["path", "dir"] {
            // `page`-like numbers and JSON pointers are not files: only strings under these names are.
            if let Some(p) = args.get(key).and_then(|v| v.as_str()) {
                self.check_folder(p)?;
            }
        }
        // The person's file never receives their unfinished edits because an agent saved.
        if name == "save"
            && self.agent_guard.person_work
            && self.session.dirty
            && let (Some(own), Some(p)) = (&self.session.path, args.get("path").and_then(|v| v.as_str()))
            && resolved(own) == resolved(&self.session.base_dir.join(p))
        {
            bail!("the person has unsaved changes of their own in this file; ask them to save it, or save a copy");
        }
        Ok(())
    }

    /// `agent_may` for an action the agent reached through a button or dialog.
    pub(crate) fn agent_may_run(&self, a: &Action) -> Result<()> {
        let args = serde_json::to_value(a)?;
        let name = args["cmd"].as_str().unwrap_or("");
        if newpub_agent::REPLACING.contains(&name) && self.agent_guard.person_work {
            bail!(PERSONS_WORK);
        }
        self.agent_may(name, &args)
    }

    /// True, and says why in the status bar, when an agent at the controls would drop the person's unsaved work.
    pub(crate) fn agent_blocked(&mut self) -> bool {
        let blocked = self.agent_guard.person_work && self.agent_acts();
        if blocked {
            self.status = format!("Error: {PERSONS_WORK}");
        }
        blocked
    }

    /// Lets an agent use files in `dir` too (`--agent-dir`).
    pub fn allow_agent_dir(&mut self, dir: PathBuf) {
        self.agent_guard.dirs.push(dir);
    }

    /// An agent in the window works with files in the folder newpub was started in, the open publication's own
    /// folder, and those the person named with `--agent-dir`.
    fn check_folder(&self, path: &str) -> Result<()> {
        let full = resolved(&self.session.base_dir.join(path));
        let own = self.session.path.as_deref().and_then(Path::parent);
        let base = Some(self.session.base_dir.as_path());
        let roots = self.agent_guard.dirs.iter().map(PathBuf::as_path).chain(own).chain(base);
        if roots.into_iter().any(|r| full.starts_with(resolved(r))) {
            return Ok(());
        }
        bail!(
            "{path} is outside the folders this agent may use (the start folder and the open publication's folder); \
             the person can open a file there themselves, or start newpub with --agent-dir <folder>"
        )
    }

    fn live(&mut self) -> &mut Live {
        self.agent.get_or_insert_with(|| {
            let wake: Waker = Arc::new(Mutex::new(None));
            let (hub, link) = newpub_agent::link(wake.clone());
            Live { link, hub, wake, door: None }
        })
    }

    /// Starts serving MCP on stdin/stdout (the `--agent` flag).
    pub fn attach_agent(&mut self) {
        self.live().hub.serve_stdio();
    }

    /// Lets agents on this computer find and use this window, unless the person turned that off.
    pub fn with_agent_door(mut self) -> NewpubApp {
        // Started from a menu, newpub's own folder means nothing: files are named from where the person's are.
        if let Some(dir) = &self.save_dir {
            self.session.base_dir = dir.clone();
        }
        if self.recent.setting("agents").as_deref() != Some("off") {
            self.set_agent_door(true);
        }
        self
    }

    pub(crate) fn agent_door(&self) -> bool {
        self.agent.as_ref().is_some_and(|l| l.door.is_some())
    }

    pub(crate) fn set_agent_door(&mut self, open: bool) {
        let live = self.live();
        live.door = None;
        if open {
            let config = newpub_agent::config_dir().ok_or_else(|| anyhow::anyhow!("there is no config folder"));
            match config.and_then(|c| Door::open(&c, live.hub.clone())) {
                Ok(door) => live.door = Some(door),
                Err(e) => self.status = format!("Error: agents cannot connect: {e:#}"),
            }
        }
    }

    /// Answers the requests agents queued since the last frame and goes on with what one does in the window. When
    /// a client closes the connection the window stays open with the publication, and the status bar says so.
    pub(crate) fn agent_pump(&mut self, ctx: &egui::Context) {
        self.job_tick(ctx);
        let Some(mut live) = self.agent.take() else { return };
        if let Ok(mut w) = live.wake.lock()
            && w.is_none()
        {
            let c = ctx.clone();
            *w = Some(Box::new(move || c.request_repaint()));
        }
        let pumped = live.link.pump(self);
        self.agent = Some(live);
        if pumped != newpub_agent::Pumped::default() {
            ctx.request_repaint();
        }
        if pumped.closed > 0 {
            self.status = "Agent disconnected".into();
        } else if pumped.opened > 0 && pumped.handled == 0 {
            self.status = "An agent connected to this window".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_follows_its_text() {
        let c = |s: &str| s.chars().collect::<Vec<_>>();
        let (old, before, after) = (c("one two three"), c("zero one two three"), c("one two three four"));
        assert_eq!(moved_pos(&old, &before, 7), 12, "text added before the caret moves it along");
        assert_eq!(moved_pos(&old, &after, 7), 7, "text added after it does not");
        assert_eq!(moved_pos(&c("one, six"), &c("one"), 6), 3, "a caret in deleted text goes to where it was");
        assert_eq!(moved_pos(&old, &c(""), 13), 0);
        assert_eq!(moved_pos(&c("aaa"), &c("aa"), 3), 2);
    }

    #[test]
    fn paths_outside_the_folders_are_refused() {
        let dir = std::env::temp_dir().join(format!("newpub-agent-dirs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let mut session = newpub_engine::Session::bundled();
        session.base_dir = dir.join("in");
        let mut app = NewpubApp::new(session);
        assert!(app.check_folder("new/file.npub").is_ok());
        assert!(app.check_folder("../other/x.txt").is_err());
        assert!(app.check_folder("new/../../other/x.txt").is_err());
        assert!(app.check_folder(&dir.join("other/x.txt").to_string_lossy()).is_err());
        app.allow_agent_dir(dir.join("other"));
        assert!(app.check_folder("../other/x.txt").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
