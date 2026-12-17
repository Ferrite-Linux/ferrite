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

/// Where imported bookmarks go.
fn collections() -> PathBuf {
    home().join(".local/share/ferrite/bookmarks")
}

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
                        Ok(c) => format!(
                            "Copied {} files to {}. Skipped {} links or special files.{}",
                            c.files,
                            c.dir.display(),
                            c.skipped,
                            c.problems()
                        ),
                        Err(e) => format!("Nothing was copied. {e}"),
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
        let folder = collections();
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
                        move || crate::bookmarks::import(&path, &collections()),
                        |s, res| {
                            s.setup.busy = false;
                            match res {
                                Ok(page) => {
                                    let page = page.to_string_lossy().into_owned();
                                    let _ = apps::spawn_detached("firefox", &[page]);
                                    s.say("Bookmarks saved", true);
                                }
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

/// What a copy came to.
#[derive(Debug, Default)]
pub(super) struct Copied {
    pub dir: PathBuf,
    pub files: usize,
    /// Links and special files, which aren't copied.
    pub skipped: usize,
    /// Files and folders that couldn't be read, or that the destination's
    /// file system can't hold. The rest of the copy goes on without them.
    pub failed: usize,
}

impl Copied {
    /// " 3 items couldn't be copied." or nothing.
    pub fn problems(&self) -> String {
        match self.failed {
            0 => String::new(),
            1 => " 1 item couldn't be copied.".into(),
            n => format!(" {n} items couldn't be copied."),
        }
    }
}

/// `source` and `destination`, if one can be copied into the other.
fn checked(source: &Path, destination: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let source = source.canonicalize()?;
    let destination = destination.canonicalize()?;
    if !source.is_dir() || !destination.is_dir() || destination.starts_with(&source) {
        return Err(io::Error::other(
            "Choose a destination outside the source folder.",
        ));
    }
    Ok((source, destination))
}

fn private_dir(p: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(p)
}

/// Copy `source` into a new numbered folder in `destination`.
pub(super) fn copy_tree(source: &Path, destination: &Path) -> io::Result<Copied> {
    let (source, destination) = checked(source, destination)?;
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("Choose a single folder."))?
        .to_string_lossy();
    let mut counter = 1;
    let root = loop {
        let dir = destination.join(format!("{name} - Ferrite copy {counter}"));
        match private_dir(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => counter += 1,
            Err(e) => return Err(e),
        }
    };
    fill(&source, &root)
}

/// Copy `source` to the new folder `root`.
pub(super) fn copy_to(source: &Path, root: &Path) -> io::Result<Copied> {
    let parent = root.parent().unwrap_or(root);
    let (source, _) = checked(source, parent)?;
    private_dir(root)?;
    fill(&source, root)
}

/// Copy what's in `source` into `root`, a folder made for it. If the copy
/// can't go on (drive full or unplugged), `root` is removed again: half a
/// copy looks like a whole one and takes up space.
fn fill(source: &Path, root: &Path) -> io::Result<Copied> {
    let mut done = Copied {
        dir: root.to_owned(),
        ..Default::default()
    };
    match fill_from(source, root, &mut done) {
        Ok(()) => Ok(done),
        Err(e) => {
            let _ = fs::remove_dir_all(root);
            Err(e)
        }
    }
}

fn fill_from(source: &Path, root: &Path, done: &mut Copied) -> io::Result<()> {
    let mut stack = vec![(fs::read_dir(source)?, root.to_owned())];
    while let Some((entries, to)) = stack.pop() {
        for entry in entries {
            let Ok(entry) = entry else {
                done.failed += 1;
                continue;
            };
            let (from, out) = (entry.path(), to.join(entry.file_name()));
            match entry.file_type() {
                Ok(t) if t.is_dir() => match fs::read_dir(&from) {
                    Ok(inside) => match private_dir(&out) {
                        Ok(()) => stack.push((inside, out)),
                        Err(e) if only_this_one(&e) => done.failed += 1,
                        Err(e) => return Err(e),
                    },
                    Err(e) => done.unreadable(&e),
                },
                Ok(t) if t.is_file() => copy_file(&from, &out, done)?,
                Ok(_) => done.skipped += 1,
                Err(e) => done.unreadable(&e),
            }
        }
    }
    Ok(())
}

impl Copied {
    /// Something in the source couldn't be read. Deleted since the folder was
    /// listed (a browser's temporary files) is nothing to report.
    fn unreadable(&mut self, e: &io::Error) {
        if e.kind() != io::ErrorKind::NotFound {
            self.failed += 1;
        }
    }
}

/// Is a failed write about this one file (a name or size the destination's
/// file system doesn't allow), not about the whole drive?
fn only_this_one(e: &io::Error) -> bool {
    use io::ErrorKind as K;
    matches!(
        e.kind(),
        K::InvalidInput | K::InvalidFilename | K::AlreadyExists | K::FileTooLarge
    )
}

/// Copy one file. Errors only when the destination can't take any more.
fn copy_file(from: &Path, out: &Path, done: &mut Copied) -> io::Result<()> {
    use io::{Read, Write};
    let mut src = match fs::File::open(from) {
        Ok(f) => f,
        Err(e) => {
            done.unreadable(&e);
            return Ok(());
        }
    };
    let mut dst = match fs::File::create_new(out) {
        Ok(f) => f,
        Err(e) if only_this_one(&e) => {
            done.failed += 1;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                done.failed += 1;
                return fs::remove_file(out);
            }
        };
        match dst.write_all(&buf[..n]) {
            Ok(()) => {}
            Err(e) if only_this_one(&e) => {
                done.failed += 1;
                return fs::remove_file(out);
            }
            Err(e) => return Err(e),
        }
    }
    dst.sync_all()?;
    done.files += 1;
    Ok(())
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
    let a = copy_tree(&source, &root).unwrap();
    assert_eq!((a.files, a.skipped, a.failed), (1, 1, 0));
    let b = copy_tree(&source, &root).unwrap();
    assert_ne!(a.dir, b.dir);
    assert_eq!(fs::read(a.dir.join("a")).unwrap(), b"hello");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_bad_file_does_not_stop_a_copy() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("ferrite-bad-{}", std::process::id()));
    let source = root.join("Home");
    fs::create_dir_all(source.join("closed")).unwrap();
    for name in ["a", "locked", "z"] {
        fs::write(source.join(name), name).unwrap();
    }
    let closed = |mode| {
        for p in ["locked", "closed"] {
            fs::set_permissions(source.join(p), fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    closed(0o000);
    // Root reads everything; nothing to see then.
    let root_user = fs::read(source.join("locked")).is_ok();
    let c = copy_tree(&source, &root).unwrap();
    closed(0o700);
    assert_eq!(fs::read(c.dir.join("a")).unwrap(), b"a");
    assert_eq!(fs::read(c.dir.join("z")).unwrap(), b"z");
    if !root_user {
        assert_eq!((c.files, c.failed), (2, 2));
        assert!(!c.dir.join("locked").exists());
    }
    fs::remove_dir_all(root).unwrap();
}
