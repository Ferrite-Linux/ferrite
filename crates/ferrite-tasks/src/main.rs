//! Task Manager: running programs, and how busy the processor, memory,
//! network and disks are.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use ferrite_ui::theme::text;
use ferrite_ui::widgets::{LIST_ROW, TOOLBAR};
use ferrite_ui::{App, ButtonKind, Color, FontWeight, Key, Rect, Ui, WindowOptions, radius, space};
use sysinfo::{
    Disks, Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind, Users,
};

fn proc_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_user(UpdateKind::OnlyIfNotSet)
}

/// Seconds of history in the graphs.
const HISTORY: usize = 60;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Processes,
    Resources,
}

#[derive(Clone, Copy, PartialEq)]
enum Col {
    Name,
    Cpu,
    Memory,
    Pid,
    User,
}

#[derive(Clone)]
struct Row {
    pid: Pid,
    name: String,
    cpu: f32,
    mem: u64,
    user: String,
    mine: bool,
}

struct Tasks {
    sys: System,
    nets: Networks,
    disks: Disks,
    users: Users,
    my_uid: Option<String>,
    rows: Vec<Row>,
    tab: Tab,
    sort: Col,
    desc: bool,
    search: String,
    mine_only: bool,
    selected: Option<Pid>,
    cpu_hist: VecDeque<f32>,
    core_hist: Vec<VecDeque<f32>>,
    mem_hist: VecDeque<f32>,
    rx_hist: VecDeque<f64>,
    tx_hist: VecDeque<f64>,
    last: Instant,
    confirm_kill: Option<(Pid, String)>,
    message: Option<(String, bool, Instant)>,
}

fn bytes(n: u64) -> String {
    ferrite_ui::picker::human_size(n)
}

fn rate(n: f64) -> String {
    format!("{}/s", ferrite_ui::picker::human_size(n as u64))
}

