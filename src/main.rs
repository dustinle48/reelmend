#![cfg_attr(not(test), windows_subsystem = "windows")]

mod look;
mod row;

use eframe::egui::containers::menu::MenuButton;
use eframe::egui::{
    self, Align, Button, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, vec2,
};
use look::Icon;
use reelmend::drive::Drive;
use reelmend::repair::Clip;
use row::{Asked, Finished, Group, Job, Row, Task};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

const NAME: &str = "Reelmend";
const FOLDER_KEY: &str = "folder";
/// Each job already uses several processor cores.
const JOBS_AT_ONCE: usize = 2;
const ADD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::O);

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
    batch: Batch,
    clips: Clips,
    /// What the keyboard was on when the list was last drawn.
    focused: Option<egui::Id>,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        look::apply(&cc.egui_ctx);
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
            batch: Batch::default(),
            clips: Clips::new(),
            focused: None,
        };
        app.add(std::env::args_os().skip(1).map(PathBuf::from));
        app
    }

    fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if self.rows.iter().all(|row| row.path != path) {
                self.rows.push(Row::new(path));
            }
        }
    }

    /// Collects finished jobs and starts waiting ones.
    fn run_jobs(&mut self) {
        for n in 0..self.rows.len() {
            match self.rows[n].collect() {
                Some(Finished::Repair) => self.batch.record(&self.rows[n]),
                Some(Finished::Clip(name, clip)) => {
                    use_clip(&mut self.rows, n, name, *clip, &mut self.clips);
                }
                None => {}
            }
        }
        give_clips(&mut self.rows, &self.clips);
        // Opening a healthy video is quick, so it doesn't wait for a free place.
        let is_quick = |job: &Job| matches!(job.task(), Task::OpenClip(_));
        let jobs = self.rows.iter().filter_map(|row| row.job.as_ref());
        let running = jobs.filter(|job| matches!(job, Job::Running { .. }) && !is_quick(job));
        let mut free = JOBS_AT_ONCE.saturating_sub(running.count());
        for row in &mut self.rows {
            let Some(job @ Job::Waiting(_)) = &row.job else {
                continue;
            };
            if !is_quick(job) {
                if free == 0 {
                    continue;
                }
                free -= 1;
            }
            row.start(self.folder.as_deref(), self.lost_from.clone());
        }
    }

    fn pick_videos(&mut self) {
        self.add(row::videos_dialog().pick_files().unwrap_or_default());
    }

    /// Shown until there are videos.
    fn drop_area(&mut self, ui: &mut egui::Ui) {
        let c = look::colours(ui);
        let frame = egui::Frame::new()
            .fill(c.surface)
            .stroke(egui::Stroke::new(1.0, c.line))
            .corner_radius(8);
        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| {
                const HEIGHT: f32 = 210.0;
                ui.add_space(((ui.available_height() - HEIGHT) / 2.0).max(0.0));
                ui.label(Icon::Video.text(40.0).color(c.blue_text));
                ui.add_space(12.0);
                ui.label(look::heavy("Drop the videos that won't play here").size(20.0));
                ui.weak("MP4 and MOV. You'll see what can be saved from each.");
                ui.add_space(16.0);
                if look::primary_button(ui, "Add videos").clicked() {
                    self.pick_videos();
                }
                ui.add_space(16.0);
                ui.weak("Your originals are never changed, and nothing is uploaded.");
            });
        });
    }

    fn top(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let count = count(self.rows.len(), "video");
            ui.label(look::heavy(count).size(20.0));
            // The "Working" group can be out of sight.
            let checking = self.rows.iter().filter(|row| row.is_checking()).count();
            if checking > 0 {
                ui.weak(format!("Checking, {checking} to go…"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = ui.add(Button::new((Icon::Add.text(12.0), "Add videos")));
                let button = look::named(button, "Add videos");
                if button.on_hover_text("Ctrl+O, or drop them here").clicked() {
                    self.pick_videos();
                }
            });
        });
    }

    /// Asks once for each type of video, because one healthy video fits them all.
    fn healthy_video_notices(&mut self, ui: &mut egui::Ui) {
        // Otherwise the coloured button is the one that repairs.
        let is_next_step = !self.rows.iter().any(Row::can_repair);
        let lacking = self.rows.iter().filter(|row| row.needs_clip());
        let kinds: BTreeSet<String> = lacking.map(Row::kind).collect();
        for kind in kinds {
            let same = |row: &&mut Row| row.needs_clip() && row.kind() == kind;
            let mut rows: Vec<&mut Row> = self.rows.iter_mut().filter(same).collect();
            let opening = rows.iter().any(|row| row.job.is_some());
            let videos = count(rows.len(), format!("{} video", kind.to_uppercase()).trim());
            let (need, them) = match rows.len() {
                1 => ("needs", "it"),
                _ => ("need", "them"),
            };
            let c = look::colours(ui);
            let frame = egui::Frame::new()
                .fill(c.surface)
                .stroke(egui::Stroke::new(1.0, c.amber))
                .corner_radius(6)
                .inner_margin(Margin::symmetric(16, 10));
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    const BUTTON: f32 = 164.0;
                    let text = ui.available_width() - BUTTON - ui.spacing().item_spacing.x;
                    ui.vertical(|ui| {
                        ui.set_width(text);
                        ui.label(look::heavy(format!(
                            "{videos} {need} a healthy one from the same phone"
                        )));
                        ui.weak(format!(
                            "The part that says how to play {them} is lost. A video that still \
                             plays, recorded with the same settings, can fill it in."
                        ));
                    });
                    ui.add_enabled_ui(!opening, |ui| {
                        const CHOOSE: &str = "Choose healthy video";
                        let button = if is_next_step {
                            look::primary_button(ui, CHOOSE)
                        } else {
                            ui.button(CHOOSE)
                        };
                        let name = format!("{CHOOSE} for {}", kind.to_uppercase());
                        if look::named(button, &name).clicked() {
                            // `use_clip` passes it on to the others.
                            rows[0].pick_clip();
                        }
                    });
                });
            });
            ui.add_space(4.0);
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        self.healthy_video_notices(ui);
        // Fixed before drawing, so a click can't make a row show up twice.
        let groups: Vec<Group> = self.rows.iter().map(Row::group).collect();
        let mut asked = None;
        let mut remove_finished = false;
        for group in Group::ALL {
            let members = groups.iter().filter(|&&g| g == group).count();
            if members == 0 {
                continue;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(look::heavy(group.title()).size(16.0));
                ui.weak(members.to_string());
                if group == Group::Done {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        remove_finished = ui
                            .button("Remove finished")
                            .on_hover_text("Takes them off this list. The files stay.")
                            .clicked();
                    });
                }
            });
            for (n, row) in self.rows.iter_mut().enumerate() {
                if groups[n] == group {
                    // Depends only on the path, so the keyboard stays on the row
                    // when it moves.
                    let id = egui::Id::unique(("row", &row.path));
                    let row_ui = egui::UiBuilder::new().scope_id(id);
                    let wanted = ui.scope_builder(row_ui, |ui| row.show(ui)).inner;
                    asked = wanted.map(|wanted| (n, wanted)).or(asked);
                }
            }
        }
        self.follow_keyboard(ui);
        match asked {
            Some((n, Asked::Remove)) => _ = self.rows.remove(n),
            Some((n, Asked::Repair)) => {
                let path = self.rows[n].path.clone();
                queue(&mut self.rows, &mut self.batch, |row| row.path == path);
            }
            None if remove_finished => self.rows.retain(|row| row.group() != Group::Done),
            None => {}
        }
    }

    /// Scrolls to what the keyboard moved to. Only things in the list are ever
    /// cut off by its edges.
    fn follow_keyboard(&mut self, ui: &egui::Ui) {
        let focused = ui.memory(|memory| memory.focused());
        if focused == self.focused {
            return;
        }
        self.focused = focused;
        if let Some(widget) = focused.and_then(|id| ui.ctx().read_response(id))
            && widget.interact_rect != widget.rect
        {
            ui.scroll_to_rect(widget.rect.expand(8.0), None);
        }
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.save_to(ui);
            ui.add_space(8.0);
            // A running repair already has its folder, so a new choice would come too late.
            let repairing = self.rows.iter().any(Row::is_repairing);
            ui.add_enabled_ui(!repairing, |ui| self.lost_from(ui))
                .response
                .on_disabled_hover_text("You can change this when the repairs are done.");
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let progress = self.batch.progress(&self.rows);
                let (text, group) = main_button(&self.rows);
                let wanted = |row: &Row| row.group() == group && row.can_repair();
                let any = self.rows.iter().any(wanted);
                if any || progress.is_none() {
                    ui.add_enabled_ui(any, |ui| {
                        if look::primary_button(ui, &text).clicked() {
                            queue(&mut self.rows, &mut self.batch, wanted);
                        }
                    });
                }
                if progress.is_some() && ui.button("Cancel all").clicked() {
                    let repairs = self.rows.iter_mut().filter(|r| r.repair_share().is_some());
                    repairs.for_each(Row::cancel);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| match progress {
                    Some((finished, share)) => {
                        let (current, total) = (finished + 1, self.batch.total);
                        ui.label(format!("Repairing {current} of {total}"));
                        ui.add(egui::ProgressBar::new(share).desired_height(8.0));
                    }
                    None => self.last_batch(ui),
                });
            });
        });
    }

    fn last_batch(&self, ui: &mut egui::Ui) {
        match self.batch.summary() {
            Some(summary) => ui.label(summary),
            None => ui.weak("Your originals are never changed."),
        };
        if let Some(folder) = self.batch.folder()
            && ui.button("Open folder").clicked()
        {
            row::open_folder(folder);
        }
    }

    fn save_to(&mut self, ui: &mut egui::Ui) {
        const BESIDE: &str = "Next to originals";
        ui.label("Save to:");
        let place = self.folder.as_deref().map_or(BESIDE.into(), short_path);
        let button = ui.scope(|ui| {
            let menu = MenuButton::from_button(menu_button(&place));
            let (button, _) = menu.ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                // Without `close`, the menu only goes away after a mouse click.
                if ui.button(BESIDE).clicked() {
                    ui.close();
                    self.folder = None;
                    forget_failures(&mut self.rows);
                }
                if ui.button("Choose a folder…").clicked() {
                    ui.close();
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        self.folder = Some(folder);
                        forget_failures(&mut self.rows);
                    }
                }
            });
            button
        });
        let button = look::named(button.inner, &format!("Save to: {place}"));
        if let Some(folder) = &self.folder {
            button.on_hover_text(folder.display().to_string());
        }
    }

    fn lost_from(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Lost from:");
            let drive = self.lost_from.as_ref().map(Drive::name);
            let place = drive.as_deref().unwrap_or("Choose a drive");
            let menu = MenuButton::from_button(menu_button(place));
            let (button, _) = menu.ui(ui, |ui| {
                // The menu gets its width before the drives are listed.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                let before = self.lost_from.clone();
                for drive in &self.drives {
                    if ui.button(drive.name()).clicked() {
                        ui.close();
                        self.lost_from = Some(drive.clone());
                    }
                }
                if ui.button("Not chosen").clicked() {
                    ui.close();
                    self.lost_from = None;
                }
                if self.lost_from != before {
                    forget_failures(&mut self.rows);
                }
            });
            if look::named(button, &format!("Lost from: {place}")).clicked() {
                self.drives = Drive::list();
            }
            let hint = match drive {
                Some(_) => "Nothing will be saved there.",
                None => "Choose it to make sure nothing is saved there.",
            };
            ui.add(Label::new(egui::RichText::new(hint).weak()).truncate());
        });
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
        let window = ui.max_rect();
        if ui.input_mut(|i| i.consume_shortcut(&ADD)) {
            self.pick_videos();
        }
        let ground = egui::Frame::new().fill(look::colours(ui).ground);
        let bar = ground.inner_margin(Margin::symmetric(16, 12));
        if self.rows.is_empty() {
            egui::CentralPanel::default()
                .frame(ground.inner_margin(Margin::same(16)))
                .show(ui, |ui| self.drop_area(ui));
        } else {
            egui::Panel::top("top")
                .frame(bar)
                .show(ui, |ui| self.top(ui));
            egui::Panel::bottom("bottom")
                .frame(bar)
                .show(ui, |ui| self.bottom(ui));
            egui::CentralPanel::default().frame(ground).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let sides = egui::Frame::new().inner_margin(Margin::symmetric(16, 8));
                        sides.show(ui, |ui| self.list(ui));
                    });
            });
        }
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            show_drop(ui, window);
        }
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

