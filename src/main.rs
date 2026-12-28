#![windows_subsystem = "windows"]

use eframe::egui::{self, Align, Color32, Layout, RichText};
use reelmend::drive::Drive;
use reelmend::progress::Progress;
use reelmend::repair::{Clip, Outcome, State, check, repair, salvage};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

const NAME: &str = "Reelmend";
const FOLDER_KEY: &str = "folder";
/// Each job already uses several processor cores.
const JOBS_AT_ONCE: usize = 2;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([820.0, 600.0])
            .with_min_inner_size([560.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct App {
    /// Where repaired videos go. `None`: next to each original.
    folder: Option<PathBuf>,
    /// Where the videos were before they were recovered. Nothing is saved there.
    /// Not remembered: Windows can give its letter to another drive.
    lost_from: Option<Drive>,
    /// The drives to choose from, as they were when the menu was opened.
    drives: Vec<Drive>,
    rows: Vec<Row>,
}

struct Row {
    path: PathBuf,
    state: Option<State>,
    clip: Option<(String, Clip)>,
    quarter_turns: u8,
    job: Option<Job>,
    result: Option<Result<Outcome, String>>,
}

enum Job {
    Waiting(Task),
    Running {
        task: Task,
        progress: Arc<Progress>,
        done: Receiver<io::Result<Done>>,
        thread: JoinHandle<()>,
    },
}

#[derive(Clone)]
enum Task {
    Check,
    OpenClip(PathBuf),
    Repair,
}

enum Done {
    Checked(State),
    Opened(Option<Clip>),
    Repaired(Outcome),
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        let folder = cc
            .storage
            .and_then(|s| s.get_string(FOLDER_KEY))
            .filter(|f| !f.is_empty())
            .map(PathBuf::from);
        let mut app = Self {
            folder,
            lost_from: None,
            drives: Vec::new(),
            rows: Vec::new(),
        };
        app.add(std::env::args_os().skip(1).map(PathBuf::from));
        app
    }

    fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if self.rows.iter().all(|row| row.path != path) {
                let job = Some(Job::Waiting(Task::Check));
                self.rows.push(Row {
                    path,
                    state: None,
                    clip: None,
                    quarter_turns: 0,
                    job,
                    result: None,
                });
            }
        }
    }

    /// Collects finished jobs and starts waiting ones.
    fn run_jobs(&mut self) {
        let mut opened = None;
        for row in &mut self.rows {
            if let Some((name, clip)) = row.collect() {
                opened = Some((name, clip, row.kind()));
            }
        }
        // Files of the same type usually come from the same phone, so one clip
        // fits them all.
        if let Some((name, clip, kind)) = opened {
            for row in &mut self.rows {
                if row.state == Some(State::NeedsClip) && row.clip.is_none() && row.kind() == kind {
                    row.set_clip(name.clone(), clip.clone());
                }
            }
        }
        let running = self
            .rows
            .iter()
            .filter(|r| matches!(r.job, Some(Job::Running { .. })))
            .count();
        let waiting = self
            .rows
            .iter_mut()
            .filter(|r| matches!(r.job, Some(Job::Waiting(_))));
        for row in waiting.take(JOBS_AT_ONCE.saturating_sub(running)) {
            row.start(self.folder.as_deref(), self.lost_from.clone());
        }
    }

    fn top(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Add videos…").clicked() {
                let picked = rfd::FileDialog::new()
                    .add_filter("Videos", &["mp4", "mov", "m4v", "3gp"])
                    .add_filter("All files", &["*"])
                    .pick_files();
                self.add(picked.unwrap_or_default());
            }
            ui.label("or drag them into this window");
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Save repaired videos:");
            if ui.button("Change…").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.folder = Some(folder);
            }
            if self.folder.is_some() && ui.button("Next to originals").clicked() {
                self.folder = None;
            }
            let place = self
                .folder
                .as_ref()
                .map_or("next to each original".into(), |f| f.display().to_string());
            ui.add(egui::Label::new(RichText::new(place).strong()).truncate());
        });
        ui.add_space(4.0);
        // A running repair already has its folder, so a new choice would come too late.
        let repairing = self.rows.iter().any(Row::is_repairing);
        ui.add_enabled_ui(!repairing, |ui| self.lost_from(ui))
            .response
            .on_disabled_hover_text("You can change this when the repairs are done.");
        ui.add_space(8.0);
    }

    fn lost_from(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Videos were lost from:");
            let menu = ui.menu_button("Choose…", |ui| {
                // The menu gets its width before the drives are listed.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for drive in &self.drives {
                    if ui.button(drive.name()).clicked() {
                        self.lost_from = Some(drive.clone());
                        ui.close();
                    }
                }
            });
            if menu.response.clicked() {
                self.drives = Drive::list();
            }
            if let Some(name) = self.lost_from.as_ref().map(Drive::name) {
                ui.strong(name);
                if ui.button("Clear").clicked() {
                    self.lost_from = None;
                }
                ui.weak("Nothing will be saved there.");
            } else {
                ui.weak("Choose the drive to make sure nothing is saved there.");
            }
        });
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        let ready = self.rows.iter().filter(|r| r.can_repair()).count();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let text = match ready {
                0 => "Repair".into(),
                1 => "Repair 1 video".into(),
                _ => format!("Repair {ready} videos"),
            };
            if ui
                .add_enabled(ready > 0, egui::Button::new(RichText::new(text).strong()))
                .clicked()
            {
                for row in self.rows.iter_mut().filter(|r| r.can_repair()) {
                    row.job = Some(Job::Waiting(Task::Repair));
                }
            }
            ui.weak("Your originals are never changed.");
        });
        ui.add_space(8.0);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        self.add(dropped);
        self.run_jobs();
        if self.rows.iter().any(|r| r.job.is_some()) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| self.top(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            if self.rows.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.weak("Add the broken videos to see what can be saved.")
                });
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    self.rows.retain_mut(|row| {
                        let keep = ui.push_id(row.path.clone(), |ui| row.show(ui)).inner;
                        ui.add_space(4.0);
                        keep
                    });
                });
        });
        // A click can start a job or change something already drawn above it.
        if ui.input(|i| !i.events.is_empty()) {
            ui.ctx().request_repaint();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let folder = self.folder.as_ref().map(|f| f.display().to_string());
        storage.set_string(FOLDER_KEY, folder.unwrap_or_default());
    }

    /// Lets running repairs clean up their unfinished files.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let jobs: Vec<Job> = self.rows.iter_mut().filter_map(|r| r.job.take()).collect();
        for job in &jobs {
            job.cancel();
        }
        for job in jobs {
            if let Job::Running { thread, .. } = job {
                let _ = thread.join();
            }
        }
    }
}