impl Tasks {
    fn new() -> Self {
        let mut sys = System::new().unwrap_or_else(|_| System::new_all().expect("system info"));
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        let cores = sys.cpus().len();
        let my_uid = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(1).map(str::to_string))
            });
        let mut t = Self {
            sys,
            nets: Networks::new_with_refreshed_list()
                .or_else(|_| Networks::new())
                .expect("network info"),
            disks: Disks::new_with_refreshed_list()
                .or_else(|_| Disks::new())
                .expect("disk info"),
            users: Users::new_with_refreshed_list()
                .or_else(|_| Users::new())
                .expect("user info"),
            my_uid,
            rows: Vec::new(),
            tab: Tab::Processes,
            sort: Col::Cpu,
            desc: true,
            search: String::new(),
            mine_only: false,
            selected: None,
            cpu_hist: VecDeque::new(),
            core_hist: vec![VecDeque::new(); cores],
            mem_hist: VecDeque::new(),
            rx_hist: VecDeque::new(),
            tx_hist: VecDeque::new(),
            last: Instant::now(),
            confirm_kill: None,
            message: None,
        };
        t.collect();
        t
    }

    fn refresh(&mut self) {
        let dt = self.last.elapsed().as_secs_f64().max(0.1);
        self.last = Instant::now();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys
            .refresh_processes_specifics(ProcessesToUpdate::All, true, proc_kind());
        self.nets.refresh(true);
        self.disks.refresh(true);
        let push = |q: &mut VecDeque<f32>, v: f32| {
            q.push_back(v);
            while q.len() > HISTORY {
                q.pop_front();
            }
        };
        push(&mut self.cpu_hist, self.sys.global_cpu_usage());
        for (i, c) in self.sys.cpus().iter().enumerate() {
            if let Some(q) = self.core_hist.get_mut(i) {
                push(q, c.usage());
            }
        }
        let total = self.sys.total_memory().max(1);
        push(
            &mut self.mem_hist,
            self.sys.used_memory() as f32 / total as f32 * 100.0,
        );
        let (rx, tx) = self
            .nets
            .iter()
            .filter(|(name, _)| *name != "lo")
            .fold((0u64, 0u64), |(r, t), (_, n)| {
                (r + n.received(), t + n.transmitted())
            });
        for (q, v) in [
            (&mut self.rx_hist, rx as f64 / dt),
            (&mut self.tx_hist, tx as f64 / dt),
        ] {
            q.push_back(v);
            while q.len() > HISTORY {
                q.pop_front();
            }
        }
        self.collect();
    }

    fn collect(&mut self) {
        let names: HashMap<String, String> = self
            .users
            .iter()
            .map(|u| (u.id().to_string(), u.name().to_string()))
            .collect();
        let ncpu = self.sys.cpus().len().max(1) as f32;
        self.rows = self
            .sys
            .processes()
            .values()
            .filter(|p| p.thread_kind().is_none())
            .map(|p| {
                let uid = p.user_id().map(|u| u.to_string()).unwrap_or_default();
                Row {
                    pid: p.pid(),
                    name: p.name().to_string_lossy().to_string(),
                    // Share of the whole machine, like the graph.
                    cpu: p.cpu_usage() / ncpu,
                    mem: p.memory(),
                    user: names.get(&uid).cloned().unwrap_or_else(|| uid.clone()),
                    mine: self.my_uid.as_deref() == Some(uid.as_str()),
                }
            })
            .collect();
        self.sort_rows();
    }

    fn sort_rows(&mut self) {
        let col = self.sort;
        self.rows.sort_by(|a, b| {
            let o = match col {
                Col::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Col::Cpu => a
                    .cpu
                    .partial_cmp(&b.cpu)
                    .unwrap_or(std::cmp::Ordering::Equal),
                Col::Memory => a.mem.cmp(&b.mem),
                Col::Pid => a.pid.as_u32().cmp(&b.pid.as_u32()),
                Col::User => a.user.cmp(&b.user),
            };
            if self.desc { o.reverse() } else { o }
        });
    }

    fn end(&mut self, pid: Pid, force: bool) {
        let Some(p) = self.sys.process(pid) else {
            return;
        };
        let ok = if force {
            p.kill_with(Signal::Kill).unwrap_or(false)
        } else {
            p.kill_with(Signal::Term).unwrap_or_else(|| p.kill())
        };
        if ok {
            self.message = Some((
                format!(
                    "{} {}",
                    if force {
                        "Force quit"
                    } else {
                        "Asked to quit:"
                    },
                    p.name().to_string_lossy()
                ),
                false,
                Instant::now(),
            ));
        } else {
            self.message = Some((
                "Only the program's owner (or an administrator) can end it.".into(),
                true,
                Instant::now(),
            ));
        }
    }
}

impl App for Tasks {
    fn title(&self) -> Option<String> {
        Some("Task Manager".into())
    }

    fn poll(&mut self) -> bool {
        if self.last.elapsed().as_millis() >= 1000 {
            self.refresh();
            if self
                .message
                .as_ref()
                .is_some_and(|m| m.2.elapsed().as_secs() >= 4)
            {
                self.message = None;
            }
            return true;
        }
        false
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let body = Rect::new(0.0, TOOLBAR, w, h - TOOLBAR);
        ui.fill(body, 0.0, t.bg);

        // ---- toolbar: tabs in the middle ----
        ui.toolbar(Rect::new(0.0, 0.0, w, TOOLBAR));
        let seg = Rect::new((w - 260.0) / 2.0, 8.0, 260.0, 32.0);
        ui.fill(seg, 16.0, t.surface);
        for (i, (label, tab)) in [("Processes", Tab::Processes), ("Resources", Tab::Resources)]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(seg.x + 2.0 + i as f32 * 128.0, seg.y + 2.0, 128.0, 28.0);
            let (_, c) = ui.interact_at(&format!("tab{i}"), r);
            if self.tab == tab {
                ui.fill(r, 14.0, t.surface_active);
            }
            ui.text_center(
                label,
                r,
                text::SMALL,
                FontWeight::Medium,
                if self.tab == tab { t.text } else { t.text_dim },
            );
            if c {
                self.tab = tab;
            }
        }
        // Summary on the left.
        let cpu = self.sys.global_cpu_usage();
        let mem = self.sys.used_memory() as f32 / self.sys.total_memory().max(1) as f32 * 100.0;
        ui.text_in(
            &format!("Processor {cpu:.0}%  ·  Memory {mem:.0}%"),
            Rect::new(space::L, 0.0, seg.x - 2.0 * space::L, TOOLBAR),
            text::SMALL,
            FontWeight::Medium,
            t.text_dim,
            false,
        );

