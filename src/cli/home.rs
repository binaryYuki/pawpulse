//! 首页：不带子命令运行 `pawpulse` 时的全屏界面。
//!
//! 只读：展示守护进程状态、配置是否齐全、集群里各 Service 的就绪情况，并提供进入其它命令的
//! 快捷键。就绪数取自整个集群（守护进程只看本节点），用来快速看一眼，不参与任何判定。
//!
//! 状态（[`App`]）和绘制（[`render`]）与终端、网络无关，可以用 `TestBackend` 测试；
//! 后台取数和按键循环在 [`run`] 里。

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Row, Table, TableState,
};
use tokio::sync::mpsc;

use crate::cli::check::load_targets_configmap;
use crate::cli::remote::{RemoteCommand, RemoteResult};
use crate::cli::service::{DaemonStatus, daemon_status};
use crate::cli::style;
use crate::config::{load_heartbeats, load_targets_file};
use crate::host::{self, HostEnv, Settings};
use crate::model::{
    ConfigError, Heartbeats, NoPods, ProbeKind, ProbeMode, ProbeSpec, ScaledToZero, Scheme,
    ServiceRef, ServiceView, SinkKind, Snapshot, Target,
};
use crate::state::availability_from;
use crate::{t, tf};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const DAEMON_POLL: Duration = Duration::from_secs(3);
const CONFIG_POLL: Duration = Duration::from_secs(5);
const FRAME: Duration = Duration::from_millis(120);

/// 用户在首页选择的下一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    Discover,
    Check,
    Status,
    Logs,
}

/// 一份异步取得的数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded<T> {
    Pending,
    Ready(T),
    /// 这台机器上本来就没有（例如心跳文件只存在于集群的 Secret 里）。
    Absent,
    Failed(String),
}