/// Says that files dragged over the window can be dropped.
fn show_drop(ui: &egui::Ui, window: egui::Rect) {
    let c = look::colours(ui);
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop"));
    let painter = ui.ctx().layer_painter(layer);
    painter.rect(
        window.shrink(8.0),
        8.0,
        c.surface.gamma_multiply(0.9),
        egui::Stroke::new(3.0, c.blue),
        egui::StrokeKind::Inside,
    );
    let font = egui::FontId::proportional(24.0);
    let center = egui::Align2::CENTER_CENTER;
    painter.text(window.center(), center, "Drop to add", font, c.text);
}

/// A button that opens a menu.
fn menu_button(text: &str) -> Button<'_> {
    Button::new((text, Icon::Down.text(10.0))).min_size(vec2(0.0, look::HEIGHT))
}

/// Leaves out the middle of a long path.
fn short_path(path: &Path) -> String {
    let parts: Vec<_> = path.components().collect();
    match (path.ancestors().last(), path.file_name()) {
        (Some(drive), Some(name)) => {
            const LONGEST: usize = 24;
            let mut name = name.to_string_lossy().into_owned();
            if name.chars().count() > LONGEST {
                name = name.chars().take(LONGEST - 1).collect::<String>() + "…";
            }
            let between = if parts.len() > 3 { "…\\" } else { "" };
            format!("{}{between}{name}", drive.display())
        }
        _ => path.display().to_string(),
    }
}