        match self.tab {
            Tab::Processes => self.processes(ui, body),
            Tab::Resources => self.resources(ui, body),
        }

        if let Some((pid, name)) = self.confirm_kill.clone() {
            match ui.alert(
                &format!("Force quit {name}?"),
                "It stops at once. Anything it hasn't saved is lost.",
                &[
                    ("Cancel", ButtonKind::Secondary),
                    ("Force quit", ButtonKind::Danger),
                ],
                0,
            ) {
                Some(1) => {
                    self.confirm_kill = None;
                    self.end(pid, true);
                }
                Some(_) => self.confirm_kill = None,
                None => {}
            }
        }
        if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
    }
}

impl Tasks {
    fn processes(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        // Bar: search, mine only, end buttons.
        let bar = Rect::new(r.x, r.y, r.w, 52.0);
        let sw = (r.w * 0.35).clamp(200.0, 320.0);
        ui.search_field(
            "search",
            Rect::new(space::L, bar.y + 10.0, sw, 32.0),
            &mut self.search,
            "Find a program",
        );
        let mut x = space::L + sw + space::M;
        let (hov, c) = ui.interact_at("mine", Rect::new(x, bar.y + 10.0, 150.0, 32.0));
        let box_r = Rect::new(x + 4.0, bar.y + 18.0, 16.0, 16.0);
        ui.fill(
            box_r,
            4.0,
            if self.mine_only {
                t.accent
            } else if hov {
                t.surface_hover
            } else {
                t.surface_active
            },
        );
        if self.mine_only {
            ui.glyph(ferrite_ui::Glyph::Check, box_r.shrink(2.0), t.on_accent);
        }
        ui.draw_text(
            "Only mine",
            x + 28.0,
            bar.y + 16.0,
            text::SMALL,
            FontWeight::Regular,
            t.text,
        );
        if c {
            self.mine_only = !self.mine_only;
        }
        x += 150.0;
        let _ = x;
        let sel = self
            .selected
            .and_then(|p| self.rows.iter().find(|r| r.pid == p).cloned());
        let fw = ui.button_width("Force quit");
        let ew = ui.button_width("End");
        let by = bar.y + 10.0;
        if ui.button_at(
            "Force quit",
            Rect::new(r.right() - space::L - fw, by, fw, 32.0),
            ButtonKind::Secondary,
            sel.is_some(),
        ) && let Some(s) = &sel
        {
            self.confirm_kill = Some((s.pid, s.name.clone()));
        }
        if ui.button_at(
            "End",
            Rect::new(r.right() - space::L - fw - space::S - ew, by, ew, 32.0),
            ButtonKind::Secondary,
            sel.is_some(),
        ) && let Some(s) = &sel
        {
            self.end(s.pid, false);
        }

        // Columns.
        let hdr = Rect::new(r.x, bar.bottom(), r.w, 30.0);
        let cols = [
            (Col::Name, "Name", 0.0),
            (Col::Cpu, "Processor", 0.0),
            (Col::Memory, "Memory", 0.0),
            (Col::Pid, "ID", 0.0),
            (Col::User, "User", 0.0),
        ];
        let widths = [
            r.w - 2.0 * space::L - 110.0 - 110.0 - 80.0 - 120.0,
            110.0,
            110.0,
            80.0,
            120.0,
        ];
        let mut cx = space::L;
        let mut xs = [0.0f32; 5];
        for (i, (col, label, _)) in cols.iter().enumerate() {
            xs[i] = cx;
            let cr = Rect::new(cx, hdr.y, widths[i], hdr.h);
            let (hv, clk) = ui.interact_at(&format!("col{i}"), cr);
            let on = self.sort == *col;
            let right = i > 0 && i < 4;
            ui.text_in(
                label,
                Rect::new(cr.x + space::S, cr.y, cr.w - 2.0 * space::S, cr.h),
                text::CAPTION,
                FontWeight::Semibold,
                if on || hv { t.text } else { t.text_dim },
                right,
            );
            if clk {
                if on {
                    self.desc = !self.desc;
                } else {
                    self.sort = *col;
                    self.desc = matches!(col, Col::Cpu | Col::Memory);
                }
                self.sort_rows();
            }
            cx += widths[i];
        }
        ui.fill(
            Rect::new(0.0, hdr.bottom() - 1.0, r.w, 1.0),
            0.0,
            t.separator,
        );

        let q = self.search.to_lowercase();
        let rows: Vec<Row> = self
            .rows
            .iter()
            .filter(|p| {
                (!self.mine_only || p.mine)
                    && (q.is_empty()
                        || p.name.to_lowercase().contains(&q)
                        || p.pid.to_string() == q)
            })
            .cloned()
            .collect();
        let list = Rect::new(r.x, hdr.bottom(), r.w, r.bottom() - hdr.bottom());
        let content_h = rows.len() as f32 * LIST_ROW + space::S;
        let off = ui.scroll_update("procs", list, content_h);
        ui.clip_text(Some(list));
        let total_mem = self.sys.total_memory().max(1);
        for (n, p) in rows.iter().enumerate() {
            let rr = Rect::new(
                space::S,
                list.y + n as f32 * LIST_ROW - off + 2.0,
                r.w - 2.0 * space::S - 6.0,
                LIST_ROW,
            );
            if rr.bottom() < list.y || rr.y > list.bottom() {
                continue;
            }
            let on = self.selected == Some(p.pid);
            let (_, clicked) = ui.list_item(&format!("p{}", p.pid), rr, on);
            if clicked {
                self.selected = Some(p.pid);
            }
            let cell =
                |i: usize| Rect::new(xs[i] + space::S, rr.y, widths[i] - 2.0 * space::S, rr.h);
            ui.text_in(
                &p.name,
                cell(0),
                text::BODY,
                FontWeight::Regular,
                if p.mine { t.text } else { t.text_dim },
                false,
            );
            // Heat behind busy numbers.
            let heat = (p.cpu / 50.0).min(1.0);
            if heat > 0.02 {
                let c = cell(1);
                ui.fill(
                    Rect::new(c.right() - 56.0, c.y + 5.0, 60.0, c.h - 10.0),
                    4.0,
                    t.accent.with_alpha((heat * 90.0) as u8),
                );
            }
            ui.text_in(
                &format!("{:.1}%", p.cpu),
                cell(1),
                text::SMALL,
                FontWeight::Regular,
                t.text,
                true,
            );
            let mheat = (p.mem as f32 / total_mem as f32 * 8.0).min(1.0);
            if mheat > 0.05 {
                let c = cell(2);
                ui.fill(
                    Rect::new(c.right() - 70.0, c.y + 5.0, 74.0, c.h - 10.0),
                    4.0,
                    t.accent.with_alpha((mheat * 70.0) as u8),
                );
            }
            ui.text_in(
                &bytes(p.mem),
                cell(2),
                text::SMALL,
                FontWeight::Regular,
                t.text,
                true,
            );
            ui.text_in(
                &p.pid.to_string(),
                cell(3),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                true,
            );
            ui.text_in(
                &p.user,
                cell(4),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
        }
        ui.clip_text(None);
        ui.scrollbar("procs", list, content_h);
        if ui.input.key(Key::Delete)
            && let Some(s) = &sel
        {
            self.end(s.pid, false);
        }
    }

    fn resources(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        let pad = space::XL;
        let iw = r.w - 2.0 * pad;
        let key = "res";
        let est = ui.mem_content(key).unwrap_or(r.h);
        let off = ui.scroll_update(key, r, est);
        ui.clip_text(Some(r));
        let mut y = r.y + pad - off;
        let x = r.x + pad;
        let cpu_name = self
            .sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(System::cpu_arch);
        let cores = self.sys.cpus().len();

        // Processor.
        let cpu = self.sys.global_cpu_usage();
        let card = Rect::new(x, y, iw, 220.0);
        self.card_head(
            ui,
            card,
            "Processor",
            &format!("{cpu:.0}%"),
            &format!("{cpu_name} · {cores} threads"),
        );
        let g = Rect::new(
            card.x + space::L,
            card.y + 64.0,
            card.w - 2.0 * space::L,
            card.h - 80.0,
        );
        graph(
            ui,
            g,
            &self.cpu_hist.iter().map(|v| *v as f64).collect::<Vec<_>>(),
            100.0,
            t.accent,
        );
        y += card.h + space::L;

        // Per-core strip.
        if cores > 1 {
            let card = Rect::new(x, y, iw, 40.0 + (cores.div_ceil(8) as f32) * 46.0);
            ui.fill(card, radius::L, t.surface);
            ui.draw_text(
                "Each thread",
                card.x + space::L,
                card.y + 12.0,
                text::SMALL,
                FontWeight::Semibold,
                t.text_dim,
            );
            let per_row = 8.min(cores);
            let cw = (card.w - 2.0 * space::L - (per_row - 1) as f32 * space::S) / per_row as f32;
            for (i, q) in self.core_hist.iter().enumerate() {
                let cr = Rect::new(
                    card.x + space::L + (i % per_row) as f32 * (cw + space::S),
                    card.y + 36.0 + (i / per_row) as f32 * 46.0,
                    cw,
                    38.0,
                );
                graph(
                    ui,
                    cr,
                    &q.iter().map(|v| *v as f64).collect::<Vec<_>>(),
                    100.0,
                    t.accent,
                );
            }
            y += card.h + space::L;
        }

        // Memory.
        let total = self.sys.total_memory();
        let used = self.sys.used_memory();
        let card = Rect::new(x, y, iw, 200.0);
        let swap = if self.sys.total_swap() > 0 {
            format!(
                " · swap {} of {}",
                bytes(self.sys.used_swap()),
                bytes(self.sys.total_swap())
            )
        } else {
            String::new()
        };
        self.card_head(
            ui,
            card,
            "Memory",
            &format!("{} of {}", bytes(used), bytes(total)),
            &format!("{} available{swap}", bytes(self.sys.available_memory())),
        );
        let g = Rect::new(
            card.x + space::L,
            card.y + 64.0,
            card.w - 2.0 * space::L,
            card.h - 80.0,
        );
        graph(
            ui,
            g,
            &self.mem_hist.iter().map(|v| *v as f64).collect::<Vec<_>>(),
            100.0,
            ferrite_ui::Hue::Ocean.color(),
        );
        y += card.h + space::L;

        // Network.
        let card = Rect::new(x, y, iw, 200.0);
        let rx = self.rx_hist.back().copied().unwrap_or(0.0);
        let tx = self.tx_hist.back().copied().unwrap_or(0.0);
        self.card_head(
            ui,
            card,
            "Network",
            &format!("↓ {}  ↑ {}", rate(rx), rate(tx)),
            "Received and sent, all connections",
        );
        let g = Rect::new(
            card.x + space::L,
            card.y + 64.0,
            card.w - 2.0 * space::L,
            card.h - 80.0,
        );
        let peak = self
            .rx_hist
            .iter()
            .chain(self.tx_hist.iter())
            .copied()
            .fold(64_000.0, f64::max);
        graph(
            ui,
            g,
            &self.rx_hist.iter().copied().collect::<Vec<_>>(),
            peak,
            ferrite_ui::Hue::Moss.color(),
        );
        graph_line(
            ui,
            g,
            &self.tx_hist.iter().copied().collect::<Vec<_>>(),
            peak,
            ferrite_ui::Hue::Amber.color(),
        );
        y += card.h + space::L;

        // Disks.
        let mut seen = std::collections::HashSet::new();
        let disks: Vec<_> = self
            .disks
            .iter()
            .filter(|d| d.total_space() > 0 && seen.insert(d.name().to_os_string()))
            .filter(|d| {
                !d.mount_point().starts_with("/boot") && !d.mount_point().starts_with("/sysroot")
            })
            .collect();
        let card = Rect::new(x, y, iw, 44.0 + disks.len() as f32 * 52.0);
        ui.fill(card, radius::L, t.surface);
        ui.draw_text(
            "Storage",
            card.x + space::L,
            card.y + 14.0,
            text::BODY,
            FontWeight::Semibold,
            t.text,
        );
        let mut dy = card.y + 46.0;
        for d in disks {
            let tot = d.total_space();
            let used = tot.saturating_sub(d.available_space());
            let label = d.mount_point().to_string_lossy().to_string();
            ui.draw_text(
                &label,
                card.x + space::L,
                dy,
                text::SMALL,
                FontWeight::Medium,
                t.text,
            );
            let right = format!("{} free of {}", bytes(d.available_space()), bytes(tot));
            let (rw, _) = ui.measure(&right, text::SMALL, FontWeight::Regular);
            ui.draw_text(
                &right,
                card.right() - space::L - rw,
                dy,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
            let bar = Rect::new(card.x + space::L, dy + 24.0, card.w - 2.0 * space::L, 8.0);
            ui.fill(bar, 4.0, t.surface_active);
            let f = used as f32 / tot.max(1) as f32;
            ui.fill(
                Rect::new(bar.x, bar.y, bar.w * f, bar.h),
                4.0,
                if f > 0.9 { t.danger } else { t.accent },
            );
            dy += 52.0;
        }
        y += card.h + pad;
        ui.clip_text(None);
        let used_h = y + off - r.y;
        ui.mem_set_content(key, used_h);
        ui.scrollbar(key, r, used_h);
    }

    fn card_head(&self, ui: &mut Ui, card: Rect, title: &str, value: &str, sub: &str) {
        let t = ui.theme.clone();
        ui.fill(card, radius::L, t.surface);
        ui.draw_text(
            title,
            card.x + space::L,
            card.y + 14.0,
            text::BODY,
            FontWeight::Semibold,
            t.text,
        );
        ui.text_in(
            sub,
            Rect::new(card.x + space::L, card.y + 36.0, card.w * 0.6, 18.0),
            text::CAPTION,
            FontWeight::Regular,
            t.text_dim,
            false,
        );
        let (vw, _) = ui.measure(value, text::TITLE3, FontWeight::Semibold);
        ui.draw_text(
            value,
            card.right() - space::L - vw,
            card.y + 16.0,
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
    }
}

/// A filled area graph of `values` (oldest first) scaled to `max`, right-aligned.
fn graph(ui: &mut Ui, r: Rect, values: &[f64], max: f64, color: Color) {
    let t = ui.theme.clone();
    ui.fill(r, radius::S, t.bg);
    for i in 1..4 {
        ui.fill(
            Rect::new(r.x, r.y + r.h * i as f32 / 4.0, r.w, 1.0),
            0.0,
            t.separator.with_alpha(90),
        );
    }
    let step = r.w / (HISTORY - 1) as f32;
    let n = values.len();
    for (i, v) in values.iter().enumerate() {
        let x = r.right() - (n - 1 - i) as f32 * step;
        let hh = ((v / max).clamp(0.0, 1.0) as f32 * r.h).max(1.0);
        ui.fill(
            Rect::new(x - step, r.bottom() - hh, step + 0.5, hh),
            0.0,
            color.with_alpha(70),
        );
        ui.fill(
            Rect::new(x - step, r.bottom() - hh, step + 0.5, 2.0),
            0.0,
            color,
        );
    }
}

/// The same, as a line on top of another graph.
fn graph_line(ui: &mut Ui, r: Rect, values: &[f64], max: f64, color: Color) {
    let step = r.w / (HISTORY - 1) as f32;
    let n = values.len();
    for (i, v) in values.iter().enumerate() {
        let x = r.right() - (n - 1 - i) as f32 * step;
        let hh = ((v / max).clamp(0.0, 1.0) as f32 * r.h).max(1.0);
        ui.fill(
            Rect::new(x - step, r.bottom() - hh, step + 0.5, 2.0),
            0.0,
            color,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = Tasks::new();
        for _ in 0..6 {
            std::thread::sleep(std::time::Duration::from_millis(1000));
            app.refresh();
        }
        let _ = ferrite_ui::render_png(&mut app, 1000, 680, &dir.join("tasks.png"));
        app.tab = Tab::Resources;
        let _ = ferrite_ui::render_png(&mut app, 1000, 680, &dir.join("tasks-resources.png"));
        return;
    }
    let options = WindowOptions {
        title: "Task Manager".into(),
        app_id: "org.ferrite.TaskManager".into(),
        size: (1000, 680),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(Tasks::new()), options) {
        eprintln!("ferrite-tasks: {e}");
        std::process::exit(1);
    }
}
