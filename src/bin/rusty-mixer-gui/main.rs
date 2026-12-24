//! The rusty-mixer window: projects of songs, split into pieces and arranged
//! on a timeline.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desk;
mod edit;
mod engine;
mod look;
mod markers;
mod panels;
mod player;
mod project;
mod timeline;
mod wave;

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Color32, Layout, Margin, RichText};

use desk::Desk;
use project::{EXTENSION, Project, Recent};

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("rusty-mixer")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1060.0, 640.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("rusty-mixer", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, std::env::args_os().nth(1).map(PathBuf::from))))))
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

const MUSIC_FILES: [&str; 9] = ["mp3", "m4a", "aac", "flac", "ogg", "opus", "wav", "wma", "mp4"];

struct App {
    desk: Option<Desk>,
    recent: Recent,
    /// What `recent` lists, read once each time the start screen appears.
    listed: Vec<PathBuf>,
    name: String,
    folder: PathBuf,
    problem: Option<String>,
}

impl App {
    fn new(ctx: &egui::Context, open: Option<PathBuf>) -> App {
        look::setup(ctx);
        let recent = Recent::new(root());
        let mut app = App { desk: None, listed: recent.list(), recent, name: "My mix".into(), folder: root().join("projects"), problem: None };
        if let Some(file) = open {
            app.open(&file, ctx);
        }
        app
    }

    fn open(&mut self, file: &Path, ctx: &egui::Context) {
        match Desk::open(file, ctx) {
            Ok(desk) => {
                self.recent.add(file);
                self.problem = None;
                self.desk = Some(desk);
            }
            Err(e) => self.problem = Some(format!("{e:#}")),
        }
    }

    fn start(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut open = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(look::BACK)).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.16).max(20.0));
                ui.set_max_width(520.0);
                ui.horizontal(|ui| {
                    look::logo(ui, 34.0);
                });
                ui.add_space(14.0);
                look::card().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("New project").font(look::bold(16.0)));
                        ui.horizontal(|ui| {
                            let field = ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Name").desired_width(ui.available_width() - 126.0).margin(Margin::symmetric(8, 6)));
                            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Project name"));
                            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let create = egui::Button::new(RichText::new("Create").font(look::bold(13.5)).color(Color32::WHITE)).fill(look::ACCENT).min_size(egui::vec2(100.0, 30.0));
                            if ui.add_enabled(!self.name.trim().is_empty(), create).clicked() || enter {
                                match Project::create(&self.folder, &self.name) {
                                    Ok(file) => open = Some(file),
                                    Err(e) => self.problem = Some(format!("{e:#}")),
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(format!("In {}", self.folder.display())).size(12.0).color(look::DIM)).truncate());
                            if ui.link("Change…").clicked()
                                && let Some(folder) = rfd::FileDialog::new().set_title("Where to keep projects").pick_folder()
                            {
                                self.folder = folder;
                            }
                        });
                    });
                });
                ui.add_space(10.0);
                look::card().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Open a project").font(look::bold(16.0)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Browse…").clicked() {
                                    let mut dialog = rfd::FileDialog::new().add_filter("rusty-mixer project", &[EXTENSION]);
                                    if self.folder.is_dir() {
                                        dialog = dialog.set_directory(&self.folder);
                                    }
                                    open = dialog.pick_file().or(open.take());
                                }
                            });
                        });
                        if self.listed.is_empty() {
                            ui.weak("Projects you've worked on will be listed here.");
                        }
                        for file in &self.listed {
                            let name = file.file_stem().unwrap_or_default().to_string_lossy();
                            let folder = file.parent().unwrap_or(Path::new("")).display().to_string();
                            if look::row(ui, &name, &folder).clicked() {
                                open = Some(file.clone());
                            }
                        }
                    });
                });
                if let Some(problem) = &self.problem {
                    ui.add_space(8.0);
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                }
            });
        });
        // A project dropped on the window opens too.
        let dropped = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| p.extension().is_some_and(|e| e == EXTENSION)));
        if let Some(file) = open.or(dropped) {
            self.open(&file, &ctx);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let Some(desk) = &mut self.desk else { return self.start(ui) };
        desk.ui(ui);
        if let Some(file) = desk.open_next.take() {
            desk.close();
            let ctx = ui.ctx().clone();
            self.open(&file, &ctx);
            if let Some(desk) = &mut self.desk {
                match self.problem.take() {
                    Some(why) => desk.complain(why),
                    None => desk.say(format!("Saved as {}. You're now working in it", desk.name())),
                }
            }
            return;
        }
        if desk.leave {
            desk.close();
            self.desk = None;
            self.listed = self.recent.list();
        }
    }

    fn on_exit(&mut self) {
        if let Some(desk) = &mut self.desk {
            desk.close();
        }
    }
}