fn count(number: usize, thing: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {thing}{plural}")
}

/// The repairs that were started together. Kept apart from the list, because
/// videos can be removed from it or changed.
#[derive(Default)]
struct Batch {
    total: usize,
    saved: usize,
    undamaged: usize,
    /// Where the copies were saved.
    folders: BTreeSet<PathBuf>,
}

impl Batch {
    /// Takes in a repair that ran to its end.
    fn record(&mut self, row: &Row) {
        self.saved += !row.saved().is_empty() as usize;
        self.undamaged += row.is_undamaged() as usize;
        let folders = row.saved().iter().filter_map(|saved| saved.path.parent());
        self.folders.extend(folders.map(Path::to_path_buf));
    }

    /// How many are finished, and the share of all the work that is done.
    /// `None` when no repair is waiting or running.
    fn progress(&self, rows: &[Row]) -> Option<(usize, f32)> {
        let left = rows.iter().filter_map(Row::repair_share);
        let (left, shares) = left.fold((0, 0.0), |(n, sum), share| (n + 1, sum + share));
        let finished = self.total - left;
        (left > 0).then_some((finished, (finished as f32 + shares) / self.total as f32))
    }

    fn summary(&self) -> Option<String> {
        let undamaged = format!("{} had no damage", self.undamaged);
        let saved = format!("Saved {} of {}", self.saved, count(self.total, "video"));
        Some(match (self.total, self.saved, self.undamaged) {
            (0, ..) => return None,
            // Parts of a cancelled or failed video can have been saved.
            (_, 0, 0) => "Finished. No video was repaired completely.".into(),
            (_, 0, _) => format!("Finished: {undamaged}"),
            (_, _, 0) => saved,
            _ => format!("{saved}, {undamaged}"),
        })
    }