impl Job {
    fn cancel(&self) {
        if let Job::Running { progress, .. } = self {
            progress.cancel();
        }
    }
}

impl Row {
    fn can_repair(&self) -> bool {
        self.job.is_none()
            && !matches!(self.result, Some(Ok(_)))
            && match self.state {
                Some(State::Repairable { .. }) => true,
                Some(State::NeedsClip) => self.clip.is_some(),
                _ => false,
            }
    }

    fn is_repairing(&self) -> bool {
        matches!(
            self.job,
            Some(Job::Running {
                task: Task::Repair,
                ..
            })
        )
    }

    /// The file name extension, which tells iPhone videos from others.
    fn kind(&self) -> String {
        self.path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    }

    fn set_clip(&mut self, name: String, clip: Clip) {
        self.quarter_turns = clip.quarter_turns();
        self.clip = Some((name, clip));
        self.result = None;
    }

    fn start(&mut self, folder: Option<&Path>, lost_from: Option<Drive>) {
        let Some(Job::Waiting(task)) = self.job.take() else {
            return;
        };
        self.result = None;
        let progress = Arc::new(Progress::default());
        let (sender, done) = channel();
        let folder = folder
            .or(self.path.parent())
            .unwrap_or(Path::new(""))
            .to_path_buf();
        let clip = self
            .clip
            .as_ref()
            .filter(|_| self.state == Some(State::NeedsClip))
            .map(|c| c.1.clone());
        let (path, turns, work, reported) = (
            self.path.clone(),
            self.quarter_turns,
            task.clone(),
            progress.clone(),
        );
        let thread = std::thread::spawn(move || {
            let result = match (work, clip) {
                (Task::Check, _) => check(&path, &reported).map(Done::Checked),
                (Task::OpenClip(path), _) => Clip::open(&path).map(Done::Opened),
                (Task::Repair, Some(clip)) => {
                    salvage(&path, &clip, turns, &folder, lost_from.as_ref(), &reported)
                        .map(Done::Repaired)
                }
                (Task::Repair, None) => {
                    repair(&path, &folder, lost_from.as_ref(), &reported).map(Done::Repaired)
                }
            };
            let _ = sender.send(result);
        });
        self.job = Some(Job::Running {
            task,
            progress,
            done,
            thread,
        });
    }

