//! One video in the list: its jobs, what it needs next, and how it is drawn.

use crate::look::{self, Icon, icon_button};
use eframe::egui::{self, Align, Button, Color32, Label, Layout, Margin, Sense, vec2};
use reelmend::drive::Drive;
use reelmend::progress::Progress;
use reelmend::repair::{Clip, Outcome, Saved, State, check, repair, salvage};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;

pub struct Row {
    pub path: PathBuf,
    pub state: Option<State>,
    pub clip: Option<(String, Clip)>,
    pub quarter_turns: u8,
    pub job: Option<Job>,
    pub result: Option<Result<Outcome, String>>,
    /// Why the healthy video that was chosen last can't be used.
    clip_problem: Option<String>,
    /// Its details are showing.
    open: bool,
}

/// A finished job that matters outside its row.
pub enum Finished {
    Repair,
    /// A healthy video was opened.
    Clip(String, Box<Clip>),
}

/// What was asked for in a row but is up to the window.
pub enum Asked {
    Remove,
    Repair,
}

/// What a video needs next. The list is split into these, in this order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    NeedsYou,
    Working,
    Ready,
    Done,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::NeedsYou, Group::Working, Group::Ready, Group::Done];

    pub fn title(self) -> &'static str {
        match self {
            Group::NeedsYou => "Needs you",
            Group::Working => "Working",
            Group::Ready => "Ready",
            Group::Done => "Done",
        }
    }
}

fn group_of(
    task: Option<&Task>,
    state: Option<&State>,
    has_clip: bool,
    result: Option<&Result<Outcome, String>>,
) -> Group {
    // Opening a healthy video is quick, so the row stays where it is.
    if matches!(task, Some(Task::Check | Task::Repair)) {
        return Group::Working;
    }
    let needs_clip = state == Some(&State::NeedsClip);
    match result {
        Some(Err(_)) => Group::NeedsYou,
        // The healthy video may not match.
        Some(Ok(o)) if needs_clip && o.saved.is_empty() && o.notes.is_empty() => Group::NeedsYou,
        Some(Ok(_)) => Group::Done,
        None if needs_clip && !has_clip => Group::NeedsYou,
        None => match state {
            Some(State::NeedsClip | State::Repairable { .. }) => Group::Ready,
            _ => Group::Done,
        },
    }
}

pub enum Job {
    Waiting(Task),
    Running {
        task: Task,
        progress: Arc<Progress>,
        done: Receiver<io::Result<Done>>,
        thread: JoinHandle<()>,
    },
}

#[derive(Clone)]
pub enum Task {
    Check,
    OpenClip(PathBuf),
    Repair,
}

pub enum Done {
    Checked(State),
    Opened(Option<Clip>),
    Repaired(Outcome),
}

impl Job {
    pub fn task(&self) -> &Task {
        match self {
            Job::Waiting(task) | Job::Running { task, .. } => task,
        }
    }

    pub fn cancel(&self) {
        if let Job::Running { progress, .. } = self {
            progress.cancel();
        }
    }
}