    /// The folder that all copies are in, if it is just one.
    fn folder(&self) -> Option<&Path> {
        self.folders
            .first()
            .filter(|_| self.folders.len() == 1)
            .map(PathBuf::as_path)
    }
}

/// The healthy video that was last chosen for each type.
type Clips = BTreeMap<String, (String, Clip)>;

/// Gives the row the healthy video that was opened for it. Videos of the same
/// type usually come from the same phone, so others that need one get it too.
fn use_clip(rows: &mut [Row], n: usize, name: String, clip: Clip, clips: &mut Clips) {
    let kind = rows[n].kind();
    if rows[n].needs_clip() {
        let others = |row: &&mut Row| row.needs_clip() && row.kind() == kind;
        for row in rows.iter_mut().filter(others) {
            row.set_clip(name.clone(), clip.clone());
        }
        clips.insert(kind, (name, clip));
    } else {
        rows[n].set_clip(name, clip);
    }
}

/// For videos that were checked after a healthy one was chosen.
fn give_clips(rows: &mut [Row], clips: &Clips) {
    let without = |row: &&mut Row| row.needs_clip() && row.clip.is_none();
    for row in rows.iter_mut().filter(without) {
        if let Some((name, clip)) = clips.get(&row.kind()) {
            row.set_clip(name.clone(), clip.clone());
        }
    }
}

