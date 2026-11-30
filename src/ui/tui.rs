use anyhow::{Context as _, bail};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use kern_core::{Context, Result};
use ratatui::{Terminal, backend::CrosstermBackend};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
#[path = "tui_view.rs"]
mod view;
use view::draw;
const PAGES: [&str; 7] = [
    "Dashboard",
    "Store",
    "Installed",
    "Updates",
    "Repositories",
    "Activity",
    "Settings",
];

struct Screen {
    term: Terminal<CrosstermBackend<io::Stdout>>,
    active: bool,
}
impl Screen {
    fn new() -> Result<Self> {
        let mut s = Self {
            term: Terminal::new(CrosstermBackend::new(io::stdout()))?,
            active: false,
        };
        s.enter()?;
        Ok(s)
    }
    fn enter(&mut self) -> Result<()> {
        enable_raw_mode()?;
        self.active = true;
        execute!(self.term.backend_mut(), EnterAlternateScreen)?;
        self.term.clear()?;
        Ok(())
    }
    fn leave(&mut self) {
        if self.active {
            let _ = disable_raw_mode();
            let _ = execute!(self.term.backend_mut(), LeaveAlternateScreen);
            let _ = self.term.show_cursor();
            self.active = false
        }
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        self.leave();
    }
}

#[derive(Clone)]
enum Act {
    Inspect,
    Search,
    Filter,
    Install,
    Track,
    Pin,
    Unpin,
    Rollback,
    Uninstall,
    Purge,
    PurgeRetained,
    Update,
    UpdateAll,
    UpdateMarked,
    Run,
    Expose,
    Unexpose,
    Add,
    Refresh,
    Enable,
    Disable,
    Rename,
    Remove,
    Doctor,
    Configure(&'static str, &'static str, &'static str),
    Collect,
    Help,
}
impl Act {
    fn label(&self) -> &'static str {
        match self {
            Self::Inspect => "Package details",
            Self::Search => "Search",
            Self::Filter => "Filter catalog",
            Self::Install => "Install",
            Self::Track => "Change tracking",
            Self::Pin => "Pin active revision",
            Self::Unpin => "Unpin",
            Self::Rollback => "Rollback",
            Self::Uninstall => "Uninstall",
            Self::Purge => "Uninstall and purge",
            Self::PurgeRetained => "Purge retained data by package ID",
            Self::Update => "Update selected package",
            Self::UpdateAll => "Update all",
            Self::UpdateMarked => "Update marked packages",
            Self::Run => "Run default command",
            Self::Expose => "Expose command",
            Self::Unexpose => "Remove exported command",
            Self::Add => "Add repository",
            Self::Refresh => "Refresh catalog",
            Self::Enable => "Enable repository",
            Self::Disable => "Disable repository",
            Self::Rename => "Rename repository",
            Self::Remove => "Remove repository",
            Self::Doctor => "Diagnostics",
            Self::Configure(_, name, _) => name,
            Self::Collect => "Garbage collect",
            Self::Help => "Keyboard help",
        }
    }
}
struct Field {
    key: &'static str,
    label: &'static str,
    value: String,
}
impl Field {
    fn new(key: &'static str, label: &'static str, initial: &str) -> Self {
        Self {
            key,
            label,
            value: initial.into(),
        }
    }
}
#[derive(Clone, Copy, Default)]
struct PlanOptions {
    offline: bool,
    rewind: bool,
    yanked: bool,
}
impl PlanOptions {
    fn supports_rewind(method: &str, target: &Value) -> bool {
        target["branch"].is_string() || method == "packages.update"
    }
    fn params(self, method: &str, target: &Value) -> Value {
        let mut p = target.clone();
        if self.offline {
            p["offline"] = json!(true);
        }
        if self.yanked && method == "packages.update" {
            p["allow_yanked"] = json!(true);
        }
        if self.rewind && Self::supports_rewind(method, target) {
            p["allow_rewind"] = json!(true);
        }
        p
    }
}
enum Dialog {
    None,
    Actions {
        items: Vec<Act>,
        at: usize,
    },
    Form {
        action: Act,
        fields: Vec<Field>,
        at: usize,
    },
    Choose {
        title: String,
        choices: Vec<(String, Value)>,
        at: usize,
        method: String,
        options: PlanOptions,
    },
    Confirm {
        plan: Value,
        needed: Vec<String>,
        approved: Vec<String>,
        offset: u16,
    },
    Details {
        title: String,
        value: String,
        offset: u16,
    },
}
enum Answer {
    Rows(u64, Vec<Value>, Option<String>),
    Detail(String, String),
    Plan(Value),
    Choices(String, String, Vec<(String, Value)>),
    Accepted(String),
    Progress(String, String),
    Notice(String),
    Done(Value),
    Failure(String),
    QueryFailed(u64, String),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadState {
    Initial,
    Ready,
    Refreshing,
}
struct App {
    page: usize,
    row: usize,
    focus: bool,
    rows: Vec<Value>,
    cursors: Vec<String>,
    next_cursor: Option<String>,
    dialog: Dialog,
    status: String,
    generation: u64,
    read_state: ReadState,
    busy: bool,
    op: Option<String>,
    search: String,
    repo: String,
    tag: String,
    category: String,
    marked: BTreeSet<String>,
    queue: Vec<String>,
    tx: Sender<Answer>,
    rx: Receiver<Answer>,
    last_refresh: Instant,
    last_poll: Instant,
    discard_plan: bool,
    scroll: u16,
}
fn entries(v: Value) -> Vec<Value> {
    v["items"].as_array().cloned().unwrap_or_default()
}
fn all_pages(ctx: &Context, method: &str, p: &Value) -> Result<Value> {
    let mut params = p.clone();
    let mut output = ctx.query(method, &params)?;
    while let Some(cursor) = output["next_cursor"].as_str() {
        params["cursor"] = json!(cursor);
        let mut page = ctx.query(method, &params)?;
        output["items"]
            .as_array_mut()
            .context("missing list items")?
            .append(page["items"].as_array_mut().context("missing list items")?);
        output["next_cursor"] = page["next_cursor"].take();
    }
    Ok(output)
}

fn dashboard(ctx: &Context) -> Result<Vec<Value>> {
    let mut summary = Vec::new();
    let mut warnings = Vec::new();
    for (label, method) in [
        ("Installed", "packages.list"),
        ("Updates", "updates.list"),
        ("Repositories", "repositories.list"),
        ("Recent activity", "operations.list"),
    ] {
        let mut items = if method == "operations.list" {
            entries(ctx.query(method, &json!({"limit":5}))?)
        } else {
            entries(all_pages(ctx, method, &json!({}))?)
        };
        for item in &items {
            let warning = match method {
                "packages.list" => item["missing_dependencies"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .map(|deps| {
                        format!(
                            "{} requires {}. Install the missing commands and run kern doctor {}.",
                            name(item),
                            deps.iter().map(inline).collect::<Vec<_>>().join(", "),
                            name(item)
                        )
                    }),
                "repositories.list" if !item["error"].is_null() => Some(format!(
                    "{} · {}. Check the source with kern repo doctor {}, then refresh.",
                    name(item),
                    info(&item["error"]),
                    name(item)
                )),
                "updates.list" if !item["error"].is_null() => {
                    Some(format!("{} · {}", name(item), info(&item["error"])))
                }
                _ => None,
            };
            if let Some(message) = warning {
                warnings.push(json!({"message":message}));
            }
        }
        if method == "updates.list" {
            items.retain(|v| v["update_available"] == true);
        }
        if method == "operations.list" {
            items.truncate(5);
        }
        summary.push(json!({"label":label,"count":items.len(),"items":items}));
    }
    if !warnings.is_empty() {
        summary.insert(
            0,
            json!({"label":"Warnings","count":warnings.len(),"items":warnings}),
        );
    }
    Ok(summary)
}
fn name(v: &Value) -> String {
    ["id", "alias", "name", "label", "operation_id", "key"]
        .iter()
        .find_map(|k| v[*k].as_str())
        .map(super::safe)
        .unwrap_or_else(|| super::text(v))
}
fn inline(v: &Value) -> String {
    super::safe(v.as_str().unwrap_or("")).replace('\n', " ")
}
fn info(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return super::safe(s);
    }
    let mut lines = Vec::new();
    describe("", v, &mut lines);
    lines.join("\n")
}
fn describe(label: &str, v: &Value, lines: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            if !label.is_empty() {
                lines.push(format!("{}:", super::safe(label)))
            }
            for (k, v) in o {
                describe(k, v, lines);
            }
        }
        Value::Array(a) if a.iter().all(|x| x.is_string()) => lines.push(format!(
            "{label}  {}",
            a.iter().map(inline).collect::<Vec<_>>().join(" · ")
        )),
        Value::Array(a) => {
            if !label.is_empty() {
                lines.push(super::safe(label))
            }
            for v in a {
                describe("", v, lines);
            }
        }
        Value::Null => {}
        _ => lines.push(format!("{}  {}", super::safe(label), super::text(v))),
    }
}
const SHORTCUTS: &str = "← → or 1–7   Navigate pages
Tab / Shift+Tab   Change focus
↑ ↓ or j k   Select or scroll
Enter or a   Open actions
/   Search Store
d   Inspect selected package
Space   Mark an update
r   Plan a catalog refresh
[ / ]   Previous / next result page
c   Request cancellation
Esc   Close dialog
q   Quit";