impl Row {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            state: None,
            clip: None,
            quarter_turns: 0,
            job: Some(Job::Waiting(Task::Check)),
            result: None,
            clip_problem: None,
            open: false,
        }
    }

    pub fn group(&self) -> Group {
        group_of(
            self.job.as_ref().map(Job::task),
            self.state.as_ref(),
            self.clip.is_some(),
            self.result.as_ref(),
        )
    }

    pub fn can_repair(&self) -> bool {
        self.job.is_none()
            && !matches!(self.result, Some(Ok(_)))
            && match self.state {
                Some(State::Repairable { .. }) => true,
                Some(State::NeedsClip) => self.clip.is_some(),
                // A full check that failed.
                Some(State::Fine) => self.result.is_some(),
                _ => false,
            }
    }

    pub fn queue_repair(&mut self) {
        self.job = Some(Job::Waiting(Task::Repair));
        self.result = None;
    }

    pub fn cancel(&mut self) {
        match &self.job {
            Some(Job::Waiting(_)) => self.job = None,
            Some(job) => job.cancel(),
            None => {}
        }
    }

    pub fn is_checking(&self) -> bool {
        matches!(self.job.as_ref().map(Job::task), Some(Task::Check))
    }

    pub fn is_repairing(&self) -> bool {
        matches!(
            self.job,
            Some(Job::Running {
                task: Task::Repair,
                ..
            })
        )
    }

    /// How much of a waiting or running repair is done.
    pub fn repair_share(&self) -> Option<f32> {
        match &self.job {
            Some(Job::Waiting(Task::Repair)) => Some(0.0),
            Some(Job::Running {
                task: Task::Repair,
                progress,
                ..
            }) => Some(progress.share()),
            _ => None,
        }
    }

    pub fn saved(&self) -> &[Saved] {
        match &self.result {
            Some(Ok(outcome)) => &outcome.saved,
            _ => &[],
        }
    }

    /// Has no healthy video, or found nothing with the one it has.
    pub fn needs_clip(&self) -> bool {
        self.state == Some(State::NeedsClip) && (self.clip.is_none() || self.found_nothing())
    }

    pub fn is_undamaged(&self) -> bool {
        let is_clean = |o: &Outcome| o.saved.is_empty() && o.cuts.is_empty();
        self.state != Some(State::NeedsClip)
            && matches!(&self.result, Some(Ok(outcome)) if is_clean(outcome))
    }

    /// The file name extension, which tells iPhone videos from others.
    pub fn kind(&self) -> String {
        self.path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    }

    pub fn set_clip(&mut self, name: String, clip: Clip) {
        self.quarter_turns = clip.quarter_turns();
        self.clip = Some((name, clip));
        self.clip_problem = None;
        self.result = None;
    }

    pub fn start(&mut self, folder: Option<&Path>, lost_from: Option<Drive>) {
        let Some(Job::Waiting(task)) = self.job.take() else {
            return;
        };
        match task {
            // The last result still counts if that video can't be used.
            Task::OpenClip(_) => self.clip_problem = None,
            _ => self.result = None,
        }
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

    /// Takes in the result of a finished job.
    pub fn collect(&mut self) -> Option<Finished> {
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
            Task::OpenClip(path) => Some(file_name(path)),
            _ => None,
        };
        self.job = None;
        if let Some(name) = clip_name {
            self.clip_problem = Some(match received {
                Ok(Done::Opened(Some(clip))) => return Some(Finished::Clip(name, Box::new(clip))),
                Err(message) => format!("{name} can't be used. {message}"),
                Ok(_) => format!("{name} can't be used. Choose a video that plays."),
            });
            return None;
        }
        match received {
            Ok(Done::Checked(state)) => self.state = Some(state),
            Ok(Done::Repaired(outcome)) => {
                self.result = Some(Ok(outcome));
                return Some(Finished::Repair);
            }
            Ok(Done::Opened(_)) => {}
            Err(message) => self.result = Some(Err(message)),
        }
        None
    }

    pub fn short_result(&self) -> String {
        if let Some(job) = &self.job {
            let waiting = matches!(job, Job::Waiting(_));
            return match job.task() {
                Task::OpenClip(_) => "Opening the healthy video…",
                _ if waiting => "Waiting…",
                Task::Check => "Checking…",
                Task::Repair => "Repairing…",
            }
            .into();
        }
        let needs_clip = self.state == Some(State::NeedsClip);
        match (&self.result, &self.state) {
            (Some(Ok(outcome)), _) => short_outcome(outcome, needs_clip),
            (Some(Err(_)), None) => "Can't be read".into(),
            (_, Some(State::NeedsClip)) if self.clip.is_none() => "Needs a healthy video".into(),
            (Some(Err(_)), _) => "Not repaired".into(),
            (None, Some(State::Fine)) => "Looks fine (quick check)".into(),
            (None, Some(State::Repairable { kept, total })) if clock(*kept) == clock(*total) => {
                format!("Can save nearly all of {}", clock(*total))
            }
            (None, Some(State::Repairable { kept, total })) => {
                format!("Can save about {} of {}", clock(*kept), clock(*total))
            }
            (None, Some(State::NeedsClip)) => "Ready to repair".into(),
            (None, Some(State::NothingToSave)) => "No footage left to save".into(),
            (None, None) => String::new(),
        }
    }

    fn icon(&self, c: &look::Colours) -> (Icon, Color32) {
        match self.group() {
            Group::NeedsYou if matches!(self.result, Some(Err(_))) => (Icon::Error, c.red),
            Group::NeedsYou => (Icon::Warning, c.amber),
            Group::Working => (Icon::Waiting, c.weak),
            Group::Ready => (Icon::Repair, c.blue_text),
            Group::Done => match (&self.result, &self.state) {
                (Some(Ok(o)), _) if !o.cuts.is_empty() || !o.notes.is_empty() => {
                    (Icon::Warning, c.amber)
                }
                (None, Some(State::NothingToSave)) => (Icon::Error, c.weak),
                _ => (Icon::Done, c.green),
            },
        }
    }

    /// Draws the row. Returns what the window has to do.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<Asked> {
        let c = look::colours(ui);
        let frame = egui::Frame::new()
            .fill(c.surface)
            .corner_radius(6)
            .inner_margin(Margin::symmetric(8, 6));
        frame
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let asked = self.show_line(ui);
                let body = egui::Frame::new().inner_margin(Margin {
                    left: 68,
                    right: 8,
                    ..Margin::ZERO
                });
                body.show(ui, |ui| {
                    self.show_remarks(ui);
                    if self.open {
                        self.show_details(ui);
                        ui.add_space(4.0);
                    }
                });
                asked
            })
            .inner
    }

    /// The line that always shows. Its parts are at the same place in every row.
    fn show_line(&mut self, ui: &mut egui::Ui) -> Option<Asked> {
        const ACTION: f32 = 116.0;
        let c = look::colours(ui);
        let name = file_name(&self.path);
        let mut asked = None;

        let line =
            egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), look::HEIGHT));
        // The arrow does the same and can be reached with the keyboard.
        let mut toggled = ui
            .interact(line, ui.scope_id().with("line"), Sense::CLICK)
            .clicked();
        ui.horizontal(|ui| {
            let (arrow, verb) = if self.open {
                (Icon::Open, "Hide")
            } else {
                (Icon::Closed, "Show")
            };
            toggled |= icon_button(ui, arrow, &format!("{verb} details of {name}")).clicked();
            let (icon, colour) = self.icon(c);
            // Painted, not a label: the words beside it say the same, and a screen
            // reader can't read it.
            let (place, _) = ui.allocate_exact_size(vec2(20.0, look::HEIGHT), Sense::hover());
            icon.paint(ui, place.center(), colour);
            let gaps = 3.0 * ui.spacing().item_spacing.x;
            let rest = ui.available_width() - ACTION - look::HEIGHT - gaps;
            // In a narrow window, the result matters more than the end of the name.
            let name_width = rest * if rest < 400.0 { 0.35 } else { 0.4 };
            slot(ui, name_width, |ui| {
                let name = Label::new(look::heavy(&name)).selectable(false).truncate();
                ui.add(name).on_hover_text(self.path.display().to_string());
            });
            slot(ui, rest - name_width, |ui| {
                let result = Label::new(self.short_result()).selectable(false).truncate();
                ui.add(result);
                if let Some(Job::Running { progress, .. }) = &self.job {
                    let bar = egui::ProgressBar::new(progress.share());
                    let width = ui.available_width();
                    ui.add(bar.desired_height(8.0).desired_width(width));
                }
            });
            slot(ui, ACTION, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    asked = self.show_action(ui);
                });
            });
            slot(ui, look::HEIGHT, |ui| {
                let name = format!("Remove {name} from the list");
                if self.job.is_none() && icon_button(ui, Icon::Remove, &name).clicked() {
                    asked = Some(Asked::Remove);
                }
            });
        });
        self.open ^= toggled;
        asked
    }

    /// The one thing that is most likely wanted next, if there is one.
    fn show_action(&mut self, ui: &mut egui::Ui) -> Option<Asked> {
        let name = file_name(&self.path);
        let button = |ui: &mut egui::Ui, text: &str| {
            look::named(ui.button(text), &format!("{text}: {name}")).clicked()
        };
        if let Some(job) = &self.job {
            if matches!(job.task(), Task::Repair) && button(ui, "Cancel") {
                self.cancel();
            }
            return None;
        }
        if let Some(saved) = self.saved().first() {
            if button(ui, "Show in folder") {
                show_in_folder(&saved.path);
            }
        } else if self.can_repair() && self.result.is_some() {
            return button(ui, "Try again").then_some(Asked::Repair);
        } else if self.state == Some(State::Fine) && self.result.is_none() {
            return button(ui, "Check fully").then_some(Asked::Repair);
        }
        None
    }

    /// The healthy video may be from another phone.
    fn found_nothing(&self) -> bool {
        let is_empty = |o: &Outcome| o.saved.is_empty() && o.notes.is_empty();
        self.state == Some(State::NeedsClip)
            && matches!(&self.result, Some(Ok(outcome)) if is_empty(outcome))
    }

    /// Problems and losses, which show without opening the row.
    fn show_remarks(&self, ui: &mut egui::Ui) {
        if let Some(problem) = &self.clip_problem {
            ui.colored_label(look::colours(ui).red, problem);
        }
        match &self.result {
            Some(Err(message)) => _ = ui.colored_label(look::colours(ui).red, message),
            Some(Ok(_)) if self.found_nothing() => {
                ui.label(
                    "Either none is left, or the healthy video isn't from the same phone and \
                     settings.",
                );
            }
            Some(Ok(outcome)) => {
                for note in &outcome.notes {
                    ui.weak(note);
                }
            }
            None => {}
        }
    }

    fn show_details(&mut self, ui: &mut egui::Ui) {
        // In a narrow window, the line above can be cut short.
        if ui.available_width() < 560.0 {
            ui.label(self.short_result());
        }
        if let Some(folder) = self.path.parent() {
            ui.weak(format!("In {}", folder.display()));
        }
        if self.state == Some(State::Fine) && self.result.is_none() {
            ui.label("This was a quick check. If the video plays badly, check all of it.");
        }
        if self.state == Some(State::NeedsClip) && self.job.is_none() {
            self.show_clip(ui);
        }
        if let Some(Ok(outcome)) = &self.result {
            if self.is_undamaged() {
                ui.label("The full check found no damage, so nothing was saved.");
            }
            show_outcome(ui, outcome);
            if self.state == Some(State::NeedsClip) && !outcome.saved.is_empty() {
                ui.label("How long this video was is lost too, so some of it may be missing.");
            }
        }
    }

    pub fn pick_clip(&mut self) {
        if let Some(path) = videos_dialog().pick_file() {
            self.job = Some(Job::Waiting(Task::OpenClip(path)));
        }
    }

    fn show_clip(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            match &self.clip {
                Some((name, _)) => ui.label(format!("Healthy video: {name}")),
                None => ui.label("The part that says how to play this video is lost."),
            };
            let choose = if self.needs_clip() {
                "Choose healthy video…"
            } else {
                "Change for this one…"
            };
            if ui.button(choose).clicked() {
                self.pick_clip();
            }
            if self.clip.is_some() {
                let name = |turns| ["None", "90° right", "180°", "90° left"][turns as usize];
                let before = self.quarter_turns;
                let label = ui.label("Rotate:");
                egui::ComboBox::from_id_salt("rotate")
                    .selected_text(name(before))
                    .show_ui(ui, |ui| {
                        for turns in 0..4 {
                            ui.selectable_value(&mut self.quarter_turns, turns, name(turns));
                        }
                    })
                    .response
                    .labelled_by(label.id);
                if self.quarter_turns != before {
                    self.result = None;
                }
            }
        });
    }
}

