//! First-run shortcuts and non-destructive transfers between mounted folders.
use super::{Page, Settings};
use ferrite_desktop::apps;
use ferrite_ui::{
    ButtonKind, Ui,
    picker::{FilePicker, Picked, home},
};
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Setup {
    picker: Option<FilePicker>,
    source: Option<PathBuf>,
    destination: Option<PathBuf>,
    busy: bool,
    importing: bool,
    scheduled: bool,
    daily_status: String,
    status: String,
    apps: Vec<Choice>,
}

struct Choice {
    label: &'static str,
    mime: &'static str,
    options: Vec<apps::DesktopApp>,
    current: Option<String>,
    expanded: bool,
}

const TYPES: &[(&str, &str)] = &[
    ("HTTP links", "x-scheme-handler/http"),
    ("HTTPS links", "x-scheme-handler/https"),
    ("Email", "x-scheme-handler/mailto"),
    ("PDF documents", "application/pdf"),
    ("Text", "text/plain"),
    ("JPEG pictures", "image/jpeg"),
    ("PNG pictures", "image/png"),
    ("MP3 music", "audio/mpeg"),
    ("MP4 videos", "video/mp4"),
];

impl Settings {
    pub(super) fn load_choices(&mut self) {
        self.setup.scheduled = crate::backup::enabled();
        self.setup.daily_status = crate::backup::status();
        self.bg(
            || {
                TYPES
                    .iter()
                    .map(|&(label, mime)| Choice {
                        label,
                        mime,
                        options: apps::apps_for(mime),
                        current: apps::default_app(mime).map(|a| a.id),
                        expanded: false,
                    })
                    .collect()
            },
            |s, choices| s.setup.apps = choices,
        );
    }

    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        ui.page_header(
            "Welcome to Ferrite",
            "Start with your files, your favourite apps and a familiar desktop.",
        );
        ui.group("tour", |ui| {
            if ui.list_row(
                "look",
                "Choose your desktop",
                "Ferrite, Classic or Dock",
                false,
            ) {
                self.open(Page::Appearance);
            }
            if ui.list_row(
                "commands",
                "Learn the shortcuts",
                "Find apps with Super, preview a selected file with Space",
                false,
            ) {
                self.open(Page::Shortcuts);
            }
        });
        ui.section("Transfer, back up or restore files");
        ui.hint("Choose a folder from this computer or a mounted drive. Ferrite copies it into a new folder. Links and special files are skipped. Use a separate drive for backups.");
        let setup = &mut self.setup;
        ui.group("transfer", |ui| {
            for (source, key, title, path) in [
                (true, "from", "Copy from", &setup.source),
                (false, "to", "Save a copy in", &setup.destination),
            ] {
                let detail = path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Choose a folder…".into());
                if ui.list_row(key, title, &detail, false) && !setup.busy {
                    setup.picker = Some(FilePicker::folder(title, Some(home())));
                    self.picking_source = source;
                }
            }
        });
        if ui.button(
            if setup.busy {
                "Copying…"
            } else {
                "Create a copy"
            },
            ButtonKind::Primary,
            !setup.busy && setup.source.is_some() && setup.destination.is_some(),
        ) && let (Some(src), Some(dst)) = (setup.source.clone(), setup.destination.clone())
        {
            setup.busy = true;
            setup.status = "Keep Settings open until copying finishes.".into();
            self.bg(
                move || copy_tree(&src, &dst),
                |s, result| {
                    s.setup.busy = false;
                    s.setup.status = match result {
                        Ok((dir, n, skipped)) => format!(
                            "Copied {n} files to {}. Skipped {skipped} links or special files.",
                            dir.display()
                        ),
                        Err(e) => format!("Copy incomplete. {e}"),
                    };
                },
            );
        }
        if !self.setup.status.is_empty() {
            ui.hint(&self.setup.status);
        }
        ui.section("Daily backups");
        ui.hint("Each day saves a separate full copy while signed in. Choose the folders above and keep enough free space. Old versions stay until you remove them. Restore by copying a saved version to a new folder.");
        let setup = &mut self.setup;
        if !setup.daily_status.is_empty() {
            ui.hint(&setup.daily_status);
        }
        if ui.button(
            if setup.scheduled {
                "Stop daily backups"
            } else {
                "Back up daily"
            },
            ButtonKind::Secondary,
            !setup.busy
                && (setup.scheduled || (setup.source.is_some() && setup.destination.is_some())),
        ) {
            let stop = setup.scheduled;
            let paths = setup.source.clone().zip(setup.destination.clone());
            setup.busy = true;
            self.bg(
                move || {
                    if stop {
                        crate::backup::disable()
                    } else if let Some((src, dst)) = paths {
                        crate::backup::enable(&src, &dst)
                    } else {
                        Err(io::Error::other("Choose two folders."))
                    }
                },
                move |s, result| {
                    s.setup.busy = false;
                    s.setup.scheduled = crate::backup::enabled();
                    s.setup.daily_status = match result {
                        Ok(()) if stop => "Daily backups stopped.".into(),
                        Ok(()) => "Scheduled for midnight or the next sign-in.".into(),
                        Err(e) => e.to_string(),
                    };
                },
            );
        }
        ui.section("Browser bookmarks");
        ui.hint("Choose the HTML export from your old browser. Ferrite saves web links as a new collection. Open it here or import it into your browser.");
        if ui.button("Import bookmarks…", ButtonKind::Secondary, !self.setup.busy) {
            self.setup.importing = true;
            self.setup.picker = Some(FilePicker::open(
                "Import bookmarks",
                &["html", "htm"],
                Some(home()),
            ));
        }
        let folder = home().join(".local/share/ferrite/bookmarks");
        if folder.is_dir() && ui.button("Show collections", ButtonKind::Secondary, true) {
            let _ = apps::spawn_detached("ferrite-files", &[folder.to_string_lossy().into_owned()]);
        }
        ui.section("Default applications");
        if self.setup.apps.is_empty() {
            ui.loading("Checking installed apps…");
        }
        let mut failure = None;
        ui.group("defaults", |ui| {
            for choice in &mut self.setup.apps {
                let current = choice
                    .options
                    .iter()
                    .find(|app| Some(&app.id) == choice.current.as_ref())
                    .map(|app| app.name.as_str())
                    .unwrap_or("No default");
                if ui.list_row(choice.mime, choice.label, current, choice.expanded) {
                    choice.expanded = !choice.expanded;
                }
                if choice.expanded {
                    if choice.options.is_empty() {
                        ui.hint("Install a compatible application in Osmium.");
                    }
                    for app in &choice.options {
                        if ui.list_row(
                            &format!("{}-{}", choice.mime, app.id),
                            &app.name,
                            "",
                            choice.current.as_ref() == Some(&app.id),
                        ) {
                            let result = apps::set_default(choice.mime, &app.id);
                            match result {
                                Ok(()) => {
                                    choice.current = Some(app.id.clone());
                                    choice.expanded = false;
                                }
                                Err(e) => failure = Some(e.to_string()),
                            }
                        }
                    }
                }
            }
        });
        if let Some(msg) = failure {
            self.say(msg, false);
        }
    }

    pub(super) fn transfer_picker(&mut self, ui: &mut Ui) {
        if let Some(p) = &mut self.setup.picker {
            match ui.file_picker(p) {
                Picked::Nothing => return,
                Picked::Cancel => {}
                Picked::Path(path) if self.setup.importing => {
                    self.setup.busy = true;
                    self.bg(
                        move || {
                            std::process::Command::new("/usr/libexec/ferrite-bookmarks")
                                .arg(path)
                                .output()
                        },
                        |s, res| {
                            s.setup.busy = false;
                            match res {
                                Ok(o) if o.status.success() => {
                                    let path = String::from_utf8_lossy(&o.stdout).trim().to_owned();
                                    let _ = apps::spawn_detached("firefox", &[path]);
                                    s.say("Bookmarks saved", true);
                                }
                                Ok(o) => s.say(
                                    String::from_utf8_lossy(&o.stderr).trim().to_owned(),
                                    false,
                                ),
                                Err(e) => s.say(e.to_string(), false),
                            }
                        },
                    );
                }
                Picked::Path(path) => {
                    if self.picking_source {
                        self.setup.source = Some(path)
                    } else {
                        self.setup.destination = Some(path)
                    }
                    self.setup.status.clear();
                }
            }
            self.setup.picker = None;
            self.setup.importing = false;
        }
    }
}