impl<T> Loaded<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Loaded::Ready(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cluster {
    Connecting,
    Synced(Snapshot),
    Failed(String),
}

/// 表格下方的命令输出面板。
#[derive(Debug, Clone)]
pub struct OutputPanel {
    pub command: RemoteCommand,
    /// `None` 表示还在执行。
    pub result: Option<RemoteResult>,
    /// 补充说明，显示在输出之后。
    hint: Option<String>,
    /// 第一条可见行（折行之后）；绘制时会收回到有效范围内。
    scroll: usize,
}

pub struct App {
    pub settings: Settings,
    /// kubeconfig 的当前 context，只用于展示。
    pub context: Option<String>,
    pub daemon: Option<DaemonStatus>,
    pub targets: Loaded<Vec<Target>>,
    pub heartbeats: Loaded<Heartbeats>,
    pub cluster: Cluster,
    /// false：只列纳管的服务；true：列出集群里全部 Service。
    pub show_all: bool,
    pub show_help: bool,
    pub table: TableState,
    /// 动画帧计数。
    pub tick: u64,
    pub action: Option<Action>,
    /// 首页自己跑在 Pod 里（`kubectl exec` 进来的）。
    pub in_pod: bool,
    pub output: Option<OutputPanel>,
    /// 等事件循环取走去执行的命令。
    pub pending: Option<RemoteCommand>,
    theme: Theme,
}

/// 表格的一行。
#[derive(Debug, Clone)]
struct RowData {
    service: ServiceRef,
    target: Option<Target>,
    view: Option<ServiceView>,
}

impl App {
    pub fn new(settings: Settings) -> Self {
        Self {
            context: host::kube_context(settings.kubeconfig.as_deref()),
            settings,
            daemon: None,
            targets: Loaded::Pending,
            heartbeats: Loaded::Pending,
            cluster: Cluster::Connecting,
            show_all: false,
            show_help: false,
            table: TableState::default().with_selected(Some(0)),
            tick: 0,
            action: None,
            in_pod: false,
            output: None,
            pending: None,
            theme: Theme::detect(),
        }
    }

    fn snapshot(&self) -> Option<&Snapshot> {
        match &self.cluster {
            Cluster::Synced(s) => Some(s),
            _ => None,
        }
    }

    /// 纳管的服务在前（按配置顺序），其余按"有后端的在前、再按名字"排。
    fn rows(&self) -> Vec<RowData> {
        let snapshot = self.snapshot();
        let targets = self.targets.ready().map(Vec::as_slice).unwrap_or_default();
        let mut rows: Vec<RowData> = targets
            .iter()
            .map(|t| RowData {
                service: t.service.clone(),
                target: Some(t.clone()),
                view: snapshot.and_then(|s| s.get(&t.service).cloned()),
            })
            .collect();

        // 还没有任何纳管服务时，只列纳管的就是一张空表，直接列全部更有用。
        if let Some(snapshot) = snapshot.filter(|_| self.show_all || targets.is_empty()) {
            let monitored: HashSet<&ServiceRef> = targets.iter().map(|t| &t.service).collect();
            let mut others: Vec<&ServiceView> = snapshot
                .values()
                .filter(|v| !monitored.contains(&v.service))
                .collect();
            others.sort_by(|a, b| {
                (a.local_pods.is_empty(), &a.service).cmp(&(b.local_pods.is_empty(), &b.service))
            });
            rows.extend(others.into_iter().map(|v| RowData {
                service: v.service.clone(),
                target: None,
                view: Some(v.clone()),
            }));
        }
        rows
    }

    /// agent 是否以 DaemonSet 部署：首页就在 Pod 里，或者本机没有守护进程而集群里有
    /// targets ConfigMap。
    fn daemonset_mode(&self) -> bool {
        self.in_pod
            || (!self.settings.env.loaded
                && self.settings.targets_file.is_none()
                && self.targets.ready().is_some()
                && matches!(
                    self.daemon,
                    Some(DaemonStatus::Unsupported | DaemonStatus::NotInstalled)
                ))
    }

    /// `s` / `l` / `d`：宿主机部署下离开首页去执行；DaemonSet 部署下 systemd 那套不可用，
    /// 改为在后台执行对应的命令，结果显示在面板里。
    fn choose(&mut self, action: Action) {
        // 在 Pod 外面，交互式的 discover 本来就能用。
        let replace = self.in_pod || (self.daemonset_mode() && action != Action::Discover);
        let command = replace
            .then(|| {
                RemoteCommand::for_action(
                    action,
                    &self.settings.namespace,
                    self.settings.kubeconfig.as_deref(),
                    self.in_pod,
                )
            })
            .flatten();
        let Some(command) = command else {
            self.action = Some(action);
            return;
        };
        // 上一条还没跑完时不重复执行。
        if self.output.as_ref().is_some_and(|o| o.result.is_none()) {
            return;
        }
        self.output = Some(OutputPanel {
            command: command.clone(),
            result: None,
            hint: (action == Action::Discover).then(|| {
                t!(
                    "Targets cannot be saved from inside the Pod. Where you have a kubeconfig: pawpulse discover -o targets.yaml, then kubectl apply -f targets.yaml",
                    "Pod 里不能保存 targets。请在有 kubeconfig 的机器上执行 pawpulse discover -o targets.yaml，再 kubectl apply -f targets.yaml"
                )
                .to_owned()
            }),
            // 日志看最新的，其余从头看。
            scroll: if action == Action::Logs { usize::MAX } else { 0 },
        });
        self.pending = Some(command);
    }

    /// 命令执行完了。面板已关掉时丢弃结果。
    pub fn finish_command(&mut self, command: &RemoteCommand, result: RemoteResult) {
        if let Some(panel) = &mut self.output
            && panel.result.is_none()
            && panel.command == *command
        {
            if !result.ok
                && let Some(kubectl) = command.kubectl_equivalent()
            {
                panel.hint = Some(tf!(
                    "Or, on a machine with kubectl: {kubectl}",
                    "也可以在装有 kubectl 的机器上执行：{kubectl}"
                ));
            }
            panel.result = Some(result);
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if self.show_help {
            self.show_help = false;
            return;
        }
        if let Some(panel) = &mut self.output {
            match key.code {
                KeyCode::Esc => {
                    self.output = None;
                    return;
                }
                KeyCode::PageDown => {
                    panel.scroll = panel.scroll.saturating_add(5);
                    return;
                }
                KeyCode::PageUp => {
                    panel.scroll = panel.scroll.saturating_sub(5);
                    return;
                }
                _ => {}
            }
        }
        let len = self.rows().len();
        let step = |table: &mut TableState, delta: isize| {
            let cur = table.selected().unwrap_or(0) as isize;
            let max = len.saturating_sub(1) as isize;
            table.select(Some((cur + delta).clamp(0, max) as usize));
        };
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.action = Some(Action::Quit)
            }
            KeyCode::Char('q') | KeyCode::Esc => self.action = Some(Action::Quit),
            KeyCode::Char('d') => self.choose(Action::Discover),
            KeyCode::Char('c') => self.action = Some(Action::Check),
            KeyCode::Char('s') => self.choose(Action::Status),
            KeyCode::Char('l') => self.choose(Action::Logs),
            KeyCode::Char('?') | KeyCode::Char('h') => self.show_help = true,
            KeyCode::Tab | KeyCode::Char('a') => {
                self.show_all = !self.show_all;
                self.table.select(Some(0));
            }
            KeyCode::Down | KeyCode::Char('j') => step(&mut self.table, 1),
            KeyCode::Up | KeyCode::Char('k') => step(&mut self.table, -1),
            KeyCode::PageDown => step(&mut self.table, 10),
            KeyCode::PageUp => step(&mut self.table, -10),
            KeyCode::Home | KeyCode::Char('g') => self.table.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') => self.table.select(Some(len.saturating_sub(1))),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// 配色
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Theme {
    /// `NO_COLOR` 时为 false：不输出任何颜色，只保留粗体和符号。
    color: bool,
    truecolor: bool,
}

impl Theme {
    fn detect() -> Self {
        Self {
            color: std::env::var_os("NO_COLOR").is_none(),
            truecolor: style::truecolor(),
        }
    }

    fn rgb(&self, rgb: (u8, u8, u8)) -> Color {
        match (self.color, self.truecolor) {
            (false, _) => Color::Reset,
            (true, true) => Color::Rgb(rgb.0, rgb.1, rgb.2),
            (true, false) => Color::Indexed(style::to_256(rgb)),
        }
    }

    fn fg(&self, rgb: (u8, u8, u8)) -> Style {
        Style::new().fg(self.rgb(rgb))
    }

    fn brand(&self) -> Style {
        self.fg(style::BRAND)
    }
    fn green(&self) -> Style {
        self.fg(style::GREEN)
    }
    fn yellow(&self) -> Style {
        self.fg(style::YELLOW)
    }
    fn red(&self) -> Style {
        self.fg(style::RED)
    }
    fn blue(&self) -> Style {
        self.fg(style::BLUE)
    }
    fn dim(&self) -> Style {
        if self.color {
            self.fg(style::DIM)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        }
    }

    /// 品牌渐变：珊瑚 → 粉 → 紫，`t` 取 0..=1。
    fn gradient(&self, t: f32) -> Color {
        let lerp = |a: u8, b: u8, t: f32| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        let mix = |a: (u8, u8, u8), b: (u8, u8, u8), t: f32| {
            (lerp(a.0, b.0, t), lerp(a.1, b.1, t), lerp(a.2, b.2, t))
        };
        let t = t.clamp(0.0, 1.0);
        self.rgb(if t < 0.5 {
            mix(style::BRAND, style::PINK, t * 2.0)
        } else {
            mix(style::PINK, style::VIOLET, (t - 0.5) * 2.0)
        })
    }
}

// ---------------------------------------------------------------------------
// 标志
// ---------------------------------------------------------------------------

/// 5×5 点阵字，每行一个字符串，`#` 为实心。
fn glyph(c: char) -> [&'static str; 5] {
    match c {
        'P' => ["#### ", "#   #", "#### ", "#    ", "#    "],
        'A' => [" ### ", "#   #", "#####", "#   #", "#   #"],
        'W' => ["#   #", "#   #", "# # #", "## ##", "#   #"],
        'U' => ["#   #", "#   #", "#   #", "#   #", " ### "],
        'L' => ["#    ", "#    ", "#    ", "#    ", "#####"],
        'S' => [" ####", "#    ", " ### ", "    #", "#### "],
        'E' => ["#####", "#    ", "#### ", "#    ", "#####"],
        _ => ["     "; 5],
    }
}

/// 把点阵字每两行压成一行半块字符（▀ ▄ █），得到 3 行高的标志。
fn logo_rows(text: &str) -> [String; 3] {
    let mut pixels: [Vec<bool>; 6] = Default::default();
    for (i, c) in text.chars().enumerate() {
        let g = glyph(c);
        for (y, row) in pixels.iter_mut().enumerate() {
            if i > 0 {
                row.push(false);
            }
            match g.get(y) {
                Some(line) => row.extend(line.chars().map(|p| p == '#')),
                None => row.extend([false; 5]),
            }
        }
    }
    std::array::from_fn(|line| {
        let (top, bottom) = (&pixels[line * 2], &pixels[line * 2 + 1]);
        top.iter()
            .zip(bottom)
            .map(|pair| match pair {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            })
            .collect()
    })
}

/// 一行心电图式的脉冲，随 `tick` 向左滚动。
fn pulse_line(theme: &Theme, width: usize, tick: u64) -> Line<'static> {
    const BARS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    const WAVE: [usize; 18] = [1, 1, 1, 1, 1, 2, 1, 1, 4, 8, 2, 1, 3, 2, 1, 1, 1, 1];
    let spans = (0..width)
        .map(|x| {
            let level = WAVE[(x + tick as usize) % WAVE.len()];
            let t = x as f32 / width.max(2) as f32;
            Span::styled(BARS[level].to_string(), Style::new().fg(theme.gradient(t)))
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

pub fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    // 矮终端里让出状态卡片的位置，保证表格始终可用。
    let cards_from = if app.output.is_some() { 30 } else { 20 };
    let cards_height = if area.height >= cards_from { 5 } else { 0 };
    let output_height = if app.output.is_some() {
        area.height.saturating_sub(6 + cards_height) * 3 / 5
    } else {
        0
    };
    let [header, cards, table, output, footer] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Length(cards_height),
        Constraint::Min(3),
        Constraint::Length(output_height),
        Constraint::Length(1),
    ])
    .areas(area);

    render_header(frame, app, header);
    if cards_height > 0 {
        render_cards(frame, app, cards);
    }
    render_table(frame, app, table);
    render_output(frame, app, output);
    render_footer(frame, app, footer);
    if app.show_help {
        render_help(frame, app, area);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let logo = logo_rows("PAWPULSE");
    let logo_width = logo[0].chars().count() as u16;
    let inner = area.inner(ratatui::layout::Margin::new(2, 1));
    let [left, right] =
        Layout::horizontal([Constraint::Length(logo_width), Constraint::Min(0)]).areas(inner);

    let lines: Vec<Line> = logo
        .iter()
        .map(|row| {
            let n = row.chars().count().max(2) as f32;
            Line::from(
                row.chars()
                    .enumerate()
                    .map(|(x, c)| {
                        Span::styled(c.to_string(), Style::new().fg(theme.gradient(x as f32 / n)))
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), left);

    // 窄终端里右侧放不下就整块省略。
    if right.width < 30 {
        return;
    }
    let version = Line::from(vec![
        Span::styled(
            format!("v{}", env!("CARGO_PKG_VERSION")),
            theme.brand().add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}/{}", std::env::consts::OS, std::env::consts::ARCH),
            theme.dim(),
        ),
    ]);
    let tagline = Line::styled(
        t!(
            "In-cluster probe & heartbeat agent",
            "集群内服务探测与心跳 agent"
        ),
        theme.dim(),
    );
    let pulse = pulse_line(theme, 28, app.tick);
    frame.render_widget(
        Paragraph::new(vec![version, tagline, pulse]).alignment(Alignment::Right),
        right,
    );
}

fn card<'a>(theme: &Theme, title: &'a str, lines: Vec<Line<'a>>) -> Paragraph<'a> {
    Paragraph::new(lines).block(
        Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.dim())
            .title(Span::styled(
                format!(" {title} "),
                theme.brand().add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::horizontal(1)),
    )
}

/// 按显示宽度右补空格（中文字符占两格，`format!` 的宽度按字符数算会对不齐）。
fn pad(text: &str, width: usize) -> String {
    let used = Span::raw(text).width();
    format!("{text}{}", " ".repeat(width.saturating_sub(used)))
}

/// `标签  值` 形式的一行。
fn field<'a>(theme: &Theme, label: &'a str, value: Span<'a>) -> Line<'a> {
    Line::from(vec![
        Span::styled(pad(label, t!(12, 9)), theme.dim()),
        value,
    ])
}

fn spinner(tick: u64) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    FRAMES[tick as usize % FRAMES.len()]
}

fn render_cards(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let [a, b, c] = Layout::horizontal([Constraint::Ratio(1, 3); 3]).areas(area);

    // ---- 守护进程 ----
    let (state, hint): (Span, String) = match &app.daemon {
        None => (
            Span::styled(
                tf!("{} checking", "{} 查询中", spinner(app.tick)),
                theme.dim(),
            ),
            String::new(),
        ),
        Some(DaemonStatus::Active { since }) => (
            Span::styled(
                t!("● running", "● 运行中"),
                theme.green().add_modifier(Modifier::BOLD),
            ),
            since
                .as_ref()
                .map(|s| tf!("since {s}", "自 {s}"))
                .unwrap_or_default(),
        ),
        Some(DaemonStatus::Failed) => (
            Span::styled(
                t!("✗ failed to start", "✗ 启动失败"),
                theme.red().add_modifier(Modifier::BOLD),
            ),
            t!("press l for logs", "按 l 查看日志").into(),
        ),
        Some(DaemonStatus::Inactive(s)) => (
            Span::styled(
                tf!("● not running ({s})", "● 未运行（{s}）"),
                theme.yellow(),
            ),
            "sudo pawpulse service start".into(),
        ),
        Some(DaemonStatus::NotInstalled) => (
            Span::styled(t!("○ not installed", "○ 未安装"), theme.yellow()),
            "sudo pawpulse service install".into(),
        ),
        Some(DaemonStatus::Unsupported) => (
            Span::styled(
                t!("– no daemon on this machine", "– 本机不运行守护进程"),
                theme.dim(),
            ),
            t!(
                "runs on cluster nodes (Linux)",
                "守护进程装在集群节点上（Linux）"
            )
            .into(),
        ),
    };
    let node = format!(
        "{} @ {}",
        app.settings.node_name.as_deref().unwrap_or("?"),
        app.settings
            .cluster
            .as_deref()
            .unwrap_or(t!("cluster name not set", "未设置集群名"))
    );
    frame.render_widget(
        card(
            theme,
            t!("Daemon", "守护进程"),
            vec![
                Line::from(state),
                Line::styled(hint, theme.dim()),
                Line::styled(node, theme.dim()),
            ],
        ),
        a,
    );

    // ---- 配置 ----
    let targets = match &app.targets {
        Loaded::Pending => Span::styled(
            tf!("{} loading", "{} 读取中", spinner(app.tick)),
            theme.dim(),
        ),
        Loaded::Ready(t) if t.is_empty() => Span::styled(
            t!("0 (press d to select)", "0 个（按 d 选择）"),
            theme.yellow(),
        ),
        Loaded::Ready(t) => Span::styled(tf!("{}", "{} 个", t.len()), theme.green()),
        Loaded::Absent => Span::styled("—", theme.dim()),
        Loaded::Failed(e) => Span::styled(format!("✗ {e}"), theme.red()),
    };
    let (heartbeats, metrics) = match (&app.heartbeats, app.targets.ready()) {
        (Loaded::Ready(hb), targets) => {
            let wanted: Vec<(&ServiceRef, SinkKind)> = targets
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .flat_map(|t| t.sinks.iter().map(move |s| (&t.service, *s)))
                .collect();
            let have = wanted
                .iter()
                .filter(|(svc, sink)| hb.url(svc, *sink).is_some())
                .count();
            let style = if have == wanted.len() {
                theme.green()
            } else {
                theme.red()
            };
            (
                Span::styled(
                    tf!("{have}/{} URLs set", "{have}/{} 个 URL 已填", wanted.len()),
                    style,
                ),
                match hb.metrics() {
                    Some(_) => Span::styled(t!("configured", "已配置"), theme.green()),
                    None => Span::styled(t!("not configured", "未配置"), theme.dim()),
                },
            )
        }
        (Loaded::Pending, _) => (
            Span::styled(
                tf!("{} loading", "{} 读取中", spinner(app.tick)),
                theme.dim(),
            ),
            Span::styled("—", theme.dim()),
        ),
        (Loaded::Absent, _) => (
            Span::styled(t!("in cluster Secret", "在集群的 Secret 里"), theme.dim()),
            Span::styled("—", theme.dim()),
        ),
        (Loaded::Failed(e), _) => (
            Span::styled(format!("✗ {e}"), theme.red()),
            Span::styled("—", theme.dim()),
        ),
    };
    frame.render_widget(
        card(
            theme,
            t!("Config", "配置"),
            vec![
                field(theme, "targets", targets),
                field(theme, t!("heartbeats", "心跳"), heartbeats),
                field(theme, t!("metrics", "指标"), metrics),
            ],
        ),
        b,
    );

    // ---- 集群 ----
    let context = app
        .context
        .as_deref()
        .unwrap_or(t!("default kubeconfig", "默认 kubeconfig"));
    let lines = match &app.cluster {
        Cluster::Connecting => vec![
            Line::styled(
                tf!("{} connecting", "{} 连接中", spinner(app.tick)),
                theme.blue(),
            ),
            Line::styled(context.to_owned(), theme.dim()),
        ],
        Cluster::Synced(snapshot) => {
            let pods: usize = snapshot.values().map(|v| v.local_pods.len()).sum();
            vec![
                Line::styled(
                    t!("● connected", "● 已连接"),
                    theme.green().add_modifier(Modifier::BOLD),
                ),
                Line::styled(context.to_owned(), theme.dim()),
                Line::styled(
                    tf!(
                        "{} Services · {pods} backend Pods",
                        "{} 个 Service · {pods} 个后端 Pod",
                        snapshot.len()
                    ),
                    theme.dim(),
                ),
            ]
        }
        Cluster::Failed(e) => vec![
            Line::styled(
                t!("✗ cannot reach the cluster", "✗ 连不上集群"),
                theme.red().add_modifier(Modifier::BOLD),
            ),
            Line::styled(e.clone(), theme.dim()),
            Line::styled(context.to_owned(), theme.dim()),
        ],
    };
    frame.render_widget(card(theme, t!("Cluster", "集群"), lines), c);
}

pub(crate) fn probe_text(target: &Target) -> String {
    match &target.probe {
        None => t!("ready count only", "仅看就绪数").into(),
        Some(spec) => probe_spec_text(spec),
    }
}

/// 缩到 0 时的上报策略，给人看的说法。
pub(crate) fn scaled_to_zero_text(policy: ScaledToZero) -> &'static str {
    match policy {
        ScaledToZero::Up => t!("reports healthy", "上报正常"),
        ScaledToZero::Down => t!("reports unhealthy", "上报异常"),
    }
}

pub(crate) fn probe_spec_text(spec: &ProbeSpec) -> String {
    let what = match &spec.kind {
        ProbeKind::Http { port, path, scheme } => {
            let scheme = if *scheme == Scheme::Https {
                "https"
            } else {
                "http"
            };
            format!("{scheme} :{port}{path}")
        }
        ProbeKind::Tcp { port } => format!("tcp :{port}"),
    };
    match spec.mode {
        ProbeMode::OnFailure => what,
        ProbeMode::Always => tf!("{what} (continuous)", "{what}（持续）"),
    }
}

/// 就绪条，例如 `██████░░ 3/4`。
fn ready_bar(ready: u32, desired: u32) -> String {
    const WIDTH: u32 = 8;
    let filled = if desired == 0 {
        0
    } else {
        // 只要有就绪的就至少画一格，只要不是全部就绪就至少空一格。
        let raw = (ready * WIDTH + desired / 2) / desired;
        match ready {
            0 => 0,
            r if r >= desired => WIDTH,
            _ => raw.clamp(1, WIDTH - 1),
        }
    };
    format!(
        "{}{} {ready}/{desired}",
        "█".repeat(filled as usize),
        "░".repeat((WIDTH - filled) as usize)
    )
}

fn render_table(frame: &mut Frame, app: &mut App, area: Rect) {
    let theme = app.theme;
    let rows = app.rows();
    let synced = app.snapshot().is_some();
    let monitored = rows.iter().filter(|r| r.target.is_some()).count();
    let heartbeats = app.heartbeats.ready();

    let title = Line::from(vec![
        Span::styled(
            t!(" Services ", " 服务 "),
            theme.brand().add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            match (app.show_all, synced) {
                (true, true) => tf!(
                    "monitored {monitored} · all {} ",
                    "纳管 {monitored} · 全部 {} ",
                    rows.len()
                ),
                _ => tf!("monitored {monitored} ", "纳管 {monitored} "),
            },
            theme.dim(),
        ),
    ]);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.dim())
        .title(title)
        .title_bottom(
            Line::styled(
                t!(
                    " ready counts are cluster-wide totals ",
                    " 就绪数为全集群合计 "
                ),
                theme.dim(),
            )
            .right_aligned(),
        );

    if rows.is_empty() {
        let message = match (&app.cluster, &app.targets) {
            (Cluster::Connecting, _) | (_, Loaded::Pending) => {
                tf!("{} loading…", "{} 正在读取…", spinner(app.tick))
            }
            (Cluster::Failed(_), _) => {
                t!(
                    "Cannot reach the cluster, and no targets were read. Press c to run the preflight check for the cause.",
                    "连不上集群，也没有读到 targets。按 c 运行体检查看原因。"
                )
                .into()
            }
            _ => t!(
                "No Services are monitored yet. Press d to pick some from the cluster.",
                "还没有纳管任何服务。按 d 从集群里勾选。"
            )
            .into(),
        };
        frame.render_widget(
            Paragraph::new(Line::styled(message, theme.dim()))
                .alignment(Alignment::Center)
                .block(block.padding(Padding::top(1))),
            area,
        );
        return;
    }

    let table_rows = rows.iter().map(|row| {
        let avail = row.view.as_ref().map(availability_from);
        let muted = row.target.is_none();
        let tone = |s: Style| if muted { theme.dim() } else { s };

        // 状态点与备注
        let (dot, mut notes): (Span, Vec<String>) = match (&row.view, avail) {
            (None, _) if synced => (
                Span::styled("?", theme.red()),
                vec![t!("Service not in the cluster", "集群里没有这个 Service").into()],
            ),
            (None, _) => (Span::styled("·", theme.dim()), vec![]),
            (Some(v), Some(a)) if a.desired == 0 => {
                // 没有后端 Pod：KEDA 空闲缩容按策略上报；其余情况纳管后会报异常。
                match (v.no_pods(), &row.target) {
                    (Some(NoPods::Idle), Some(t)) => (
                        Span::styled("○", theme.dim()),
                        vec![tf!(
                            "KEDA scaled to zero, {}",
                            "KEDA 已缩到 0，{}",
                            scaled_to_zero_text(t.scaled_to_zero)
                        )],
                    ),
                    (Some(NoPods::Idle), None) => (
                        Span::styled("○", theme.dim()),
                        vec![t!("KEDA scaled to zero", "KEDA 已缩到 0").into()],
                    ),
                    (Some(NoPods::Fault(why)), _) => (
                        Span::styled("●", tone(theme.red())),
                        vec![tf!("no backend Pods: {why}", "没有后端 Pod：{why}")],
                    ),
                    (_, Some(_)) => (
                        Span::styled("●", theme.red()),
                        vec![
                            t!(
                                "no backend Pods and not scaled by KEDA: unhealthy",
                                "没有后端 Pod，不由 KEDA 伸缩，按异常"
                            )
                            .into(),
                        ],
                    ),
                    (_, None) => (
                        Span::styled("○", theme.dim()),
                        vec![t!("no backend Pods", "没有后端 Pod").into()],
                    ),
                }
            }
            (Some(v), Some(_)) if !v.has_readiness_probe => (
                Span::styled("✗", tone(theme.red())),
                vec![t!("no readinessProbe", "未配 readinessProbe").into()],
            ),
            (Some(_), Some(a)) if a.ready == 0 => (Span::styled("●", tone(theme.red())), vec![]),
            (Some(_), Some(a)) if a.ready < a.desired => {
                (Span::styled("●", tone(theme.yellow())), vec![])
            }
            _ => (Span::styled("●", tone(theme.green())), vec![]),
        };
        if let Some(a) = avail {
            if a.oom_killed {
                notes.push("OOM".into());
            }
            if a.restarts > 0 {
                notes.push(tf!("restarts {}", "重启 {}", a.restarts));
            }
        }
        if let Some(t) = row
            .target
            .as_ref()
            .filter(|_| row.view.is_some() || !synced)
        {
            notes.push(probe_text(t));
        }

        let name = Line::from(vec![
            Span::styled(format!("{}/", row.service.namespace), theme.dim()),
            Span::styled(
                row.service.name.clone(),
                if muted {
                    theme.dim()
                } else {
                    Style::new().add_modifier(Modifier::BOLD)
                },
            ),
        ]);

        let ready = match avail {
            Some(a) if a.desired > 0 => {
                let style = match a.ready {
                    0 => theme.red(),
                    r if r < a.desired => theme.yellow(),
                    _ => theme.green(),
                };
                Span::styled(ready_bar(a.ready, a.desired), tone(style))
            }
            _ => Span::styled("—", theme.dim()),
        };

        let workload = row
            .view
            .as_ref()
            .and_then(|v| v.workload.as_ref())
            .map(|w| format!("{}/{}", w.kind, w.name))
            .unwrap_or_else(|| "—".into());

        // 上报目的地：URL 已填为绿，缺失为红（缺了就不会上报）。
        let sinks = match &row.target {
            None => Line::styled("—", theme.dim()),
            Some(t) => Line::from(
                t.sinks
                    .iter()
                    .flat_map(|sink| {
                        let style = match heartbeats {
                            Some(hb) if hb.url(&t.service, *sink).is_some() => theme.green(),
                            Some(_) => theme.red(),
                            None => theme.dim(),
                        };
                        [Span::styled(sink.as_str(), style), Span::raw(" ")]
                    })
                    .collect::<Vec<_>>(),
            ),
        };

        Row::new(vec![
            Cell::from(dot),
            Cell::from(name),
            Cell::from(ready),
            Cell::from(Span::styled(workload, theme.dim())),
            Cell::from(sinks),
            Cell::from(Span::styled(notes.join(" · "), theme.dim())),
        ])
    });

    let header = Row::new([
        "",
        "SERVICE",
        t!("READY", "就绪"),
        t!("WORKLOAD", "工作负载"),
        t!("SINKS", "上报"),
        t!("NOTES", "备注"),
    ])
    .style(theme.dim().add_modifier(Modifier::BOLD));
    let table = Table::new(
        table_rows,
        [
            Constraint::Length(1),
            Constraint::Fill(3),
            Constraint::Length(14),
            Constraint::Fill(3),
            Constraint::Length(20),
            Constraint::Fill(4),
        ],
    )
    .header(header)
    .column_spacing(2)
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .block(block.padding(Padding::horizontal(1)));

    if app.table.selected().is_some_and(|i| i >= rows.len()) {
        app.table.select(Some(rows.len() - 1));
    }
    frame.render_stateful_widget(table, area, &mut app.table);
}

/// 按显示宽度折行。
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut used = 0;
    let mut buf = [0u8; 4];
    for c in text.chars() {
        let w = Span::raw(&*c.encode_utf8(&mut buf)).width();
        if used > 0 && used + w > width {
            out.push(String::new());
            used = 0;
        }
        if let Some(line) = out.last_mut() {
            line.push(c);
        }
        used += w;
    }
    out
}

fn render_output(frame: &mut Frame, app: &mut App, area: Rect) {
    let (theme, tick) = (app.theme, app.tick);
    let Some(panel) = &mut app.output else {
        return;
    };
    if area.height < 3 || area.width < 6 {
        return;
    }
    let (mark, border) = match &panel.result {
        None => (
            Span::styled(format!(" {}", spinner(tick)), theme.dim()),
            theme.dim(),
        ),
        Some(r) if r.ok => (Span::styled(" ✓", theme.green()), theme.green()),
        Some(_) => (Span::styled(" ✗", theme.red()), theme.red()),
    };
    let title = Line::from(vec![
        mark,
        Span::styled(
            format!(" {} ", panel.command.display()),
            theme.brand().add_modifier(Modifier::BOLD),
        ),
    ]);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(title)
        .title_bottom(Span::styled(
            t!(
                " PgUp/PgDn scroll · Esc close ",
                " PgUp/PgDn 滚动 · Esc 关闭 "
            ),
            theme.dim(),
        ))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    let width = inner.width as usize;

    let mut lines: Vec<Line> = match &panel.result {
        None => vec![Line::styled(t!("Running…", "执行中…"), theme.dim())],
        Some(r) => r
            .lines
            .iter()
            .flat_map(|l| wrap(l, width))
            .map(Line::raw)
            .collect(),
    };
    if panel.result.is_some() {
        if let Some(hint) = &panel.hint {
            lines.extend(
                wrap(hint, width)
                    .into_iter()
                    .map(|l| Line::styled(l, theme.yellow())),
            );
        }
        panel.scroll = panel
            .scroll
            .min(lines.len().saturating_sub(inner.height as usize));
        lines.drain(..panel.scroll);
    }
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_footer(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let keys: [(&str, &str); 8] = [
        ("↑↓", t!("move", "移动")),
        (
            "Tab",
            if app.show_all {
                t!("monitored only", "只看纳管")
            } else {
                t!("all Services", "全部服务")
            },
        ),
        ("d", t!("pick Services", "选择服务")),
        ("c", t!("preflight", "体检")),
        ("s", t!("daemon status", "服务状态")),
        ("l", t!("logs", "日志")),
        ("?", t!("help", "帮助")),
        ("q", t!("quit", "退出")),
    ];
    let spans: Vec<Span> = keys
        .iter()
        .flat_map(|(key, label)| {
            [
                Span::styled(
                    format!(" {key} "),
                    theme.brand().add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{label}  "), theme.dim()),
            ]
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_help(frame: &mut Frame, app: &App, area: Rect) {
    let theme = &app.theme;
    let commands: [(&str, &str); 7] = [
        (
            "pawpulse discover",
            t!(
                "pick Services to monitor, write targets",
                "从集群里勾选要监控的 Service，生成 targets"
            ),
        ),
        (
            "pawpulse check",
            t!(
                "preflight: config, heartbeat URLs, cluster access",
                "体检：配置、心跳 URL、集群连通性"
            ),
        ),
        (
            "pawpulse service install",
            t!(
                "install and start the systemd daemon",
                "安装为 systemd 守护进程并启动"
            ),
        ),
        (
            "pawpulse service status",
            t!("daemon status", "守护进程状态"),
        ),
        (
            "pawpulse service logs",
            t!("follow the daemon logs", "跟随查看守护进程日志"),
        ),
        (
            "pawpulse run",
            t!(
                "run the agent in the foreground",
                "前台运行 agent（守护进程执行的就是它）"
            ),
        ),
        (
            t!("pawpulse <command> --help", "pawpulse <命令> --help"),
            t!("all options of a command", "查看某个命令的全部参数"),
        ),
    ];
    let mut lines: Vec<Line> = commands
        .iter()
        .map(|(cmd, what)| {
            Line::from(vec![
                Span::styled(pad(cmd, 27), theme.brand()),
                Span::raw(*what),
            ])
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        tf!(
            "Config dir {}    targets from {}",
            "配置目录 {}    targets 来源 {}",
            host::CONFIG_DIR,
            app.settings.targets_source()
        ),
        theme.dim(),
    ));
    lines.push(Line::styled(
        t!("Press any key to close", "按任意键关闭"),
        theme.dim(),
    ));

    let popup = area.centered(
        Constraint::Length(82.min(area.width)),
        Constraint::Length((lines.len() as u16 + 4).min(area.height)),
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::new()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(theme.brand())
                .title(Span::styled(
                    t!(" Commands ", " 命令 "),
                    theme.brand().add_modifier(Modifier::BOLD),
                ))
                .padding(Padding::new(2, 2, 1, 1)),
        ),
        popup,
    );
}

// ---------------------------------------------------------------------------
// 取数与事件循环
// ---------------------------------------------------------------------------

enum Msg {
    Input(Event),
    Daemon(DaemonStatus),
    Targets(Loaded<Vec<Target>>),
    Heartbeats(Loaded<Heartbeats>),
    Cluster(Cluster),
    Command(RemoteCommand, RemoteResult),
    /// 读按键的线程因终端出错退出了：再也收不到按键，只能结束。
    InputClosed,
}

/// 配置文件的读取结果。`absent_ok`：文件不存在是否属于正常情况。
fn loaded<T>(result: Result<T, ConfigError>, absent_ok: bool) -> Loaded<T> {
    match result {
        Ok(v) => Loaded::Ready(v),
        Err(ConfigError::Io { source, .. }) => match source.kind() {
            std::io::ErrorKind::NotFound if absent_ok => Loaded::Absent,
            std::io::ErrorKind::NotFound => {
                Loaded::Failed(t!("file not found", "文件不存在").into())
            }
            std::io::ErrorKind::PermissionDenied => {
                Loaded::Failed(t!("permission denied, needs sudo", "无权读取，需要 sudo").into())
            }
            _ => Loaded::Failed(source.to_string()),
        },
        Err(e) => Loaded::Failed(e.to_string()),
    }
}

/// 定期重读本地配置文件。targets 走 ConfigMap 时这里只管心跳文件。
async fn config_loop(settings: Settings, tx: mpsc::UnboundedSender<Msg>) {
    let in_cluster_config = settings.targets_file.is_none();
    loop {
        if let Some(path) = &settings.targets_file {
            let msg = Msg::Targets(loaded(load_targets_file(path), false));
            if tx.send(msg).is_err() {
                return;
            }
        }
        // targets 在 ConfigMap 里时，心跳多半也只在集群的 Secret 里：本机没有这个文件是正常的。
        let hb = loaded(
            load_heartbeats(&settings.heartbeats_file),
            in_cluster_config,
        );
        if tx.send(Msg::Heartbeats(hb)).is_err() {
            return;
        }
        tokio::time::sleep(CONFIG_POLL).await;
    }
}

async fn daemon_loop(tx: mpsc::UnboundedSender<Msg>) {
    loop {
        let status = tokio::task::spawn_blocking(daemon_status)
            .await
            .unwrap_or(DaemonStatus::Unsupported);
        // 不支持的平台查一次就够了。
        let done = status == DaemonStatus::Unsupported;
        if tx.send(Msg::Daemon(status)).is_err() || done {
            return;
        }
        tokio::time::sleep(DAEMON_POLL).await;
    }
}

/// 把错误压成一行，卡片里放得下。
fn one_line(e: &anyhow::Error) -> String {
    format!("{e:#}")
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

async fn cluster_loop(settings: Settings, tx: mpsc::UnboundedSender<Msg>) {
    let fail = |text: String| {
        let _ = tx.send(Msg::Cluster(Cluster::Failed(text)));
    };
    let connect = host::kube_client(settings.kubeconfig.as_deref());
    let client = match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Ok(Ok(client)) => client,
        Ok(Err(e)) => return fail(one_line(&e)),
        Err(_) => return fail(t!("connection timed out", "连接超时").into()),
    };

    if settings.targets_file.is_none() {
        let load =
            load_targets_configmap(&client, &settings.namespace, &settings.targets_configmap);
        let targets = match tokio::time::timeout(CONNECT_TIMEOUT, load).await {
            Ok(Ok(t)) => Loaded::Ready(t),
            Ok(Err(e)) => Loaded::Failed(e),
            Err(_) => {
                Loaded::Failed(t!("timed out reading the ConfigMap", "读取 ConfigMap 超时").into())
            }
        };
        let _ = tx.send(Msg::Targets(targets));
    }

    // 发现模块内部的 watcher 没有句柄可停，会一直跑到进程退出；首页之后要么退出、要么
    // 转去执行一条短命令，可以接受。
    let mut snapshot = crate::discovery::spawn_discovery(client, None);
    let synced = snapshot.wait_for(|s| s.is_some());
    match tokio::time::timeout(SYNC_TIMEOUT, synced).await {
        Ok(Ok(_)) => {}
        Ok(Err(_)) => {
            return fail(t!("discovery module exited unexpectedly", "发现模块意外退出").into());
        }
        Err(_) => {
            return fail(
                t!(
                    "first sync timed out (check apiserver connectivity and list permissions)",
                    "首次同步超时（检查 apiserver 连通性和 list 权限）"
                )
                .into(),
            );
        }
    }
    loop {
        let current = snapshot.borrow_and_update().clone();
        if let Some(s) = current
            && tx.send(Msg::Cluster(Cluster::Synced(s))).is_err()
        {
            return;
        }
        if snapshot.changed().await.is_err() {
            return;
        }
    }
}

/// 运行首页，返回用户选择的下一步。调用前应确认 stdout 是终端。
pub async fn run() -> anyhow::Result<Action> {
    let settings = Settings::resolve(HostEnv::load(Path::new(host::ENV_FILE)));
    let mut app = App::new(settings.clone());
    // kubelet 给每个容器注入这个变量，宿主机的 shell 里没有。
    app.in_pod = std::env::var_os("KUBERNETES_SERVICE_HOST").is_some();
    if settings.targets_file.is_none() {
        // 等集群连上后才能从 ConfigMap 读到。
        app.targets = Loaded::Pending;
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(config_loop(settings.clone(), tx.clone()));
    tasks.spawn(daemon_loop(tx.clone()));
    tasks.spawn(cluster_loop(settings, tx.clone()));

    let mut terminal = ratatui::try_init()?;

    // 按键在独立线程里读。用带超时的 poll 而不是阻塞的 read：退出首页后如果线程还卡在 read 上，
    // 会抢走后续命令（例如 discover 的多选）的按键。
    let stop = Arc::new(AtomicBool::new(false));
    let input = std::thread::spawn({
        let stop = stop.clone();
        let tx = tx.clone();
        move || {
            while !stop.load(Ordering::Relaxed) {
                match event::poll(Duration::from_millis(50)) {
                    Ok(true) => match event::read() {
                        Ok(ev) => {
                            if tx.send(Msg::Input(ev)).is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            let _ = tx.send(Msg::InputClosed);
                            break;
                        }
                    },
                    Ok(false) => {}
                    Err(_) => {
                        let _ = tx.send(Msg::InputClosed);
                        break;
                    }
                }
            }
        }
    });

    let mut frames = tokio::time::interval(FRAME);
    frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result: anyhow::Result<Action> = loop {
        if let Err(e) = terminal.draw(|frame| render(frame, &mut app)) {
            break Err(e.into());
        }
        if let Some(action) = app.action {
            break Ok(action);
        }
        if let Some(command) = app.pending.take() {
            let tx = tx.clone();
            tasks.spawn(async move {
                let result = command.run().await;
                let _ = tx.send(Msg::Command(command, result));
            });
        }
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(Msg::Input(Event::Key(key))) => app.on_key(key),
                Some(Msg::Input(_)) => {}
                Some(Msg::Daemon(d)) => app.daemon = Some(d),
                Some(Msg::Targets(t)) => app.targets = t,
                Some(Msg::Heartbeats(h)) => app.heartbeats = h,
                Some(Msg::Cluster(c)) => app.cluster = c,
                Some(Msg::Command(command, result)) => app.finish_command(&command, result),
                Some(Msg::InputClosed) | None => break Ok(Action::Quit),
            },
            _ = frames.tick() => app.tick = app.tick.wrapping_add(1),
        }
    };

    stop.store(true, Ordering::Relaxed);
    let _ = input.join();
    tasks.shutdown().await;
    ratatui::restore();
    result
}
