//! Панель «Добавить свою звуковую дорожку»: состояние, запуск и отрисовка.
//! Сама работа с FFmpeg находится в merge.rs.

use super::App;
use crate::merge;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Video,
    Audio,
}

pub struct MergeState {
    video: Option<PathBuf>,
    audio: Option<PathBuf>,
    title: String,
    language: String,
    make_default: bool,
    pick: Option<Receiver<(Slot, Option<PathBuf>)>>,
    run: Option<Receiver<merge::Report>>,
    status: String,
    log: Vec<String>,
}

impl Default for MergeState {
    fn default() -> Self {
        Self {
            video: None,
            audio: None,
            title: "Русский перевод".to_owned(),
            language: "ru".to_owned(),
            make_default: false,
            pick: None,
            run: None,
            status: String::new(),
            log: Vec::new(),
        }
    }
}

fn file_name(path: Option<&Path>) -> String {
    path.and_then(|value| value.file_name())
        .and_then(|value| value.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| "не выбрано".to_owned())
}

impl App {
    pub(super) fn merge_busy(&self) -> bool {
        self.merge.pick.is_some() || self.merge.run.is_some()
    }

    fn start_merge_pick(&mut self, slot: Slot) {
        if self.merge_busy() {
            return;
        }

        let (sender, receiver) = mpsc::channel();
        self.merge.pick = Some(receiver);

        thread::spawn(move || {
            let dialog = match slot {
                Slot::Video => rfd::FileDialog::new()
                    .set_title("Выберите видеофайл")
                    .add_filter("Видео", &["mkv", "mp4", "m4v", "webm"]),
                Slot::Audio => rfd::FileDialog::new()
                    .set_title("Выберите файл MP3")
                    .add_filter("MP3", &["mp3"]),
            };

            let _ = sender.send((slot, dialog.pick_file()));
        });
    }

    fn start_merge(&mut self) {
        if self.merge_busy() {
            return;
        }

        let (Some(video), Some(audio)) = (self.merge.video.clone(), self.merge.audio.clone())
        else {
            self.merge.status = "Выберите видеофайл и файл MP3.".to_owned();
            return;
        };

        let request = merge::Request {
            video,
            audio,
            title: self.merge.title.clone(),
            language: self.merge.language.clone(),
            make_default: self.merge.make_default,
        };

        let (sender, receiver) = mpsc::channel();
        self.merge.run = Some(receiver);
        self.merge.status = "Объединяем файлы...".to_owned();
        self.merge.log.clear();

        thread::spawn(move || {
            let _ = sender.send(merge::run(&request));
        });
    }

    pub(super) fn poll_merge(&mut self) {
        let picked = self.merge.pick.as_ref().map(|receiver| receiver.try_recv());

        match picked {
            Some(Ok((slot, path))) => {
                self.merge.pick = None;

                if let Some(path) = path {
                    match slot {
                        Slot::Video => self.merge.video = Some(path),
                        Slot::Audio => self.merge.audio = Some(path),
                    }
                    self.merge.status.clear();
                }
            }

            Some(Err(mpsc::TryRecvError::Disconnected)) => self.merge.pick = None,

            Some(Err(mpsc::TryRecvError::Empty)) | None => {}
        }

        let finished = self.merge.run.as_ref().map(|receiver| receiver.try_recv());

        match finished {
            Some(Ok(report)) => {
                self.merge.run = None;
                self.merge.log = report.log;

                let mut text = match report.result {
                    Ok(path) => format!("Готово: {}", path.display()),
                    Err(error) => error,
                };

                for warning in &report.warnings {
                    text.push('\n');
                    text.push_str(warning);
                }

                self.merge.status = text;
            }

            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.merge.run = None;
                self.merge.status = "Объединение завершилось без результата.".to_owned();
            }

            Some(Err(mpsc::TryRecvError::Empty)) | None => {}
        }
    }

    pub(super) fn show_merge_panel(&mut self, ui: &mut egui::Ui) {
        ui.collapsing(
            "Добавить свою звуковую дорожку",
            |ui| {
                let busy = self.merge_busy();

                ui.small(
                    "Объединяет готовое видео (MKV, MP4, WebM) и ваш файл MP3 в новый файл \
                 рядом с видео. Исходные файлы не меняются. В MKV звук копируется без \
                 потерь, в MP4 новая дорожка кодируется в AAC.",
                );

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Выбрать видео…"))
                        .clicked()
                    {
                        self.start_merge_pick(Slot::Video);
                    }
                    ui.label(file_name(self.merge.video.as_deref()));
                });

                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Выбрать MP3…"))
                        .clicked()
                    {
                        self.start_merge_pick(Slot::Audio);
                    }
                    ui.label(file_name(self.merge.audio.as_deref()));
                });

                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Название дорожки:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.merge.title).desired_width(260.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Язык (rus, eng, ukr…):");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.merge.language)
                                .desired_width(70.0),
                        );
                    });
                    ui.checkbox(&mut self.merge.make_default, "Сделать эту дорожку основной");
                });

                if let Some(video) = &self.merge.video {
                    match merge::output_path(video) {
                        Ok(path) => ui.small(format!("Результат: {}", path.display())),
                        Err(error) => {
                            ui.colored_label(egui::Color32::from_rgb(240, 180, 90), error)
                        }
                    };
                }

                let ready = self.merge.video.is_some() && self.merge.audio.is_some();

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(ready && !busy, egui::Button::new("Объединить"))
                        .clicked()
                    {
                        self.start_merge();
                    }
                    if self.merge.run.is_some() {
                        ui.spinner();
                    }
                });

                if !self.merge.status.is_empty() {
                    ui.label(&self.merge.status);
                }

                if !self.merge.log.is_empty() {
                    ui.collapsing("Журнал FFmpeg", |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("merge_log")
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for line in &self.merge.log {
                                    ui.label(egui::RichText::new(line).monospace());
                                }
                            });
                    });
                }
            },
        );
    }
}
