//! Disks: see drives and their partitions, mount, format, make and delete
//! partitions, and check drive health.

mod udisks;

use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use ferrite_ui::picker::human_size;
use ferrite_ui::theme::text;
use ferrite_ui::widgets::TOOLBAR;

const SIDEBAR: f32 = 240.0;
use ferrite_ui::{
    App, ButtonKind, Color, FontWeight, Glyph, Key, Rect, Ui, WindowOptions, radius, size, space,
};
use udisks::{Drive, Volume};

const FILESYSTEMS: &[(&str, &str, &str)] = &[
    (
        "ext4",
        "Linux (ext4)",
        "For this computer and other Linux systems",
    ),
    (
        "exfat",
        "Everywhere (exFAT)",
        "Windows, Mac and Linux; good for USB sticks",
    ),
    (
        "vfat",
        "Older devices (FAT32)",
        "Cameras, cars, TVs; files up to 4 GB",
    ),
    (
        "ntfs",
        "Windows (NTFS)",
        "Best for drives mostly used with Windows",
    ),
    ("btrfs", "Linux (Btrfs)", "Snapshots and checksums"),
];

/// Segment colours for partitions.
const SEG: [u32; 6] = [0xe0773a, 0x6aa5df, 0x5fb88a, 0xd9a14a, 0xb07cd6, 0xd46a8c];

#[derive(Clone)]
enum Sel {
    Volume(usize),
    Free(u64, u64),
}

enum Dialog {
    /// Format a volume, the whole disk, or new partition in free space.
    Format {
        target: Box<Target>,
        fs: usize,
        label: String,
        size_gb: String,
        first: bool,
    },
    Confirm {
        title: String,
        body: String,
        button: String,
        then: Box<Op>,
    },
    Rename {
        block: String,
        label: String,
        first: bool,
    },
}

#[derive(Clone)]
enum Target {
    Volume(Volume),
    Disk(Drive),
    Free {
        table: String,
        offset: u64,
        size: u64,
    },
}

#[derive(Clone)]
enum Op {
    Mount(String),
    Unmount(String),
    Format(String, String, String),
    FormatDisk(String, String, String),
    Create(String, u64, u64, String, String),
    Delete(String),
    SelfTest(String, bool),
    Label(String, String),
}

struct Disks {
    drives: Result<Vec<Drive>, String>,
    current: usize,
    sel: Option<Sel>,
    dialog: Option<Dialog>,
    busy: Option<(String, Receiver<Result<(), String>>)>,
    message: Option<(String, bool, Instant)>,
    last_refresh: Instant,
}

fn fs_name(fs: &str) -> &str {
    match fs {
        "" => "Empty",
        "ext4" => "Ext4",
        "ext3" => "Ext3",
        "ext2" => "Ext2",
        "vfat" => "FAT",
        "exfat" => "exFAT",
        "ntfs" => "NTFS",
        "btrfs" => "Btrfs",
        "xfs" => "XFS",
        "swap" => "Swap",
        "crypto_LUKS" => "Encrypted",
        "iso9660" => "Disc image",
        "LVM2_member" => "LVM",
        other => other,
    }
}

impl Disks {
    fn reload(&mut self) {
        self.drives = udisks::list();
        self.last_refresh = Instant::now();
        if let Ok(d) = &self.drives
            && self.current >= d.len()
        {
            self.current = 0;
            self.sel = None;
        }
    }

    fn run(&mut self, label: &str, op: Op) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let r = match op {
                Op::Mount(b) => udisks::mount(&b).map(|_| ()),
                Op::Unmount(b) => udisks::unmount(&b),
                Op::Format(b, fs, l) => udisks::format(&b, &fs, &l),
                Op::FormatDisk(b, fs, l) => udisks::format_disk(&b, &fs, &l),
                Op::Create(t, o, s, fs, l) => udisks::create_partition(&t, o, s, &fs, &l),
                Op::Delete(b) => udisks::delete_partition(&b),
                Op::SelfTest(d, nvme) => udisks::start_selftest(&d, nvme),
                Op::Label(b, l) => udisks::set_label(&b, &l),
            };
            let _ = tx.send(r);
        });
        self.busy = Some((label.to_string(), rx));
    }
}

impl App for Disks {
    fn title(&self) -> Option<String> {
        Some("Disks".into())
    }