    /// Takes in the result of a finished job. Returns a clip that was opened.
    fn collect(&mut self) -> Option<(String, Clip)> {
        let Some(Job::Running { done, task, .. }) = &self.job else {
            return None;
        };
        let received = match done.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err("This file made the app stumble. Nothing was saved.".into())
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::Interrupted => {
                self.job = None;
                return None;
            }
            Ok(Err(error)) => Err(explain(&error)),
            Ok(Ok(done)) => Ok(done),
        };
        let clip_name = match task {
            Task::OpenClip(path) => file_name(path),
            _ => String::new(),
        };
        self.job = None;
        match received {
            Ok(Done::Checked(state)) => self.state = Some(state),
            Ok(Done::Repaired(outcome)) => self.result = Some(Ok(outcome)),
            Ok(Done::Opened(Some(clip))) => {
                self.set_clip(clip_name.clone(), clip.clone());
                return Some((clip_name, clip));
            }
            Ok(Done::Opened(None)) => {
                self.result = Some(Err(format!(
                    "{clip_name} can't be used. Choose a video that plays."
                )));
            }
            Err(message) => self.result = Some(Err(message)),
        }
        None
    }

    /// Draws the row. Returns false if it should be removed.
    fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut keep = true;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.job.is_none() && ui.small_button("Remove").clicked() {
                        keep = false;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let name = egui::Label::new(RichText::new(file_name(&self.path)).strong())
                            .truncate();
                        ui.add(name).on_hover_text(self.path.display().to_string());
                    });
                });
            });
            self.show_status(ui);
            if self.job.is_none() && self.state == Some(State::NeedsClip) {
                self.show_clip(ui);
            }
            match &self.result {
                Some(Ok(outcome)) => {
                    show_outcome(ui, outcome, self.state == Some(State::NeedsClip))
                }
                Some(Err(message)) => _ = ui.colored_label(ui.visuals().error_fg_color, message),
                None => {}
            }
        });
        keep
    }

    fn show_status(&mut self, ui: &mut egui::Ui) {
        if let Some(job) = &self.job {
            let (task, share) = match job {
                Job::Waiting(task) => (task, None),
                Job::Running { task, progress, .. } => (task, Some(progress.share())),
            };
            let mut cancelled = false;
            ui.horizontal(|ui| {
                match (task, share) {
                    (_, None) => _ = ui.weak("Waiting…"),
                    (Task::Check, _) => _ = ui.label("Checking…"),
                    (Task::OpenClip(_), _) => _ = ui.label("Opening the clip…"),
                    (Task::Repair, _) => _ = ui.label("Repairing…"),
                }
                if let Some(share) = share {
                    ui.add(
                        egui::ProgressBar::new(share)
                            .desired_width(240.0)
                            .show_percentage(),
                    );
                }
                cancelled = matches!(task, Task::Repair) && ui.button("Cancel").clicked();
            });
            if cancelled {
                job.cancel();
                if matches!(job, Job::Waiting(_)) {
                    self.job = None;
                }
            }
            return;
        }
        let green = if ui.visuals().dark_mode {
            Color32::LIGHT_GREEN
        } else {
            Color32::DARK_GREEN
        };
        match &self.state {
            // Repaired rows say what was saved instead.
            _ if matches!(self.result, Some(Ok(_))) => {}
            Some(State::Fine) => {
                ui.horizontal(|ui| {
                    ui.colored_label(green, "Looks fine.");
                    ui.weak("This was a quick check. If the video plays badly, check all of it.");
                    if ui.button("Check fully").clicked() {
                        self.job = Some(Job::Waiting(Task::Repair));
                    }
                });
            }
            Some(State::Repairable { kept, total }) if clock(*kept) == clock(*total) => {
                ui.label(format!(
                    "Can be repaired: nearly all of its {}.",
                    clock(*total)
                ));
            }
            Some(State::Repairable { kept, total }) => {
                ui.label(format!(
                    "Can be repaired: about {} of {}.",
                    clock(*kept),
                    clock(*total)
                ));
            }
            Some(State::NeedsClip) if self.clip.is_some() => _ = ui.label("Ready to repair."),
            Some(State::NeedsClip) => {
                ui.label(
                    "The part that says how to play this video is lost. Choose a video that still plays, \
                     from the same phone with the same settings, to fill it in.",
                );
            }
            Some(State::NothingToSave) => {
                _ = ui.label("Nothing can be saved: none of the footage is left.")
            }
            None => {}
        }
    }

    fn show_clip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some((name, _)) = &self.clip {
                ui.label("Healthy clip:");
                ui.strong(name);
            }
            if ui.button("Choose clip…").clicked() {
                let picked = rfd::FileDialog::new()
                    .add_filter("Videos", &["mp4", "mov", "m4v", "3gp"])
                    .pick_file();
                if let Some(path) = picked {
                    self.job = Some(Job::Waiting(Task::OpenClip(path)));
                }
            }
            if self.clip.is_some() {
                let name = |turns| ["None", "90° right", "180°", "90° left"][turns as usize];
                let before = self.quarter_turns;
                ui.label("Rotate:");
                egui::ComboBox::from_id_salt("rotate")
                    .selected_text(name(before))
                    .show_ui(ui, |ui| {
                        for turns in 0..4 {
                            ui.selectable_value(&mut self.quarter_turns, turns, name(turns));
                        }
                    });
                if self.quarter_turns != before {
                    self.result = None;
                }
            }
        });
    }
}

