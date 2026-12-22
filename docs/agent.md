# Using newpub from an AI agent

newpub is fully operable by an AI agent. Everything a person can do in the app is an engine **action**, and
every question is a **query** (ARCHITECTURE.md §4); the journeys drive the program through exactly that
interface. `newpub-agent` puts that interface behind the Model Context Protocol (MCP) and a command line. Both have the same
tools, so an agent uses whichever its client offers: MCP where there is an MCP client, the command line where there
is a shell.

| Way in | Start it | Use it for |
|---|---|---|
| **The open window, over MCP** | `newpub-agent window` | An agent and a person working on the same open publication, with everything in the window in the agent's reach |
| **The open window, from a shell** | `newpub-agent --window <command>` | The same, one call at a time |
| **Files, over MCP** | `newpub-agent` | An agent that builds, edits, checks and exports publications on its own, without a window |
| **Files, from a shell** | `newpub-agent <command> --file x.npub` | Scripts |

The two window ways find the newpub window that is open, and start newpub when none is.

## Connecting an MCP client

The server speaks MCP over stdio (JSON-RPC 2.0, one message per line; protocol revisions 2025-06-18,
2025-03-26 and 2024-11-05). Any MCP client can start it.

`newpub-agent setup` prints the lines below with the right path for the computer it runs on.

Claude Code:

```sh
claude mcp add newpub -- /path/to/newpub-agent window
# or, to work on files without a window:
claude mcp add newpub-files -- /path/to/newpub-agent
```

Claude Desktop and other clients that take a JSON configuration:

```json
{
  "mcpServers": {
    "newpub": { "command": "/path/to/newpub-agent", "args": ["window"] }
  }
}
```

`newpub-agent` ships next to `newpub` in the .deb, the Linux .tar.gz, the macOS app bundle
(`newpub.app/Contents/MacOS/newpub-agent`) and the Windows setup and portable zip; from a checkout,
`cargo build --release` puts both in `target/release/`. Relative paths in tool calls resolve against the server's working directory.
`--bundled-fonts` makes the headless server use only the bundled fonts (deterministic output, as in journeys)
instead of the system's fonts.

## The tools

| Tool | What it does |
|---|---|
| `newpub_reference` | The vocabulary: every action and query with its fields. `search` by word ("link", "table", "export"), `names_only` for the bare list, or nothing for the whole reference. Also served as the resource `newpub://reference`. |
| `newpub_status` | The file, unsaved changes, page size, every page with its objects (id, kind, name, rect, text preview, chain, overflow), undo availability, and warnings (overflowing stories, missing fonts). |
| `newpub_action` | One action by name with its fields, e.g. `add_text_frame`, `insert_text`, `format_chars`, `link_frames`, `insert_picture`, `apply_para_style`, `undo`. Returns the ids it created. Every action is one undo step. |
| `newpub_actions` | Several actions in order as **one undo step**; stops at the first failure and says which. An unknown action name rejects the whole batch before anything runs. |
| `newpub_query` | One query by name, e.g. `story_text`, `frame_lines` (measured line positions), `overflow`, `page_objects`, `object`, `document`, `find`, `accessibility_check`, `missing_fonts`, `builtin_templates`. |
| `newpub_render_page` | A PNG of a page (0-based) at up to 300 dpi, returned as an image so the agent can look at its work. |
| `newpub_new` | A new publication from a built-in template (`newsletter`, `flyer`, `bulletin`, `booklet`, …) or blank with a page size. |
| `newpub_open` | Opens `.newspub` / `.npub`, imports Microsoft Publisher `.pub`, or converts a predecessor NewsPub file. |
| `newpub_save` | Saves as `.newspub` (to the opened file when no path is given). |
| `newpub_export_pdf` | PDF export: plain, PDF/X-4 or PDF/UA-1, a page subset, a saddle-stitched booklet, bleed and crop marks. Other exports (PNG, JPEG, HTML, EPUB, XPS, Pack and Go) are actions. |
| `newpub_window_view` | Window only. The page, selection, zoom, tool and status bar message, and every button, field, list and menu entry by name with its value and state; `search` narrows it, `screenshot` adds a picture. |
| `newpub_window_use` | Window only. Clicks, types, fills, drags and presses keys as a person does, in one or more steps. |

Tool failures come back as results with `isError: true` and a message that names the `newpub_reference`
search to run, so the agent can read them and try again (only an unknown tool name is a protocol error).
Every tool's `structuredContent` is a JSON object; a query whose answer is a number, string or list returns
it as `{"result": …}`. A tool that would replace a file that already exists (other than the open publication's
own) fails unless it is called with `"overwrite": true`; on the command line the file named is always written.
`newpub_action` does not take `begin_group` or `end_group`; `newpub_actions` is one undo step. `newpub_actions` refuses, up front, a batch that contains `undo`, `redo`,
`begin_group`, `end_group` or an action that replaces the publication, unless `undo_group` is false.

Conventions the agent needs: geometry is in points (72 per inch) from the page's top-left corner, y down;
any length also accepts a string with a unit (`"2in"`, `"50mm"`, `"12pt"`); pages are numbered from 0; text
positions are char indexes into a story, with `\n` between paragraphs. The MCP `instructions` field says
the same, so a client's model starts with it.

### A worked session