    fn poll(&mut self) -> bool {
        let mut redraw = false;
        if let Some((label, rx)) = &self.busy
            && let Ok(r) = rx.try_recv()
        {
            self.message = Some(match r {
                Ok(()) => (format!("{label}: done"), false, Instant::now()),
                Err(e) => (e, true, Instant::now()),
            });
            self.busy = None;
            self.reload();
            redraw = true;
        }
        // Drives come and go; a self-test moves along.
        if self.busy.is_none()
            && self.dialog.is_none()
            && self.last_refresh.elapsed().as_secs() >= 3
        {
            self.reload();
            redraw = true;
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.2.elapsed().as_secs() >= 5)
        {
            self.message = None;
            redraw = true;
        }
        redraw
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        ui.fill(Rect::new(0.0, 0.0, w, h), 0.0, t.bg);
        let drives = match &self.drives {
            Ok(d) => d.clone(),
            Err(e) => {
                let e = e.clone();
                ui.scope(Rect::new(0.0, 0.0, w, h).shrink(space::XXL), |ui| {
                    ui.empty_state("Can't see the disks", &e)
                });
                return;
            }
        };

        // ---- sidebar: drives ----
        let side = Rect::new(0.0, 0.0, SIDEBAR, h);
        ui.fill(side, 0.0, t.chrome);
        ui.fill(Rect::new(SIDEBAR - 1.0, 0.0, 1.0, h), 0.0, t.separator);
        let mut y = TOOLBAR;
        ui.sidebar_heading("Drives", Rect::new(0.0, y, SIDEBAR, 28.0));
        y += 28.0;
        for (i, d) in drives.iter().enumerate() {
            let r = Rect::new(space::S, y, SIDEBAR - 2.0 * space::S, 52.0);
            let on = i == self.current;
            let (hov, c) = ui.interact_at(&format!("drive{i}"), r);
            if on || hov {
                ui.fill(
                    r,
                    radius::M,
                    if on {
                        t.surface_active
                    } else {
                        t.surface_hover
                    },
                );
            }
            let g = if d.removable { Glyph::Usb } else { Glyph::Disk };
            ui.glyph(
                g,
                Rect::new(r.x + space::S, r.y + 15.0, 22.0, 22.0),
                if on { t.accent } else { t.text_dim },
            );
            ui.text_in(
                &d.title(),
                Rect::new(r.x + 40.0, r.y + 7.0, r.w - 46.0, 20.0),
                text::SMALL,
                FontWeight::Medium,
                t.text,
                false,
            );
            let sub = if d.media {
                human_size(d.size)
            } else {
                "No media".into()
            };
            ui.text_in(
                &sub,
                Rect::new(r.x + 40.0, r.y + 27.0, r.w - 46.0, 18.0),
                text::CAPTION,
                FontWeight::Regular,
                t.text_dim,
                false,
            );
            if c && !on {
                self.current = i;
                self.sel = None;
            }
            y += 56.0;
        }

        let Some(d) = drives.get(self.current).cloned() else {
            ui.scope(
                Rect::new(SIDEBAR, 0.0, w - SIDEBAR, h).shrink(space::XXL),
                |ui| ui.empty_state("No drives", "Plug in a drive to see it here."),
            );
            return;
        };
        let main = Rect::new(SIDEBAR, 0.0, w - SIDEBAR, h);
        ui.toolbar(Rect::new(SIDEBAR, 0.0, w - SIDEBAR, TOOLBAR));
        ui.text_in(
            &d.title(),
            Rect::new(main.x + space::L, 0.0, main.w * 0.5, TOOLBAR),
            text::BODY,
            FontWeight::Semibold,
            t.text,
            false,
        );
        let busy = self.busy.is_some();
        // Drive actions, right.
        let mut bx = main.right() - space::S;
        let mut tool = |ui: &mut Ui, id: &str, g: Glyph, label: &str, enabled: bool| -> bool {
            let bw = ui.glyph_button_width(label);
            bx -= bw;
            let c = ui.glyph_button(
                id,
                g,
                label,
                Rect::new(bx, (TOOLBAR - 32.0) / 2.0, bw, 32.0),
                enabled,
            );
            bx -= space::XS;
            c
        };
        if (d.ejectable || d.can_power_off)
            && tool(
                ui,
                "eject",
                Glyph::Eject,
                if d.can_power_off {
                    "Power off"
                } else {
                    "Eject"
                },
                !busy && !d.system,
            )
        {
            // Unmount everything first.
            let mounted: Vec<String> = d
                .volumes
                .iter()
                .filter(|v| !v.mounts.is_empty())
                .map(|v| v.block.clone())
                .collect();
            let path = d.path.clone();
            let off = d.can_power_off;
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                for b in mounted {
                    if let Err(e) = udisks::unmount(&b) {
                        let _ = tx.send(Err(e));
                        return;
                    }
                }
                let _ = tx.send(udisks::eject(&path, off));
            });
            self.busy = Some(("Safely removing".into(), rx));
        }
        if tool(
            ui,
            "fmtdisk",
            Glyph::Refresh,
            "Format disk…",
            !busy && !d.system && d.media,
        ) {
            self.dialog = Some(Dialog::Format {
                target: Box::new(Target::Disk(d.clone())),
                fs: if d.removable { 1 } else { 0 },
                label: String::new(),
                size_gb: String::new(),
                first: true,
            });
        }

        let pad = space::XL;
        let x = main.x + pad;
        let iw = main.w - 2.0 * pad;
        let mut y = TOOLBAR + pad;

        // Facts.
        let facts: Vec<(&str, String)> = [
            ("Size", human_size(d.size)),
            ("Device", d.device.clone()),
            (
                "Partitioning",
                match d.table.as_deref() {
                    Some("gpt") => "GPT".into(),
                    Some("dos") => "MBR".into(),
                    Some(o) => o.to_string(),
                    None => "None".into(),
                },
            ),
            (
                "Kind",
                if d.removable {
                    String::new()
                } else if d.rotational {
                    "Hard disk".into()
                } else {
                    "Solid state".into()
                },
            ),
            (
                "Connection",
                if d.connection.is_empty() {
                    if d.removable {
                        "Removable".into()
                    } else {
                        "Internal".into()
                    }
                } else {
                    d.connection.to_uppercase()
                },
            ),
            ("Serial", d.serial.clone()),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .collect();
        let cw = iw / facts.len() as f32;
        for (i, (k, v)) in facts.iter().enumerate() {
            ui.draw_text(
                k,
                x + i as f32 * cw,
                y,
                text::CAPTION,
                FontWeight::Medium,
                t.text_dim,
            );
            ui.text_in(
                v,
                Rect::new(x + i as f32 * cw, y + 18.0, cw - space::M, 22.0),
                text::BODY,
                FontWeight::Regular,
                t.text,
                false,
            );
        }
        y += 56.0;

        // ---- partition map ----
        ui.draw_text(
            "Volumes",
            x,
            y,
            text::SMALL,
            FontWeight::Semibold,
            t.text_dim,
        );
        y += 26.0;
        let map = Rect::new(x, y, iw, 76.0);
        ui.fill(map, radius::M, t.surface);
        // Segments: volumes and free space, in disk order.
        let mut segs: Vec<(u64, u64, Option<usize>)> = d
            .volumes
            .iter()
            .enumerate()
            .map(|(i, v)| {
                (
                    v.partition.as_ref().map(|p| p.offset).unwrap_or(0),
                    v.size,
                    Some(i),
                )
            })
            .collect();
        for (o, s) in d.free_space() {
            segs.push((o, s, None));
        }
        segs.sort_by_key(|s| s.0);
        if segs.is_empty() && d.media {
            segs.push((0, d.size, None));
        }
        let total: u64 = segs.iter().map(|s| s.1).sum::<u64>().max(1);
        // Every segment gets at least a sliver.
        let min_w = 56.0;
        let flex = (map.w - 4.0 - min_w * segs.len() as f32).max(0.0);
        let mut sx = map.x + 2.0;
        for (n, (o, s, vi)) in segs.iter().enumerate() {
            let sw = min_w + flex * (*s as f32 / total as f32);
            let r = Rect::new(sx, map.y + 2.0, sw - 2.0, map.h - 4.0);
            let selected = match (&self.sel, vi) {
                (Some(Sel::Volume(a)), Some(b)) => a == b,
                (Some(Sel::Free(a, _)), None) => a == o,
                _ => false,
            };
            let (hov, c) = ui.interact_at(&format!("seg{n}"), r);
            let base = match vi {
                Some(i) => Color::hex(SEG[i % SEG.len()]),
                None => t.surface_active,
            };
            ui.fill(
                r,
                radius::S,
                if hov {
                    base.mix(Color::hex(0xffffff), 0.1)
                } else {
                    base
                },
            );
            if let Some(i) = vi {
                let v = &d.volumes[*i];
                // Used space, when mounted.
                if let Some(m) = v.mounts.first()
                    && let Some((used, size)) = df(m)
                {
                    let f = used as f32 / size.max(1) as f32;
                    ui.fill(
                        Rect::new(r.x, r.bottom() - 6.0, r.w * f, 6.0),
                        0.0,
                        Color::hex(0x000000).with_alpha(90),
                    );
                }
                let name = if !v.label.is_empty() {
                    v.label.clone()
                } else {
                    v.partition
                        .as_ref()
                        .map(|p| {
                            if p.name.is_empty() {
                                format!("Partition {}", p.number)
                            } else {
                                p.name.clone()
                            }
                        })
                        .unwrap_or_else(|| "Filesystem".into())
                };
                ui.text_in(
                    &name,
                    Rect::new(r.x + space::S, r.y + 10.0, r.w - 2.0 * space::S, 20.0),
                    text::SMALL,
                    FontWeight::Semibold,
                    Color::hex(0xffffff),
                    false,
                );
                ui.text_in(
                    &format!("{} {}", human_size(v.size), fs_name(&v.fs)),
                    Rect::new(r.x + space::S, r.y + 32.0, r.w - 2.0 * space::S, 18.0),
                    text::CAPTION,
                    FontWeight::Regular,
                    Color::hex(0xffffff).with_alpha(220),
                    false,
                );
            } else {
                ui.text_in(
                    "Free space",
                    Rect::new(r.x + space::S, r.y + 10.0, r.w - 2.0 * space::S, 20.0),
                    text::SMALL,
                    FontWeight::Semibold,
                    t.text_dim,
                    false,
                );
                ui.text_in(
                    &human_size(*s),
                    Rect::new(r.x + space::S, r.y + 32.0, r.w - 2.0 * space::S, 18.0),
                    text::CAPTION,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
            }
            if selected {
                ui.stroke(r, radius::S, 2.0, t.text);
            }
            if c {
                self.sel = Some(match vi {
                    Some(i) => Sel::Volume(*i),
                    None => Sel::Free(*o, *s),
                });
            }
            sx += sw;
        }
        if !d.media {
            ui.text_center(
                "No media in the drive",
                map,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
        }
        y += map.h + space::L;

        // ---- selection ----
        match self.sel.clone() {
            Some(Sel::Volume(i)) if i < d.volumes.len() => {
                let v = d.volumes[i].clone();
                let card = Rect::new(x, y, iw, 170.0);
                ui.fill(card, radius::L, t.surface);
                let rows: Vec<(&str, String)> = vec![
                    (
                        "Contents",
                        if v.fs.is_empty() {
                            "Nothing (unformatted)".into()
                        } else {
                            fs_name(&v.fs).to_string()
                        },
                    ),
                    ("Size", human_size(v.size)),
                    ("Device", v.device.clone()),
                    (
                        "Mounted at",
                        if v.mounts.is_empty() {
                            "Not mounted".into()
                        } else {
                            v.mounts.join(", ")
                        },
                    ),
                ];
                for (n, (k, val)) in rows.iter().enumerate() {
                    let ry = card.y + space::L + n as f32 * 24.0;
                    ui.draw_text(
                        k,
                        card.x + space::L,
                        ry,
                        text::SMALL,
                        FontWeight::Regular,
                        t.text_dim,
                    );
                    ui.text_in(
                        val,
                        Rect::new(card.x + 130.0, ry - 2.0, card.w - 150.0, 20.0),
                        text::SMALL,
                        FontWeight::Regular,
                        t.text,
                        false,
                    );
                }
                let by = card.bottom() - space::L - size::CONTROL_S;
                let mut bx = card.x + space::L;
                let mut btn = |ui: &mut Ui, label: &str, kind: ButtonKind, enabled: bool| -> bool {
                    let bw = ui.button_width(label);
                    let c =
                        ui.button_at(label, Rect::new(bx, by, bw, size::CONTROL_S), kind, enabled);
                    bx += bw + space::S;
                    c
                };
                let idle = !busy;
                if v.can_mount {
                    if v.mounts.is_empty() {
                        if btn(ui, "Mount", ButtonKind::Primary, idle) {
                            self.run("Mounting", Op::Mount(v.block.clone()));
                        }
                    } else {
                        if btn(ui, "Open", ButtonKind::Primary, true) {
                            let _ = std::process::Command::new("ferrite-files")
                                .arg(&v.mounts[0])
                                .spawn();
                        }
                        if btn(ui, "Unmount", ButtonKind::Secondary, idle && !v.system) {
                            self.run("Unmounting", Op::Unmount(v.block.clone()));
                        }
                    }
                    if btn(ui, "Rename…", ButtonKind::Secondary, idle && !v.system) {
                        self.dialog = Some(Dialog::Rename {
                            block: v.block.clone(),
                            label: v.label.clone(),
                            first: true,
                        });
                    }
                }
                if btn(ui, "Format…", ButtonKind::Secondary, idle && !v.system) {
                    self.dialog = Some(Dialog::Format {
                        target: Box::new(Target::Volume(v.clone())),
                        fs: 0,
                        label: v.label.clone(),
                        size_gb: String::new(),
                        first: true,
                    });
                }
                if v.partition.is_some()
                    && btn(ui, "Delete…", ButtonKind::Danger, idle && !v.system)
                {
                    let name = if v.label.is_empty() {
                        v.device.clone()
                    } else {
                        format!("“{}” ({})", v.label, v.device)
                    };
                    self.dialog = Some(Dialog::Confirm {
                        title: format!("Delete {name}?"),
                        body: format!(
                            "Everything on this {} partition is erased. This can't be undone.",
                            human_size(v.size)
                        ),
                        button: "Delete".into(),
                        then: Box::new(Op::Delete(v.block.clone())),
                    });
                }
                if v.system {
                    ui.text_in(
                        "The running system uses this volume, so it can't be changed.",
                        Rect::new(
                            bx + space::S,
                            by,
                            card.right() - bx - space::L,
                            size::CONTROL_S,
                        ),
                        text::CAPTION,
                        FontWeight::Regular,
                        t.text_dim,
                        false,
                    );
                }
                y += card.h + space::L;
            }
            Some(Sel::Free(o, s)) => {
                let card = Rect::new(x, y, iw, 96.0);
                ui.fill(card, radius::L, t.surface);
                ui.draw_text(
                    &format!("{} of free space", human_size(s)),
                    card.x + space::L,
                    card.y + space::L,
                    text::BODY,
                    FontWeight::Semibold,
                    t.text,
                );
                let can = d.table.is_some() && !busy;
                let bw = ui.button_width("New partition…");
                if ui.button_at(
                    "New partition…",
                    Rect::new(
                        card.x + space::L,
                        card.bottom() - space::L - size::CONTROL_S,
                        bw,
                        size::CONTROL_S,
                    ),
                    ButtonKind::Primary,
                    can,
                ) && let Some(table) = d.block.clone()
                {
                    self.dialog = Some(Dialog::Format {
                        target: Box::new(Target::Free {
                            table,
                            offset: o,
                            size: s,
                        }),
                        fs: 0,
                        label: String::new(),
                        size_gb: format!("{:.1}", s as f64 / 1e9),
                        first: true,
                    });
                }
                if d.table.is_none() {
                    ui.text_in(
                        "Format the disk first to give it a partition table.",
                        Rect::new(
                            card.x + space::L + bw + space::M,
                            card.bottom() - space::L - size::CONTROL_S,
                            card.w - bw - 60.0,
                            size::CONTROL_S,
                        ),
                        text::CAPTION,
                        FontWeight::Regular,
                        t.text_dim,
                        false,
                    );
                }
                y += card.h + space::L;
            }
            _ => {}
        }

        // ---- health ----
        let hcard = Rect::new(x, y, iw, 120.0);
        if y + hcard.h < h {
            ui.fill(hcard, radius::L, t.surface);
            ui.draw_text(
                "Drive health",
                hcard.x + space::L,
                hcard.y + space::L,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            let hl = &d.health;
            if !hl.supported {
                ui.text_in(
                    "This drive doesn't report its health.",
                    Rect::new(hcard.x + space::L, hcard.y + 46.0, hcard.w - 40.0, 20.0),
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
            } else {
                let (word, color) = if hl.failing {
                    ("Failing — copy your files off it now", t.danger)
                } else if hl.bad_sectors > 0 {
                    ("Some bad sectors", t.warning)
                } else {
                    ("Good", t.success)
                };
                ui.fill(
                    Rect::new(hcard.x + space::L, hcard.y + 50.0, 10.0, 10.0),
                    5.0,
                    color,
                );
                ui.draw_text(
                    word,
                    hcard.x + space::L + 18.0,
                    hcard.y + 45.0,
                    text::BODY,
                    FontWeight::Medium,
                    t.text,
                );
                let mut facts = Vec::new();
                if hl.temperature > 0.0 {
                    let c = hl.temperature - 273.15;
                    facts.push(format!("{c:.0} °C"));
                }
                if hl.power_on_hours > 0 {
                    facts.push(format!("on for {} h", hl.power_on_hours));
                }
                if hl.bad_sectors > 0 {
                    facts.push(format!("{} bad sectors", hl.bad_sectors));
                }
                let st = match hl.selftest.as_str() {
                    "inprogress" => format!(
                        "self-test running, {}% left",
                        hl.selftest_percent_left.max(0)
                    ),
                    "success" => "last self-test passed".into(),
                    "" => String::new(),
                    other if other.contains("fail") || other.contains("error") => {
                        "last self-test failed".into()
                    }
                    _ => String::new(),
                };
                if !st.is_empty() {
                    facts.push(st);
                }
                ui.text_in(
                    &facts.join("  ·  "),
                    Rect::new(hcard.x + space::L, hcard.y + 72.0, hcard.w - 220.0, 20.0),
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                let bw = ui.button_width("Run a self-test");
                if ui.button_at(
                    "Run a self-test",
                    Rect::new(
                        hcard.right() - space::L - bw,
                        hcard.y + space::L,
                        bw,
                        size::CONTROL_S,
                    ),
                    ButtonKind::Secondary,
                    !busy && hl.selftest != "inprogress",
                ) {
                    self.run(
                        "Starting the self-test",
                        Op::SelfTest(d.path.clone(), hl.nvme),
                    );
                }
            }
        }

        if let Some((label, _)) = &self.busy {
            ui.banner(&format!("{label}…"), false);
        } else if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
        self.dialogs(ui, &d);
    }
}

impl Disks {
    fn dialogs(&mut self, ui: &mut Ui, d: &Drive) {
        let t = ui.theme.clone();
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut start: Option<(String, Op)> = None;
        match dialog {
            Dialog::Confirm {
                title,
                body,
                button,
                then,
            } => {
                match ui.alert(
                    title,
                    body,
                    &[
                        ("Cancel", ButtonKind::Secondary),
                        (button.as_str(), ButtonKind::Danger),
                    ],
                    0,
                ) {
                    Some(1) => {
                        start = Some((button.clone(), (**then).clone()));
                        close = true;
                    }
                    Some(_) => close = true,
                    None => {}
                }
            }
            Dialog::Rename {
                block,
                label,
                first,
            } => {
                let c = ui.dialog(380.0, 180.0, |ui, r| {
                    ui.draw_text(
                        "Rename volume",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    if *first {
                        ui.mem.focus = Some(ferrite_ui::ui::id("vlabel"));
                        *first = false;
                    }
                    ui.text_field_at(
                        "vlabel",
                        Rect::new(r.x, r.y + 40.0, r.w, size::CONTROL),
                        label,
                        "Name",
                        false,
                    );
                    let mut c = ui.buttons_at(
                        Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL),
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            ("Rename", ButtonKind::Primary, true),
                        ],
                    );
                    if ui.input.key(Key::Enter) {
                        c = Some(1);
                    }
                    if ui.input.key(Key::Escape) {
                        c = Some(0);
                    }
                    c
                });
                match c {
                    Some(1) => {
                        start = Some(("Renaming".into(), Op::Label(block.clone(), label.clone())));
                        close = true;
                    }
                    Some(_) => close = true,
                    None => {}
                }
            }
            Dialog::Format {
                target,
                fs,
                label,
                size_gb,
                first,
            } => {
                let is_new = matches!(**target, Target::Free { .. });
                let c = ui.dialog(480.0, if is_new { 480.0 } else { 430.0 }, |ui, r| {
                    let (title, what) = match &**target {
                        Target::Volume(v) => (
                            "Format volume",
                            format!("{} · {}", v.device, human_size(v.size)),
                        ),
                        Target::Disk(dd) => (
                            "Format the whole disk",
                            format!("{} · {}", dd.title(), human_size(dd.size)),
                        ),
                        Target::Free { size, .. } => (
                            "New partition",
                            format!("{} of free space", human_size(*size)),
                        ),
                    };
                    let ix = r.x;
                    let iw = r.w;
                    let mut y = r.y;
                    ui.draw_text(title, ix, y, text::TITLE3, FontWeight::Semibold, t.text);
                    y += 28.0;
                    ui.draw_text(&what, ix, y, text::SMALL, FontWeight::Regular, t.text_dim);
                    y += 32.0;
                    if *first {
                        ui.mem.focus = Some(ferrite_ui::ui::id("flabel"));
                        *first = false;
                    }
                    ui.text_field_at(
                        "flabel",
                        Rect::new(ix, y, iw, size::CONTROL),
                        label,
                        "Name (optional)",
                        false,
                    );
                    y += size::CONTROL + space::M;
                    if is_new {
                        ui.draw_text(
                            "Size in GB",
                            ix,
                            y + 10.0,
                            text::SMALL,
                            FontWeight::Regular,
                            t.text_dim,
                        );
                        ui.text_field_at(
                            "fsize",
                            Rect::new(ix + 120.0, y, 140.0, size::CONTROL),
                            size_gb,
                            "",
                            false,
                        );
                        y += size::CONTROL + space::M;
                    }
                    for (i, (_, name, note)) in FILESYSTEMS.iter().enumerate() {
                        let rr = Rect::new(ix, y, iw, 44.0);
                        let (hov, c) = ui.interact_at(&format!("fs{i}"), rr);
                        if *fs == i || hov {
                            ui.fill(
                                rr,
                                radius::M,
                                if *fs == i {
                                    t.accent.mix(t.surface, 0.8)
                                } else {
                                    t.surface_hover
                                },
                            );
                        }
                        let dot = Rect::new(rr.x + space::M, rr.y + 15.0, 14.0, 14.0);
                        ui.stroke(dot, 7.0, 1.5, if *fs == i { t.accent } else { t.text_dim });
                        if *fs == i {
                            ui.fill(dot.shrink(3.5), 3.5, t.accent);
                        }
                        ui.draw_text(
                            name,
                            rr.x + 36.0,
                            rr.y + 4.0,
                            text::SMALL,
                            FontWeight::Medium,
                            t.text,
                        );
                        ui.draw_text(
                            note,
                            rr.x + 36.0,
                            rr.y + 23.0,
                            text::CAPTION,
                            FontWeight::Regular,
                            t.text_dim,
                        );
                        if c {
                            *fs = i;
                        }
                        y += 46.0;
                    }
                    let size_ok = !is_new
                        || size_gb
                            .trim()
                            .replace(',', ".")
                            .parse::<f64>()
                            .is_ok_and(|g| g > 0.0);
                    let action = if is_new { "Create" } else { "Erase and format" };
                    let kind = if is_new {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Danger
                    };
                    let mut c = ui.buttons_at(
                        Rect::new(ix, r.bottom() - size::CONTROL, iw, size::CONTROL),
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            (action, kind, size_ok),
                        ],
                    );
                    if ui.input.key(Key::Escape) {
                        c = Some(0);
                    }
                    c
                });
                match c {
                    Some(1) => {
                        let fsid = FILESYSTEMS[*fs].0.to_string();
                        match (**target).clone() {
                            Target::Volume(v) => {
                                // Formatting erases: one more, plain, question.
                                *dialog = Dialog::Confirm {
                                    title: format!(
                                        "Erase {}?",
                                        if v.label.is_empty() {
                                            v.device.clone()
                                        } else {
                                            format!("“{}”", v.label)
                                        }
                                    ),
                                    body: format!(
                                        "Everything on this {} volume is erased. This can't be undone.",
                                        human_size(v.size)
                                    ),
                                    button: "Erase".into(),
                                    then: Box::new(Op::Format(
                                        v.block.clone(),
                                        fsid,
                                        label.clone(),
                                    )),
                                };
                                return;
                            }
                            Target::Disk(dd) => {
                                *dialog = Dialog::Confirm {
                                    title: format!("Erase all of {}?", dd.title()),
                                    body: format!(
                                        "Every partition and file on this {} disk is erased. This can't be undone.",
                                        human_size(dd.size)
                                    ),
                                    button: "Erase disk".into(),
                                    then: Box::new(Op::FormatDisk(
                                        dd.block.clone().unwrap_or_default(),
                                        fsid,
                                        label.clone(),
                                    )),
                                };
                                return;
                            }
                            Target::Free {
                                table,
                                offset,
                                size,
                            } => {
                                let want = (size_gb
                                    .trim()
                                    .replace(',', ".")
                                    .parse::<f64>()
                                    .unwrap_or(0.0)
                                    * 1e9) as u64;
                                // "All of it" when asked for about all of it.
                                let bytes = if want + 50_000_000 >= size { 0 } else { want };
                                let sz = if bytes == 0 { size } else { bytes };
                                start = Some((
                                    "Creating the partition".into(),
                                    Op::Create(table, offset, sz, fsid, label.clone()),
                                ));
                                close = true;
                            }
                        }
                    }
                    Some(_) => close = true,
                    None => {}
                }
            }
        }
        let _ = d;
        if close {
            self.dialog = None;
        }
        if let Some((label, op)) = start {
            let label = match label.as_str() {
                "Erase" | "Erase disk" => "Formatting".to_string(),
                "Delete" => "Deleting the partition".to_string(),
                _ => label,
            };
            self.run(&label, op);
        }
    }
}

/// (used, size) of the filesystem mounted at `m`.
fn df(m: &str) -> Option<(u64, u64)> {
    use std::ffi::CString;
    #[repr(C)]
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        spare: [i32; 6],
    }
    unsafe extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
    }
    let c = CString::new(m).ok()?;
    let mut s: StatVfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is NUL-terminated and s is a properly sized, writable struct.
    if unsafe { statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let size = s.f_blocks * s.f_frsize;
    Some((size - s.f_bfree * s.f_frsize, size))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut app = Disks {
        drives: Ok(Vec::new()),
        current: 0,
        sel: None,
        dialog: None,
        busy: None,
        message: None,
        last_refresh: Instant::now(),
    };
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let vol =
            |n: u32, off: u64, size: u64, fs: &str, label: &str, mount: &str, system: bool| {
                Volume {
                    block: format!("/b{n}"),
                    device: format!("/dev/nvme0n1p{n}"),
                    size,
                    fs: fs.into(),
                    label: label.into(),
                    mounts: if mount.is_empty() {
                        vec![]
                    } else {
                        vec![mount.into()]
                    },
                    can_mount: !fs.is_empty() && fs != "swap",
                    partition: Some(udisks::Part {
                        number: n,
                        offset: off,
                        name: String::new(),
                    }),
                    system,
                }
            };
        const G: u64 = 1_000_000_000;
        let internal = Drive {
            path: "/d0".into(),
            model: "SSD 990 PRO 1TB".into(),
            vendor: "Samsung".into(),
            serial: "S6Z1NX0W".into(),
            size: 1000 * G,
            removable: false,
            ejectable: false,
            can_power_off: false,
            media: true,
            rotational: false,
            connection: String::new(),
            block: Some("/b0".into()),
            device: "/dev/nvme0n1".into(),
            table: Some("gpt".into()),
            volumes: vec![
                vol(1, 1 << 20, G / 2, "vfat", "EFI", "/boot/efi", true),
                vol(2, G, G, "ext4", "boot", "/boot", true),
                vol(3, 2 * G, 600 * G, "btrfs", "fedora", "/sysroot", true),
                vol(4, 602 * G, 250 * G, "ext4", "Games", "", false),
            ],
            health: udisks::Health {
                supported: true,
                temperature: 273.15 + 38.0,
                power_on_hours: 1834,
                selftest: "success".into(),
                nvme: true,
                ..Default::default()
            },
            system: true,
        };
        let stick = Drive {
            path: "/d1".into(),
            model: "Ultra Fit".into(),
            vendor: "SanDisk".into(),
            serial: String::new(),
            size: 64 * G,
            removable: true,
            ejectable: true,
            can_power_off: true,
            media: true,
            rotational: false,
            connection: "usb".into(),
            block: Some("/b9".into()),
            device: "/dev/sda".into(),
            table: Some("dos".into()),
            volumes: vec![],
            health: Default::default(),
            system: false,
        };
        app.drives = Ok(vec![internal, stick]);
        app.sel = Some(Sel::Volume(3));
        let _ = ferrite_ui::render_png(&mut app, 1000, 680, &dir.join("disks.png"));
        app.dialog = Some(Dialog::Format {
            target: Box::new(Target::Free {
                table: "/b0".into(),
                offset: 852 * G,
                size: 148 * G,
            }),
            fs: 0,
            label: "Backup".into(),
            size_gb: "148.0".into(),
            first: false,
        });
        let _ = ferrite_ui::render_png(&mut app, 1000, 680, &dir.join("disks-new.png"));
        return;
    }
    app.reload();
    let options = WindowOptions {
        title: "Disks".into(),
        app_id: "org.ferrite.Disks".into(),
        size: (1000, 680),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-disks: {e}");
        std::process::exit(1);
    }
}