fn show_outcome(ui: &mut egui::Ui, outcome: &Outcome, without_index: bool) {
    if outcome.saved.is_empty() {
        ui.label(match (without_index, outcome.cuts.is_empty()) {
            (true, _) if outcome.notes.is_empty() => {
                "No footage was found. Either none is left, or the clip isn't from the same phone and settings."
            }
            (true, _) => "Nothing longer than a second was found.",
            (false, true) => "The full check found no damage, so nothing was saved.",
            (false, false) => "Nothing could be saved.",
        });
    }
    for saved in &outcome.saved {
        ui.horizontal(|ui| {
            ui.label("Saved:");
            if ui.link(file_name(&saved.path)).clicked() {
                explorer(&format!("\"{}\"", saved.path.display()));
            }
            ui.label(format!("({})", clock(saved.seconds)));
            if ui.small_button("Show in folder").clicked() {
                explorer(&format!("/select,\"{}\"", saved.path.display()));
            }
        });
    }
    if !outcome.saved.is_empty() && !outcome.cuts.is_empty() {
        const MOST: usize = 5;
        let cuts = outcome
            .cuts
            .iter()
            .take(MOST)
            .map(|c| format!("{:.1} s at {}", c.end - c.start, clock(c.start)));
        let mut text = cuts.collect::<Vec<_>>().join(", ");
        if outcome.cuts.len() > MOST {
            text += &format!(" and {} more", outcome.cuts.len() - MOST);
        }
        ui.label(format!("Cut out: {text}."));
    }
    for note in &outcome.notes {
        ui.label(note);
    }
}

fn explorer(argument: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer")
        .raw_arg(argument)
        .spawn();
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

fn explain(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "The file or folder isn't there any more.".into(),
        io::ErrorKind::PermissionDenied => {
            "Windows doesn't allow access to the file or folder.".into()
        }
        io::ErrorKind::StorageFull => "The disk you're saving to is full.".into(),
        io::ErrorKind::InvalidData => "This isn't a video the app can handle.".into(),
        // Already written for the user.
        io::ErrorKind::Other => error.to_string(),
        _ => format!("It can't be read or saved: {error}"),
    }
}