pub(super) fn copy_tree(source: &Path, destination: &Path) -> io::Result<(PathBuf, usize, usize)> {
    let source = source.canonicalize()?;
    let destination = destination.canonicalize()?;
    if !source.is_dir() || !destination.is_dir() || destination.starts_with(&source) {
        return Err(io::Error::other(
            "Choose a destination outside the source folder.",
        ));
    }
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("Choose a single folder."))?
        .to_string_lossy();
    let mut counter = 1;
    let private = |p: &Path| fs::DirBuilder::new().mode(0o700).create(p);
    let root = loop {
        let dir = destination.join(format!("{name} - Ferrite copy {counter}"));
        match private(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => counter += 1,
            Err(e) => return Err(e),
        }
    };
    let mut stack = vec![(source, root.clone())];
    let (mut copied, mut skipped) = (0, 0);
    while let Some((from, to)) = stack.pop() {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            let out = to.join(entry.file_name());
            if ty.is_dir() {
                private(&out)?;
                stack.push((entry.path(), out));
            } else if ty.is_file() {
                let mut src = fs::File::open(entry.path())?;
                let mut dst = fs::File::create_new(out)?;
                io::copy(&mut src, &mut dst)?;
                dst.sync_all()?;
                copied += 1;
            } else {
                skipped += 1;
            }
        }
    }
    Ok((root, copied, skipped))
}

#[test]
fn copies_never_merge_or_recurse() {
    let root = std::env::temp_dir().join(format!("ferrite-copy-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join("Pictures");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a"), b"hello").unwrap();
    std::os::unix::fs::symlink(&root, source.join("loop")).unwrap();
    assert!(copy_tree(&source, &source).is_err());
    let (a, n, k) = copy_tree(&source, &root).unwrap();
    assert_eq!((n, k), (1, 1));
    let (b, _, _) = copy_tree(&source, &root).unwrap();
    assert_ne!(a, b);
    assert_eq!(fs::read(a.join("a")).unwrap(), b"hello");
    fs::remove_dir_all(root).unwrap();
}