/// Part of a row with a fixed width.
fn slot(ui: &mut egui::Ui, width: f32, contents: impl FnOnce(&mut egui::Ui)) {
    let size = vec2(width, look::HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        contents(ui);
    });
}

fn short_outcome(outcome: &Outcome, without_index: bool) -> String {
    let seconds = outcome.saved.iter().map(|saved| saved.seconds).sum();
    let saved = match outcome.saved.len() {
        0 => {
            return match (without_index, &outcome.cuts[..], &outcome.notes[..]) {
                (true, _, []) => "No footage found",
                (true, ..) => "Nothing longer than a second",
                (false, [], _) => "No damage found",
                (false, ..) => "Nothing could be saved",
            }
            .into();
        }
        1 if without_index => format!("Saved {} (full length unknown)", clock(seconds)),
        1 => format!("Saved {}", clock(seconds)),
        n => format!("Saved {n} parts, {} (full length unknown)", clock(seconds)),
    };
    match outcome.cuts.len() {
        0 => saved,
        1 => format!("{saved}, 1 part cut out"),
        n => format!("{saved}, {n} parts cut out"),
    }
}

fn show_outcome(ui: &mut egui::Ui, outcome: &Outcome) {
    for saved in &outcome.saved {
        ui.horizontal(|ui| {
            let name = file_name(&saved.path);
            ui.label("Saved:");
            if ui.link(&name).on_hover_text("Play it").clicked() {
                explorer(&format!("\"{}\"", saved.path.display()));
            }
            ui.label(format!("({})", clock(saved.seconds)));
            // With one file, the button in the line above does this.
            if outcome.saved.len() > 1 {
                let button = ui.add(Button::new("Show in folder"));
                if look::named(button, &format!("Show {name} in its folder")).clicked() {
                    show_in_folder(&saved.path);
                }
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
}

pub fn videos_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .add_filter("Videos", &["mp4", "mov", "m4v", "3gp"])
        .add_filter("All files", &["*"])
}

pub fn open_folder(path: &Path) {
    // `arg` only quotes when needed. A quote after `E:\` would confuse Explorer.
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

fn show_in_folder(path: &Path) {
    explorer(&format!("/select,\"{}\"", path.display()));
}

pub fn explorer(argument: &str) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Result<Outcome, String> {
        Ok(Outcome {
            saved: vec![Saved {
                path: "a_repaired.mp4".into(),
                seconds: 1.0,
            }],
            ..Default::default()
        })
    }

    #[test]
    fn groups_say_what_a_video_needs_next() {
        use Group::*;
        use State::*;
        let partly = Repairable {
            kept: 1.0,
            total: 2.0,
        };
        let open = Task::OpenClip("healthy.mp4".into());
        let saved = saved();
        let failed = Err("It failed.".to_string());
        let nothing = Ok(Outcome::default());
        let only_short = Ok(Outcome {
            notes: vec!["1 piece shorter than a second was left out.".into()],
            ..Default::default()
        });

        let group = |task, state, clip, result| group_of(task, state, clip, result);
        assert_eq!(group(Some(&Task::Check), None, false, None), Working);
        let repair = Some(&Task::Repair);
        assert_eq!(group(repair, Some(&partly), false, None), Working);
        assert_eq!(group(Some(&open), Some(&NeedsClip), false, None), NeedsYou);
        assert_eq!(group(None, Some(&NeedsClip), false, None), NeedsYou);
        assert_eq!(group(None, Some(&NeedsClip), true, None), Ready);
        assert_eq!(group(None, Some(&partly), false, None), Ready);
        assert_eq!(group(None, Some(&partly), false, Some(&failed)), NeedsYou);
        assert_eq!(group(None, None, false, Some(&failed)), NeedsYou);
        assert_eq!(
            group(None, Some(&NeedsClip), true, Some(&nothing)),
            NeedsYou
        );
        assert_eq!(group(None, Some(&NeedsClip), true, Some(&only_short)), Done);
        assert_eq!(group(None, Some(&NeedsClip), true, Some(&saved)), Done);
        assert_eq!(group(None, Some(&Fine), false, Some(&nothing)), Done);
        assert_eq!(group(None, Some(&Fine), false, None), Done);
        assert_eq!(group(None, Some(&NothingToSave), false, None), Done);
    }
    #[test]
    fn short_results_say_what_was_lost() {
        let outcome = |lengths: &[f64], cuts: &[std::ops::Range<f64>], notes: &[&str]| {
            let saved = lengths.iter().map(|&seconds| Saved {
                path: "a_repaired.mp4".into(),
                seconds,
            });
            Some(Ok(Outcome {
                saved: saved.collect(),
                cuts: cuts.to_vec(),
                notes: notes.iter().map(|n| n.to_string()).collect(),
            }))
        };
        let text = |state, result| {
            let mut row = Row::new("a.mp4".into());
            row.job = None;
            row.state = state;
            row.result = result;
            row.short_result()
        };
        let partly = |kept, total| Some(State::Repairable { kept, total });
        let (fine, needs_clip) = (Some(State::Fine), Some(State::NeedsClip));
        let failed = || Some(Err("It failed.".to_string()));

        assert_eq!(text(fine.clone(), None), "Looks fine (quick check)");
        assert_eq!(
            text(partly(192.0, 290.0), None),
            "Can save about 3:12 of 4:50"
        );
        assert_eq!(
            text(partly(289.9, 290.0), None),
            "Can save nearly all of 4:50"
        );
        assert_eq!(text(needs_clip.clone(), None), "Needs a healthy video");
        assert_eq!(text(needs_clip.clone(), failed()), "Needs a healthy video");
        assert_eq!(
            text(Some(State::NothingToSave), None),
            "No footage left to save"
        );
        assert_eq!(text(None, failed()), "Can't be read");
        assert_eq!(text(partly(1.0, 2.0), failed()), "Not repaired");

        assert_eq!(text(fine, outcome(&[], &[], &[])), "No damage found");
        let all_cut = outcome(&[], &[0.0..2.0], &[]);
        assert_eq!(text(partly(1.0, 2.0), all_cut), "Nothing could be saved");
        let nothing = outcome(&[], &[], &[]);
        assert_eq!(text(needs_clip.clone(), nothing), "No footage found");
        let short = outcome(&[], &[], &["1 piece shorter than a second was left out."]);
        assert_eq!(
            text(needs_clip.clone(), short),
            "Nothing longer than a second"
        );

        assert_eq!(
            text(partly(1.0, 2.0), outcome(&[192.0], &[], &[])),
            "Saved 3:12"
        );
        let one_cut = outcome(&[192.0], &[0.0..1.0], &[]);
        assert_eq!(
            text(partly(1.0, 2.0), one_cut),
            "Saved 3:12, 1 part cut out"
        );
        let two_cuts = outcome(&[192.0], &[0.0..1.0, 5.0..6.0], &[]);
        assert_eq!(
            text(partly(1.0, 2.0), two_cuts),
            "Saved 3:12, 2 parts cut out"
        );
        let parts = outcome(&[60.0, 10.0], &[], &[]);
        assert_eq!(
            text(needs_clip.clone(), parts),
            "Saved 2 parts, 1:10 (full length unknown)"
        );
        let one = outcome(&[192.0], &[], &[]);
        assert_eq!(text(needs_clip, one), "Saved 3:12 (full length unknown)");
    }
}