fn tracking_choices(versions: &Value) -> Vec<(String, Value)> {
    let mut choices = Vec::new();
    let releases = versions["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for distribution in ["git", "artifact"] {
        let eligible = releases
            .iter()
            .filter(|release| match distribution {
                "git" => release["git_source"] == true,
                _ => release["artifacts"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty()),
            })
            .collect::<Vec<_>>();
        if eligible.is_empty() {
            continue;
        }
        choices.push((
            format!("Latest release · {distribution}"),
            json!({"release":true,"distribution":distribution}),
        ));
        choices.push((
            format!("Latest including prereleases · {distribution}"),
            json!({"release":true,"distribution":distribution,"prerelease":true}),
        ));
        for release in eligible {
            let Some(version) = release["version"].as_str() else {
                continue;
            };
            let mut p = json!({"version":version,"distribution":distribution});
            let label = if release["yanked"] == true {
                p["allow_yanked"] = json!(true);
                format!("Version {version} · {distribution} (yanked)")
            } else {
                format!("Version {version} · {distribution}")
            };
            choices.push((label, p));
        }
    }
    for branch in versions["branches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        choices.push((format!("Branch {branch} · git"), json!({"branch":branch})));
    }
    choices
}
impl App {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            page: 0,
            row: 0,
            focus: false,
            rows: vec![],
            cursors: vec![],
            next_cursor: None,
            dialog: Dialog::None,
            status: "Reading local state".into(),
            generation: 0,
            read_state: ReadState::Initial,
            busy: false,
            op: None,
            search: String::new(),
            repo: String::new(),
            tag: String::new(),
            category: String::new(),
            marked: BTreeSet::new(),
            queue: vec![],
            tx,
            rx,
            last_refresh: Instant::now(),
            last_poll: Instant::now(),
            discard_plan: false,
            scroll: 0,
        }
    }
    fn job(&mut self, msg: &str, f: impl FnOnce(&Context) -> Result<Answer> + Send + 'static) {
        let tx = self.tx.clone();
        self.busy = true;
        self.status = msg.into();
        std::thread::spawn(move || {
            let answer = Context::open().and_then(|ctx| f(&ctx)).unwrap_or_else(|e| {
                Answer::Failure(format!(
                    "{} · {}",
                    kern_core::error_code(&e),
                    super::safe(&e.to_string())
                ))
            });
            let _ = tx.send(answer);
        });
    }
    fn refresh(&mut self) {
        self.generation += 1;
        let generation = self.generation;
        if self.read_state == ReadState::Ready {
            self.read_state = ReadState::Refreshing;
        }
        self.last_refresh = Instant::now();
        let page = self.page;
        let mut filters = json!({"limit":25});
        if let Some(cursor) = self.cursors.last() {
            filters["cursor"] = json!(cursor);
        }
        if page == 1 {
            filters["query"] = json!(self.search);
        }
        for (k, v) in [
            ("repo", &self.repo),
            ("tag", &self.tag),
            ("category", &self.category),
        ] {
            if page == 1 && !v.is_empty() {
                filters[k] = json!(v)
            }
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let data = Context::open().and_then(|ctx| -> Result<_> {
                let v = match page {
                    0 => return Ok((dashboard(&ctx)?, None)),
                    1 => ctx.query("packages.search", &filters)?,
                    2 => ctx.query("packages.list", &filters)?,
                    3 => ctx.query("updates.list", &filters)?,
                    4 => ctx.query("repositories.list", &filters)?,
                    5 => ctx.query("operations.list", &filters)?,
                    _ => {
                        let config = ctx.query("config.get", &json!({}))?;
                        return Ok((
                            vec![
                                json!({"label":"Paths","paths":config["paths"]}),
                                json!({"label":"Settings","settings":config["settings"]}),
                            ],
                            None,
                        ));
                    }
                };
                let next = v["next_cursor"].as_str().map(str::to_owned);
                Ok((entries(v), next))
            });
            let _ = tx.send(match data {
                Ok((v, next)) => Answer::Rows(generation, v, next),
                Err(e) => Answer::QueryFailed(generation, e.to_string()),
            });
        });
    }
    fn page(&mut self, page: usize) {
        self.cursors.clear();
        self.next_cursor = None;
        self.page = page;
        self.row = 0;
        self.scroll = 0;
        self.focus = false;
        self.rows.clear();
        self.read_state = ReadState::Initial;
        self.dialog = Dialog::None;
        self.status.clear();
        self.refresh()
    }
    fn apply_plan(&mut self, id: String, approvals: Vec<String>) {
        let sender = self.tx.clone();
        self.job("Applying reviewed plan", move |ctx| {
            let accepted = ctx.start_apply(&id, &approvals)?;
            let op = accepted["operation_id"]
                .as_str()
                .context("operation ID missing")?;
            let _ = sender.send(Answer::Accepted(op.into()));
            Ok(Answer::Done(ctx.finish_apply(op)?))
        });
    }
    fn plan(&mut self, method: &str, p: Value) {
        self.dialog = Dialog::None;
        let method = method.to_owned();
        self.discard_plan = false;
        self.job("Preparing plan", move |ctx| {
            Ok(Answer::Plan(ctx.plan(&method, &p)?))
        });
    }
    fn query(&mut self, method: &str, p: Value, title: &str) {
        self.dialog = Dialog::None;
        let method = method.to_owned();
        let title = title.to_owned();
        self.job("Reading details", move |ctx| {
            Ok(Answer::Detail(title, info(&ctx.query(&method, &p)?)))
        });
    }
    fn process(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Answer::Rows(id, rows, next) if id == self.generation => {
                    self.next_cursor = next;
                    let selected = self.rows.get(self.row).map(name);
                    self.rows = rows;
                    self.row = selected
                        .and_then(|v| self.rows.iter().position(|r| name(r) == v))
                        .unwrap_or(self.row.min(self.rows.len().saturating_sub(1)));
                    self.read_state = ReadState::Ready;
                    if self.status == "Reading local state" {
                        self.status.clear()
                    }
                }
                Answer::QueryFailed(id, e) if id == self.generation => {
                    self.read_state = ReadState::Ready;
                    self.status = super::safe(&e);
                }
                Answer::QueryFailed(..) | Answer::Rows(..) => {}
                Answer::Detail(title, value) => {
                    self.busy = false;
                    self.status.clear();
                    self.dialog = Dialog::Details {
                        title,
                        value,
                        offset: 0,
                    };
                }
                Answer::Plan(_) if self.discard_plan => {
                    self.busy = false;
                    self.discard_plan = false;
                    self.status = "Plan cancelled before application".into();
                }
                Answer::Plan(plan) => {
                    self.busy = false;
                    self.status.clear();
                    let needed = plan["required_approvals"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    self.dialog = Dialog::Confirm {
                        plan,
                        needed,
                        approved: vec![],
                        offset: 0,
                    };
                }
                Answer::Choices(method, id, choices) => {
                    self.busy = false;
                    self.status.clear();
                    self.dialog = Dialog::Choose {
                        title: format!("Tracking · {id}"),
                        choices: choices
                            .into_iter()
                            .map(|(label, mut p)| {
                                p["id"] = json!(id);
                                (label, p)
                            })
                            .collect(),
                        at: 0,
                        method,
                        options: PlanOptions::default(),
                    };
                }
                Answer::Accepted(op) => {
                    self.status = "Operation queued".into();
                    self.op = Some(op);
                }
                Answer::Progress(id, phase) => {
                    if self.op.as_ref() == Some(&id) {
                        self.status = format!("Operation {phase}");
                    }
                }
                Answer::Notice(msg) => self.status = msg,
                Answer::Done(out) => {
                    self.busy = false;
                    self.op = None;
                    self.status = format!(
                        "{} · {}",
                        inline(&out["status"]),
                        inline(&out["operation_id"])
                    );
                    self.refresh();
                    if out["status"] == "succeeded" {
                        if let Some(next) = self.queue.pop() {
                            self.update_choice(json!({"id":next}));
                        }
                    } else {
                        self.queue.clear();
                    }
                }
                Answer::Failure(e) => {
                    self.busy = false;
                    self.op = None;
                    self.queue.clear();
                    self.status = e;
                }
            }
        }
    }
    fn update_choice(&mut self, target: Value) {
        let label = target["id"]
            .as_str()
            .unwrap_or("All installed packages")
            .to_owned();
        self.dialog = Dialog::Choose {
            title: "Update options".into(),
            choices: vec![(label, target)],
            at: 0,
            method: "packages.update".into(),
            options: PlanOptions::default(),
        };
    }
    fn actions(&self) -> Vec<Act> {
        use Act::*;
        match self.page {
            0 => vec![Doctor, Help],
            1 => vec![Inspect, Install, Search, Filter],
            2 => vec![
                Inspect,
                Run,
                Track,
                Update,
                Pin,
                Unpin,
                Rollback,
                Expose,
                Unexpose,
                Uninstall,
                Purge,
                PurgeRetained,
            ],
            3 => vec![Inspect, Update, UpdateMarked, UpdateAll, Refresh],
            4 => vec![Add, Refresh, Doctor, Enable, Disable, Rename, Remove],
            5 => vec![Doctor, Collect],
            _ => vec![
                Configure(
                    "manager.retain_previous_revisions",
                    "Revision retention",
                    "Previous revisions to retain (minimum 2)",
                ),
                Configure("network.timeout_seconds", "Network timeout", "Seconds"),
                Configure(
                    "limits.max_artifact_bytes",
                    "Archive download limit",
                    "Maximum compressed bytes",
                ),
                Configure(
                    "limits.max_payload_bytes",
                    "Payload size limit",
                    "Maximum extracted bytes",
                ),
                Configure(
                    "limits.max_package_files",
                    "Package file limit",
                    "Maximum number of files",
                ),
                Help,
            ],
        }
    }
    fn form(&mut self, action: Act, fields: Vec<Field>) {
        self.dialog = Dialog::Form {
            action,
            fields,
            at: 0,
        }
    }
    fn act(&mut self, action: Act, screen: &mut Screen) -> Result<()> {
        use Act::*;
        if self.busy {
            self.status = "An operation is already running".into();
            return Ok(());
        }
        self.dialog = Dialog::None;
        let item = self.rows.get(self.row).cloned().unwrap_or_default();
        let id = name(&item);
        let alias = item["alias"].as_str().unwrap_or("").to_owned();
        if item.is_null()
            && matches!(
                action,
                Inspect
                    | Install
                    | Run
                    | Track
                    | Update
                    | Pin
                    | Unpin
                    | Rollback
                    | Expose
                    | Uninstall
                    | Purge
                    | Enable
                    | Disable
                    | Rename
                    | Remove
            )
        {
            self.status = "Select an item first".into();
            return Ok(());
        }
        match action {
            Search => self.form(action, vec![
                Field::new("query","Search name, description or tag", &self.search)
            ]),
            Filter => self.form(action, vec![
                Field::new("repo","Repository alias", &self.repo),
                Field::new("tag","Tag", &self.tag),
                Field::new("category","Category", &self.category)
            ]),
            Add => self.form(action, vec![
                Field::new("alias","Local alias",""),
                Field::new("url","Repository URL or local path",""),
                Field::new("auth","Git authentication (local, public, ssh, gh)","local"),
                Field::new("catalog_branch","Catalog branch","main"),
                Field::new("asset_auth","Asset authentication (gh or leave empty)",""),
            ]),
            Rename => self.form(action, vec![Field::new("new_alias","New alias","")]),
            Expose => self.form(action, vec![
                Field::new("command","Command ID (empty for default)",""),
                Field::new("as","Launcher name (empty for default)",""),
            ]),
            Unexpose => self.form(action, vec![Field::new("name","Exported launcher name","")]),
            Configure(key, _, label) => {
                let (group, setting) = key.split_once('.').unwrap();
                let current = self.rows.iter().find_map(|r|r["settings"][group][setting].as_u64())
                    .map(|s|s.to_string()).unwrap_or_default();
                self.form(action, vec![Field::new("value", label, &current)]);
            }
            Help => self.dialog = Dialog::Details {
                title: "Keyboard help".into(),
                value: SHORTCUTS.into(),
                offset: 0,
            },
            Inspect => self.job("Reading package details", move |ctx| {
                let p = json!({"id": id});
                let mut package = ctx.query("packages.info", &p)?;
                let readme = package.as_object_mut().and_then(|o| o.remove("readme")).unwrap_or_default();
                let mut out = readme.as_str().map(|text| format!("{}\n\n",super::safe(text))).unwrap_or_default();
                out.push_str(&info(&package));
                out.push_str("\n\nDeclared permissions are informational. The process runs with your user privileges.");
                for (title,method) in [("Versions","packages.versions"),("Activation history","packages.history")] {
                    if let Ok(data) = all_pages(ctx,method,&p) {
                        out.push_str(&format!("\n\n{title}\n{}", info(&data)));
                    }
                }
                Ok(Answer::Detail(id, out))
            }),
            Install | Track => {
                let method = if matches!(action, Install) { "packages.install" } else { "packages.track" };
                self.job("Reading tracking choices", move |ctx| {
                    let data = all_pages(ctx,"packages.versions", &json!({"id": id}))?;
                    let choices = tracking_choices(&data);
                    if choices.is_empty() { bail!("No published tracking choice available") }
                    Ok(Answer::Choices(method.into(), id, choices))
                });
            }
            Run => {
                screen.leave();
                let result = Context::open().and_then(|ctx| ctx.run(&id, None, &[]));
                screen.enter()?;
                self.status = match result {
                    Ok(code) => format!("{id} exited with {code}"),
                    Err(e) => super::safe(&e.to_string()),
                };
            }
            Refresh => {
                let target = if self.page == 4 && !alias.is_empty() {
                    json!({"alias":alias})
                } else {
                    json!({"all":true})
                };
                self.plan("repositories.refresh",target);
            }
            Doctor if self.page==4 && !alias.is_empty() => {
                self.query("repositories.doctor",json!({"alias":alias}),"Repository diagnostics")
            }
            Doctor => self.query("system.doctor",json!({}),"Diagnostics"),
            Collect => self.plan("system.gc",json!({})),
            UpdateAll => self.update_choice(json!({"all":true})),
            UpdateMarked => {
                self.queue = self.marked.iter().rev().cloned().collect();
                if let Some(next) = self.queue.pop() {
                    self.update_choice(json!({"id":next}));
                } else {
                    self.status = "Use Space to mark packages".into();
                }
            }
            Enable => self.plan("repositories.enable",json!({"alias":alias})),
            Disable => self.plan("repositories.disable",json!({"alias":alias})),
            Remove => self.plan("repositories.remove",json!({"alias":alias})),
            Uninstall => self.plan("packages.uninstall",json!({"id":id})),
            PurgeRetained => self.form(action,vec![Field::new("id","Package ID with retained data","")]),
            Purge => self.plan("packages.uninstall",json!({"id":id,"purge":true})),
            Update => self.update_choice(json!({"id":id})),
            Pin => self.plan("packages.pin",json!({"id":id})),
            Unpin => self.plan("packages.unpin",json!({"id":id})),
            Rollback => self.plan("packages.rollback",json!({"id":id})),
        }
        Ok(())
    }
    fn submit(&mut self, action: Act, fields: Vec<Field>) {
        let mut p = json!({});
        for f in fields {
            if !f.value.is_empty() {
                p[f.key] = json!(f.value)
            }
        }
        let row = self.rows.get(self.row);
        match action {
            Act::Search => {
                self.search = p["query"].as_str().unwrap_or("").into();
                self.page(1)
            }
            Act::Filter => {
                self.repo = inline(&p["repo"]);
                self.tag = inline(&p["tag"]);
                self.category = inline(&p["category"]);
                self.page(1)
            }
            Act::Add => self.plan("repositories.add", p),
            Act::Rename => {
                p["alias"] = row.map(|r| r["alias"].clone()).unwrap_or_default();
                self.plan("repositories.rename", p)
            }
            Act::Expose => {
                p["id"] = row.map(name).map(Value::from).unwrap_or_default();
                self.plan("shims.expose", p)
            }
            Act::PurgeRetained => {
                p["purge"] = json!(true);
                self.plan("packages.uninstall", p)
            }
            Act::Unexpose => self.plan("shims.unexpose", p),
            Act::Configure(key, _, _) => {
                p["key"] = json!(key);
                self.plan("config.set", p)
            }
            _ => {}
        }
    }
    fn poll_operation(&mut self) {
        let Some(id) = self.op.clone() else { return };
        if self.last_poll.elapsed() < Duration::from_millis(750) {
            return;
        }
        self.last_poll = Instant::now();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if let Ok(state) = Context::open()
                .and_then(|ctx| ctx.query("operations.status", &json!({"operation_id":id})))
            {
                let _ = tx.send(Answer::Progress(id, inline(&state["phase"])));
            }
        });
    }
    fn cancel(&mut self) {
        if let Some(id) = self.op.clone() {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let msg = match Context::open()
                    .and_then(|ctx| ctx.query("operations.cancel", &json!({"operation_id":id})))
                {
                    Ok(_) => "Cancellation accepted".to_owned(),
                    Err(e) => super::safe(&e.to_string()),
                };
                let _ = tx.send(Answer::Notice(msg));
            });
        } else if self.busy && self.status == "Preparing plan" {
            self.discard_plan = true;
            self.queue.clear();
            self.status = "Cancelling plan review".into();
        } else {
            self.status = "No cancellable operation".into();
        }
    }
    fn key(&mut self, k: KeyEvent, screen: &mut Screen) -> Result<bool> {
        if k.kind == KeyEventKind::Release {
            return Ok(true);
        }
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            return Ok(false);
        }
        if k.code == KeyCode::Esc {
            self.dialog = Dialog::None;
            self.queue.clear();
            return Ok(true);
        }
        let dir = match k.code {
            KeyCode::Up | KeyCode::Char('k') => -1,
            KeyCode::Down | KeyCode::Char('j') => 1,
            _ => 0,
        };
        match &mut self.dialog {
            Dialog::Actions { items, at } => {
                if dir != 0 {
                    *at = at
                        .saturating_add_signed(dir)
                        .min(items.len().saturating_sub(1));
                }
                if k.code == KeyCode::Enter {
                    let a = items[*at].clone();
                    self.act(a, screen)?;
                }
                return Ok(true);
            }
            Dialog::Choose {
                choices,
                at,
                method,
                options,
                ..
            } => {
                if dir != 0 {
                    *at = at
                        .saturating_add_signed(dir)
                        .min(choices.len().saturating_sub(1));
                }
                if k.code == KeyCode::Char('o') {
                    options.offline = !options.offline;
                }
                if k.code == KeyCode::Char('y') && method == "packages.update" {
                    options.yanked = !options.yanked;
                }
                if k.code == KeyCode::Char('w')
                    && PlanOptions::supports_rewind(method, &choices[*at].1)
                {
                    options.rewind = !options.rewind;
                }
                if k.code == KeyCode::Enter {
                    let p = options.params(method, &choices[*at].1);
                    let method = method.clone();
                    self.plan(&method, p);
                }
                return Ok(true);
            }
            Dialog::Form { fields, at, .. } => {
                match k.code {
                    KeyCode::Tab | KeyCode::Down => *at = (*at + 1) % fields.len(),
                    KeyCode::BackTab | KeyCode::Up => *at = (*at + fields.len() - 1) % fields.len(),
                    KeyCode::Backspace => {
                        fields[*at].value.pop();
                    }
                    KeyCode::Char(c) if !c.is_control() && fields[*at].value.len() < 4096 => {
                        fields[*at].value.push(c)
                    }
                    KeyCode::Enter if *at + 1 < fields.len() => *at += 1,
                    KeyCode::Enter => {
                        if let Dialog::Form { action, fields, .. } =
                            std::mem::replace(&mut self.dialog, Dialog::None)
                        {
                            self.submit(action, fields)
                        }
                    }
                    _ => {}
                };
                return Ok(true);
            }
            Dialog::Confirm {
                plan,
                needed,
                approved,
                offset,
            } => {
                if dir != 0 {
                    *offset = offset.saturating_add_signed(dir as i16)
                }
                if k.code == KeyCode::Char('y') {
                    if let Some(next) = needed.get(approved.len()) {
                        approved.push(next.clone())
                    } else {
                        let id = inline(&plan["plan_id"]);
                        let a = approved.clone();
                        self.dialog = Dialog::None;
                        self.apply_plan(id, a);
                    }
                }
                return Ok(true);
            }
            Dialog::Details { offset, .. } => {
                if dir != 0 {
                    *offset = offset.saturating_add_signed(dir as i16)
                };
                return Ok(true);
            }
            Dialog::None => {}
        }
        if dir != 0 {
            if self.focus {
                self.scroll = self.scroll.saturating_add_signed(dir as i16)
            } else {
                self.row = self
                    .row
                    .saturating_add_signed(dir)
                    .min(self.rows.len().saturating_sub(1));
                self.scroll = 0
            }
            return Ok(true);
        }
        match k.code {
            KeyCode::Char('q') if self.busy => {
                self.status = "An operation is running. Press c to request cancellation.".into()
            }
            KeyCode::Char('q') => return Ok(false),
            KeyCode::Char('1'..='7') => {
                if let KeyCode::Char(c) = k.code {
                    self.page(c as usize - '1' as usize)
                }
            }
            KeyCode::Char(']') if self.next_cursor.is_some() => {
                self.cursors.push(self.next_cursor.take().unwrap());
                self.rows.clear();
                self.row = 0;
                self.scroll = 0;
                self.read_state = ReadState::Initial;
                self.refresh();
            }
            KeyCode::Char('[') if !self.cursors.is_empty() => {
                self.cursors.pop();
                self.next_cursor = None;
                self.rows.clear();
                self.row = 0;
                self.scroll = 0;
                self.read_state = ReadState::Initial;
                self.refresh();
            }
            KeyCode::Left => self.page((self.page + PAGES.len() - 1) % PAGES.len()),
            KeyCode::Right => self.page((self.page + 1) % PAGES.len()),
            KeyCode::Tab | KeyCode::BackTab => self.focus = !self.focus,
            KeyCode::Char('?') => self.act(Act::Help, screen)?,
            KeyCode::Char('/') => self.act(Act::Search, screen)?,
            KeyCode::Char('r') => self.act(Act::Refresh, screen)?,
            KeyCode::Char('c') => self.cancel(),
            KeyCode::Char('d') if [1, 2, 3].contains(&self.page) => {
                self.act(Act::Inspect, screen)?
            }
            KeyCode::Char(' ') if self.page == 3 => {
                if let Some(item) = self.rows.get(self.row) {
                    let id = name(item);
                    if !self.marked.remove(&id) {
                        self.marked.insert(id);
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char('a') => {
                self.dialog = Dialog::Actions {
                    items: self.actions(),
                    at: 0,
                }
            }
            _ => {}
        }
        Ok(true)
    }
}
pub(super) fn show() -> Result<()> {
    let quit = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP] {
        signal_hook::flag::register(sig, Arc::clone(&quit))?;
    }
    let mut screen = Screen::new()?;
    let mut app = App::new();
    app.refresh();
    while !quit.load(Ordering::Relaxed) {
        app.process();
        app.poll_operation();
        if app.read_state == ReadState::Ready
            && !app.busy
            && matches!(app.dialog, Dialog::None)
            && app.last_refresh.elapsed() > Duration::from_secs(3)
        {
            app.refresh()
        }
        screen.term.draw(|frame| draw(frame, &app))?;
        if event::poll(Duration::from_millis(90))?
            && let Event::Key(key) = event::read()?
            && !app.key(key, &mut screen)?
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_tracking_and_branch_rewind_are_user_selected() {
        let v = json!({"branches":["main"],"items":[{"version":"1.0.0","git_source":true,"yanked":true}]});
        let choices = tracking_choices(&v);
        let yanked = choices
            .iter()
            .find(|(_, p)| p["version"] == "1.0.0")
            .unwrap();
        let branch = choices.iter().find(|(_, p)| p["branch"] == "main").unwrap();
        let options = PlanOptions {
            offline: true,
            rewind: true,
            ..PlanOptions::default()
        };
        let fixed = options.params("packages.track", &yanked.1);
        assert!(
            fixed["offline"] == true
                && fixed["allow_yanked"] == true
                && fixed["allow_rewind"] != true
        );
        assert_eq!(
            options.params("packages.track", &branch.1)["allow_rewind"],
            true
        );
        assert!(PlanOptions::default().params("packages.track", &branch.1)["allow_rewind"] != true);
    }
}