```text
newpub_new        {template: "newsletter"}
newpub_status     {}                                   → pages, objects, warnings
newpub_reference  {search: "text"}                     → insert_text, type_text, format_chars, …
newpub_actions    {actions: [
                    {action: "insert_text",  args: {target: 12, text: "Spring fair …"}},
                    {action: "format_chars", args: {target: 12, start: 0, end: 11, attrs: {bold: true}}}]}
newpub_query      {query: "overflow", args: {target: 12}}
newpub_action     {action: "autoflow", args: {frame: 12}}
newpub_render_page {page: 0, dpi: 96}                  → the agent looks at the page
newpub_save       {path: "spring.newspub"}
newpub_export_pdf {path: "spring.pdf", standard: "pdf_ua1"}
```

## Working in the open window

Every change shows in the window at once and the status bar says what the agent did ("Agent: insert_text"). The
person can select, type, undo (the agent's batches are single undo steps) and save as usual; the agent sees those
changes in its next `newpub_status`. The person's caret stays with the text it is in when the agent changes that
text around it, and the current page and selection stay valid when the agent deletes things.

Document changes are quickest with `newpub_action`. For everything that is only in the window (dialogs, printing,
zoom, panels, showing the person something) there is `newpub_window_use`, which works any control by the name
`newpub_window_view` lists it under:

```text
newpub_window_use {steps: [
    {click: "Text Box"},
    {drag: [["1in", "1in"], ["6in", "3in"]]},          page points, or lengths with a unit
    {type: "Order of service\nWelcome"}]}
newpub_window_use {steps: [
    {key: "P", command: true},                         Ctrl+P, Cmd+P on a Mac
    {fill: "Pages", text: "1-2"},
    {click: "Send to Printer"}], screenshot: true}
```

A step has one of `page`, `select`, `click`, `fill`, `type`, `key`, `drag`, `scroll` and `hover`; the options are
`text`, `button: "right"`, `double`, `nth`, `shift`, `command` and `alt`. The answer lists the controls of open
dialogs and windows and those that have just appeared. A step that cannot be done stops the rest and says which
one it was and what is there instead. Before it clicks or types, the agent waits until the person has left the
keyboard and mouse alone for a second.

### Who can connect

An open window listens on this computer only (a loopback port), and only for programs that send its key: a random
number, new each time, in a file in newpub's config folder that only the user can read. View › Let Agents Connect
turns this off for good, ends the connections there are, and turns it on again.

`newpub --agent` is the other direction: an MCP client starts the window itself and speaks to it on stdin and
stdout. That window listens for no one else.

### What an agent may not do

The person's unsaved work is safe: while the publication has changes the person has not saved, `newpub_new`,
`newpub_open` and any action that replaces the publication (`new_document`, `open`, `import_pub`,
`new_from_builtin`, …) are refused, and so is saving over the person's own file. Only the person can end that, by
saving or discarding their work; an agent that saves a copy does not. The same holds when the agent clicks its way
there: New, "Don't Save" and Save do nothing and the status bar says why. `set_autosave` and `recover_autosave` are
refused in the window, because AutoRecover is the person's. The Browse… buttons open the system's file dialog,
which is the person's too: an agent types the path into the field.

An agent in the window reads and writes files in three places: the start folder (where newpub saves by default, or
with `--agent` the folder it was started in), the folder of the open publication, and folders named with
`--agent-dir <folder>` (repeatable). `newpub_status` reports the start folder as `folder`; relative paths start there.

```sh
newpub --agent-dir ~/Pictures/church
```

These rules keep an agent from working against the person by accident. They are no wall around a program that
already runs as the same user.

When a client disconnects, the window stays open with the publication and the status bar says "Agent disconnected".
With `newpub --agent`, an MCP client that kills its server on exit closes the window with it, so save before the
session ends.

The app's own diagnostics go to stderr, so stdout stays a clean protocol stream. On Windows the release
build is a windowed program: started by an MCP client it inherits the client's pipes, but typed into a
console `newpub --agent` has no stdin to read.

## Command line

```sh
newpub-agent status --file spring.newspub
newpub-agent query  --file spring.newspub '{"q": "story_text", "target": 12}'
newpub-agent exec   --file spring.newspub --save \
    '{"cmd": "insert_text", "target": 12, "text": "Hello"}' \
    export_pdf '{"path": "spring.pdf"}'
newpub-agent render --file spring.newspub --page 0 --dpi 150 --out page-1.png
newpub-agent reference link
newpub-agent tools                                  # every tool and what it takes

# the open window; any tool by its name
newpub-agent --window status
newpub-agent --window exec insert_text '{"target": 12, "text": "Hello"}'
newpub-agent --window call newpub_window_use '{"steps": [{"click": "Print"}]}'
newpub-agent --window call --image window.png newpub_window_view '{"screenshot": true}'
```

`exec` takes actions as JSON objects with a `cmd` field, or as a name followed by its fields; `--save`
writes back to `--file`, `--save=other.newspub` elsewhere (the `=` is required, so a following action is
never taken as the path). A failing tool prints its message to stderr and ends with exit status 1.

## Keeping the reference honest

`docs/agent-reference.md` is generated from the Rust sources by `tools/agent/reference.py` and embedded in
the binary. CI fails when it is out of date, so run the script after changing `Command`, `SessionAction` or
`Query`. The journeys J-AG-001 (headless), UI-AG-001 (the app as host) and UI-AG-002 (the window tools) cover the tools; the crate's
`tests/stdio.rs` drives the real binary over a pipe.