/// Starts repairing the chosen videos, as part of the current batch if there is one.
fn queue(rows: &mut [Row], batch: &mut Batch, chosen: impl Fn(&Row) -> bool) {
    if batch.progress(rows).is_none() {
        *batch = Batch::default();
    }
    for row in rows.iter_mut().filter(|row| chosen(row)) {
        row.queue_repair();
        batch.total += 1;
    }
}

/// What the main button says, and the group it repairs.
fn main_button(rows: &[Row]) -> (String, Group) {
    let number = |group| {
        rows.iter()
            .filter(|row| row.group() == group && row.can_repair())
            .count()
    };
    match (number(Group::Ready), number(Group::NeedsYou)) {
        (0, 0) => ("Repair".into(), Group::Ready),
        (0, failed) => (format!("Try {failed} again"), Group::NeedsYou),
        (ready, _) => (format!("Repair {}", count(ready, "video")), Group::Ready),
    }
}

/// After a new folder or drive was chosen, failed repairs are worth another try.
fn forget_failures(rows: &mut [Row]) {
    let failed = |row: &&mut Row| row.can_repair() && matches!(row.result, Some(Err(_)));
    for row in rows.iter_mut().filter(failed) {
        row.result = None;
    }
}

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::*;
    use reelmend::repair::{Outcome, Saved, State};

    fn row(name: &str) -> Row {
        let mut row = Row::new(name.into());
        row.job = None;
        row
    }

    fn repaired(name: &str, saved: &[&str]) -> Row {
        let mut row = repairable(name);
        let saved = saved.iter().map(|path| Saved {
            path: path.into(),
            seconds: 1.0,
        });
        row.result = Some(Ok(Outcome {
            saved: saved.collect(),
            ..Default::default()
        }));
        row
    }

    fn needing(name: &str) -> Row {
        let mut row = row(name);
        row.state = Some(State::NeedsClip);
        row
    }

    #[test]
    fn progress_counts_cancelled_videos_as_finished() {
        let mut batch = Batch::default();
        // Row::new waits for a check, which isn't a repair.
        let mut rows = Vec::from(["a.mp4", "b.mp4", "c.mp4", "d.mp4"].map(repairable));
        rows.push(Row::new("e.mp4".into()));
        assert_eq!(batch.progress(&rows), None);
        queue(&mut rows, &mut batch, Row::can_repair);
        assert_eq!(batch.progress(&rows), Some((0, 0.0)));
        rows[0] = repaired("a.mp4", &["a_repaired.mp4"]);
        rows[1].cancel();
        assert_eq!(batch.progress(&rows), Some((2, 0.5)));
        // Finished videos can be removed while the others are being repaired.
        rows.remove(0);
        assert_eq!(batch.progress(&rows), Some((2, 0.5)));
    }

    #[test]
    fn summary_counts_what_was_saved() {
        let summary = |total, rows: &[Row]| {
            let mut batch = Batch {
                total,
                ..Default::default()
            };
            rows.iter().for_each(|row| batch.record(row));
            batch.summary()
        };
        let saved = || repaired("a.mp4", &["a_repaired.mp4"]);
        let undamaged = || repaired("b.mp4", &[]);
        assert_eq!(summary(0, &[]), None);
        assert_eq!(summary(1, &[saved()]).unwrap(), "Saved 1 of 1 video");
        // One failed or was cancelled.
        assert_eq!(
            summary(3, &[saved(), saved()]).unwrap(),
            "Saved 2 of 3 videos"
        );
        let mixed = summary(2, &[saved(), undamaged()]).unwrap();
        assert_eq!(mixed, "Saved 1 of 2 videos, 1 had no damage");
        let only_undamaged = summary(1, &[undamaged()]).unwrap();
        assert_eq!(only_undamaged, "Finished: 1 had no damage");
        // Parts of a cancelled video can have been saved, so not "nothing".
        let none = summary(1, &[]).unwrap();
        assert_eq!(none, "Finished. No video was repaired completely.");
        let mut no_footage = needing("c.mp4");
        no_footage.result = Some(Ok(Outcome::default()));
        assert_eq!(summary(1, &[no_footage]).unwrap(), none);
    }

    #[test]
    fn common_folder_only_when_there_is_one() {
        let folder = |rows: &[Row]| {
            let mut batch = Batch::default();
            rows.iter().for_each(|row| batch.record(row));
            batch.folder().map(Path::to_path_buf)
        };
        let one = || repaired("a.mp4", &["x/a_part1.mp4", "x/a_part2.mp4"]);
        let same = repaired("b.mp4", &["x/b_repaired.mp4"]);
        let other = repaired("c.mp4", &["y/c_repaired.mp4"]);
        assert_eq!(folder(&[]), None);
        assert_eq!(folder(&[one(), same]), Some("x".into()));
        assert_eq!(folder(&[one(), other]), None);
    }

    #[test]
    fn a_healthy_video_is_used_for_all_that_need_one() {
        let healthy = common::clip(common::Codec::H264, 1, 6);
        let clip = Clip::open(&healthy).unwrap().unwrap();
        let clip_names = |rows: &[Row]| -> Vec<Option<String>> {
            let name = |row: &Row| row.clip.as_ref().map(|(name, _)| name.clone());
            rows.iter().map(name).collect()
        };
        let mut clips = Clips::new();

        let mut rows = vec![
            needing("a.mp4"),
            needing("b.MP4"),
            needing("c.mov"),
            row("d.mp4"),
        ];
        use_clip(&mut rows, 0, "wrong".into(), clip.clone(), &mut clips);
        let wrong = Some("wrong".to_string());
        assert_eq!(
            clip_names(&rows),
            [wrong.clone(), wrong.clone(), None, None]
        );

        // One is checked later.
        rows.push(needing("e.mp4"));
        give_clips(&mut rows, &clips);
        assert_eq!(clip_names(&rows)[4], wrong);

        // No footage was found in two of them, so another is chosen.
        rows[0].result = Some(Ok(Outcome::default()));
        rows[1].result = Some(Ok(Outcome::default()));
        assert!(rows[0].needs_clip() && rows[1].needs_clip());
        use_clip(&mut rows, 0, "right".into(), clip.clone(), &mut clips);
        let right = Some("right".to_string());
        assert_eq!(
            clip_names(&rows),
            [right.clone(), right.clone(), None, None, wrong]
        );
        assert_eq!(rows[1].group(), Group::Ready);

        // A change for a video that has one is for that video only.
        use_clip(&mut rows, 0, "own".into(), clip, &mut clips);
        assert_eq!(clip_names(&rows)[..2], [Some("own".into()), right]);
        assert_eq!(clips["mp4"].0, "right");
    }

    fn repairable(name: &str) -> Row {
        let mut row = row(name);
        row.state = Some(State::Repairable {
            kept: 1.0,
            total: 2.0,
        });
        row
    }

    fn failed(name: &str) -> Row {
        let mut row = repairable(name);
        row.result = Some(Err("It failed.".into()));
        row
    }

    #[test]
    fn long_paths_keep_their_drive_and_folder() {
        let short = |path: &str| short_path(Path::new(path));
        assert_eq!(short(r"E:\"), r"E:\");
        assert_eq!(short(r"E:\Videos"), r"E:\Videos");
        assert_eq!(short(r"E:\Videos\2015\Repaired"), r"E:\…\Repaired");
        assert_eq!(
            short(r"E:\Videos\2015\Holiday videos from the old phone"),
            r"E:\…\Holiday videos from the…"
        );
    }

    #[test]
    fn only_a_running_batch_is_added_to() {
        let mut batch = Batch::default();
        let mut rows = [repairable("a.mp4"), failed("b.mp4"), repairable("c.mp4")];
        let mut queue_one = |rows: &mut [Row], name: &str| {
            queue(rows, &mut batch, |row| row.path == Path::new(name));
            batch.total
        };
        assert_eq!(queue_one(&mut rows, "a.mp4"), 1);
        assert_eq!(queue_one(&mut rows, "b.mp4"), 2);
        assert_eq!(rows[1].group(), Group::Working);
        assert!(rows[1].result.is_none(), "the old message is still there");
        rows.iter_mut().for_each(Row::cancel);
        assert_eq!(queue_one(&mut rows, "c.mp4"), 1);
    }

    #[test]
    fn main_button_repairs_ready_videos_then_failed_ones() {
        let text = |rows: &[Row]| main_button(rows).0;
        assert_eq!(text(&[row("a.mp4")]), "Repair");
        assert_eq!(
            text(&[repairable("a.mp4"), failed("b.mp4")]),
            "Repair 1 video"
        );
        let two = [repairable("a.mp4"), repairable("b.mp4")];
        assert_eq!(main_button(&two), ("Repair 2 videos".into(), Group::Ready));
        let rows = [failed("a.mp4")];
        assert_eq!(main_button(&rows), ("Try 1 again".into(), Group::NeedsYou));
        let mut unreadable = failed("a.mp4");
        unreadable.state = None;
        assert_eq!(text(&[unreadable]), "Repair");
    }

    #[test]
    fn failed_repairs_are_ready_again_after_a_new_choice() {
        let mut unreadable = failed("b.mp4");
        unreadable.state = None;
        // A full check of a video that looks fine can be refused too.
        let mut full_check = failed("c.mp4");
        full_check.state = Some(State::Fine);
        assert!(full_check.can_repair());
        let mut rows = [failed("a.mp4"), unreadable, full_check];
        forget_failures(&mut rows);
        let groups = rows.map(|row| row.group());
        assert_eq!(groups, [Group::Ready, Group::NeedsYou, Group::Done]);
    }
}
