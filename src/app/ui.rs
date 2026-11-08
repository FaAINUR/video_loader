//! Отрисовка интерфейса. Логика находится в app.rs и других модулях.

use super::{App, CardAction, Page};
use crate::jobs::{MAX_HISTORY, SAVED_LOG_LINES};
use crate::models::*;
use crate::rules;
use eframe::egui;

impl App {
    pub(super) fn show_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar")
            .exact_width(210.0)
            .show(ctx, |ui| {
                ui.add_space(16.0);
                ui.heading("VideoLoader");
                ui.add_space(20.0);

                ui.selectable_value(&mut self.page, Page::Downloads, "Загрузки");

                ui.selectable_value(&mut self.page, Page::Settings, "Настройки");

                ui.add_space(20.0);

                if ui.button("Открыть папку").clicked() {
                    self.open_folder();
                }

                let pause_label = if self.queue_state.paused {
                    "Продолжить очередь"
                } else {
                    "Приостановить очередь"
                };
                if ui.button(pause_label).clicked() {
                    self.queue_state.paused = !self.queue_state.paused;
                    ctx.request_repaint();
                }
                if self.queue_state.paused {
                    ui.small("Очередь на паузе. Текущая загрузка продолжается.");
                }

                let interrupted = self
                    .items
                    .iter()
                    .filter(|item| item.status == Status::Interrupted)
                    .count();

                if interrupted > 0
                    && ui
                        .button(format!("Возобновить всё ({interrupted})"))
                        .clicked()
                {
                    self.resume_all();
                }

                if ui.button("Очистить завершённые").clicked() {
                    self.items.retain(|item| item.status.pending());
                }

                let waiting = self
                    .items
                    .iter()
                    .filter(|item| item.status == Status::Waiting)
                    .count();

                let completed = self
                    .items
                    .iter()
                    .filter(|item| item.status == Status::Completed)
                    .count();

                ui.add_space(20.0);
                ui.small(format!("Всего задач: {}", self.items.len()));
                ui.small(format!("Ожидают: {waiting}"));
                ui.small(format!("Прервано: {interrupted}"));
                ui.small(format!("Завершены: {completed}"));
            });
    }

    pub(super) fn show_downloads(&mut self, ui: &mut egui::Ui) {
        if self
            .dependencies
            .as_ref()
            .is_some_and(|r| r.needs_attention())
        {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(240, 180, 90),
                    "Окружение требует внимания.",
                );
                if ui.button("Зависимости").clicked() {
                    self.page = Page::Settings;
                }
            });
        }
        ui.heading("Новые загрузки");
        ui.add_space(12.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label("Ссылки — каждая с новой строки:");

            let response = ui.add_enabled(
                self.audio_receiver.is_none(),
                egui::TextEdit::multiline(&mut self.urls)
                    .hint_text(
                        "https://youtu.be/...\n\
                         https://www.youtube.com/playlist?list=...\n\
                         https://vkvideo.ru/video...",
                    )
                    .desired_rows(5)
                    .desired_width(f32::INFINITY),
            );

            if response.changed() {
                self.reset_audio();
                self.show_audio_window = false;
            }

            let link_count = self
                .urls
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();

            ui.small(format!("Строк со ссылками: {link_count}"));
            ui.add_space(10.0);

            let playlist_mode_changed = ui
                .add_enabled(
                    self.audio_receiver.is_none(),
                    egui::Checkbox::new(
                        &mut self.settings.download_playlists,
                        "Скачивать плейлисты целиком",
                    ),
                )
                .changed();

            if playlist_mode_changed {
                self.reset_audio();
                self.show_audio_window = false;
            }

            if self.settings.download_playlists {
                ui.colored_label(
                    egui::Color32::from_rgb(240, 180, 90),
                    "Режим плейлистов включён: могут быть скачаны \
                     все доступные видео списка.",
                );

                ui.small(
                    "Один плейлист — одна задача. Озвучка автоматическая. \
                     Для первого теста возьмите небольшой список.",
                );
            } else {
                ui.small(
                    "Для ссылки на видео с параметром плейлиста \
                     скачивается только выбранное видео.",
                );
            }

            ui.add_space(10.0);

            ui.add_enabled_ui(self.media.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Пресет (без анализа):");

                    for quality in [
                        Quality::Best,
                        Quality::H1080,
                        Quality::H720,
                        Quality::H480,
                        Quality::AudioMp3,
                    ] {
                        ui.selectable_value(&mut self.settings.quality, quality, quality.label());
                    }
                });
            });
            ui.add_space(10.0);

            ui.add_enabled_ui(self.settings.quality != Quality::AudioMp3, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Контейнер:");

                    for container in [
                        VideoContainer::Mkv,
                        VideoContainer::Mp4,
                        VideoContainer::Webm,
                    ] {
                        ui.selectable_value(
                            &mut self.settings.container,
                            container,
                            container.label(),
                        );
                    }
                });
            });

            if self.settings.quality == Quality::AudioMp3 {
                ui.small("Итоговый аудиофайл: MP3.");
            } else {
                ui.small(match self.settings.container {
                    VideoContainer::Mkv => "MKV: объединение без перекодирования.",

                    VideoContainer::Mp4 => {
                        "MP4: перепаковка без перекодирования. \
                         Совместимость плеера зависит от кодеков."
                    }

                    VideoContainer::Webm => {
                        "WebM: нужны совместимые видео- и аудиопотоки. \
                         Если их нет, выберите MKV."
                    }
                });
            }

            ui.add_space(10.0);

            let webm_video = self.settings.quality != Quality::AudioMp3
                && self.settings.container == VideoContainer::Webm;

            ui.add_enabled(
                !webm_video,
                egui::Checkbox::new(&mut self.settings.embed_cover, "Встроить обложку в файл"),
            );

            ui.checkbox(
                &mut self.settings.save_cover,
                "Сохранить обложку отдельным файлом (jpg)",
            );

            if webm_video {
                ui.small("Для WebM встраивание обложки отключено.");
            }

            ui.add_space(10.0);

            self.show_media_card(ui, link_count);

            ui.add_space(12.0);

            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        link_count > 0 && self.audio_receiver.is_none(),
                        egui::Button::new(format!("Добавить в очередь ({link_count})")),
                    )
                    .clicked()
                {
                    self.add_downloads();
                }

                if ui
                    .add_enabled(
                        !self.urls.is_empty() && self.audio_receiver.is_none(),
                        egui::Button::new("Очистить поле"),
                    )
                    .clicked()
                {
                    self.urls.clear();
                    self.reset_audio();
                    self.show_audio_window = false;
                }
            });
        });

        ui.add_space(12.0);
        self.show_merge_panel(ui);

        ui.add_space(18.0);
        ui.heading("Очередь и история");
        ui.small(
            "Задачи выполняются последовательно. Порядок и пауза сохраняются. \
             Прерванные задачи нужно возобновить вручную.",
        );
        if self.queue_state.paused {
            ui.colored_label(
                egui::Color32::from_rgb(240, 180, 90),
                "Очередь приостановлена — новые задачи не запускаются.",
            );
        }
        ui.add_space(10.0);

        self.show_queue(ui);
    }

    fn show_queue(&mut self, ui: &mut egui::Ui) {
        let mut action: Option<CardAction> = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.items.is_empty() {
                    ui.label("Пока нет загрузок.");
                }

                for item in &self.items {
                    ui.push_id(item.id, |ui| {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());

                            let heading = item
                                .title
                                .as_deref()
                                .filter(|title| !title.trim().is_empty())
                                .unwrap_or(&item.spec.url);
                            ui.label(egui::RichText::new(heading).strong());
                            ui.collapsing("Ссылка", |ui| {
                                ui.hyperlink_to(&item.spec.url, &item.spec.url);
                            });

                            ui.horizontal_wrapped(|ui| {
                                ui.label(item.status.label());
                                ui.separator();

                                ui.label(if item.spec.playlist {
                                    "Режим: плейлист"
                                } else {
                                    "Режим: отдельное видео"
                                });

                                ui.separator();
                                ui.label(item.spec.quality.label());
                                if item.spec.format_override.is_some() {
                                    ui.small("Форматы выбраны по анализу ссылки");
                                }
                                ui.separator();

                                ui.label(if item.spec.quality == Quality::AudioMp3 {
                                    "MP3"
                                } else {
                                    item.spec.container.label()
                                });
                            });

                            ui.label(format!("Озвучка: {}", item.audio_label));

                            ui.small(format!("Папка: {}", item.spec.output_dir.display()));

                            ui.small(match item.spec.proxy.as_deref() {
                                Some("") => "Подключение: напрямую",
                                Some(_) => "Подключение: через прокси",
                                None => "Подключение: по окружению",
                            });

                            ui.small(match (item.spec.embed_cover, item.spec.save_cover) {
                                (true, true) => "Обложка: встроить и сохранить файлом",
                                (true, false) => "Обложка: встроить",
                                (false, true) => "Обложка: отдельным файлом",
                                (false, false) => "Обложка: нет",
                            });

                            if item.spec.embed_cover && item.status == Status::Completed {
                                if item.cover_embedded {
                                    ui.small(
                                        "Встраивание обложки: \
                                         подтверждено журналом yt-dlp.",
                                    );
                                } else {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(240, 120, 90),
                                        "Встраивание обложки не \
                                         подтверждено журналом yt-dlp.",
                                    );
                                }
                            }

                            if !item.spec.subtitle_langs.is_empty() {
                                ui.small(crate::subtitles::summary(
                                    &item.spec.subtitle_langs,
                                    item.spec.subtitle_save,
                                    item.spec.subtitle_embed,
                                ));

                                if item.spec.subtitle_embed && item.status == Status::Completed {
                                    if item.subtitles_embedded {
                                        ui.small(
                                            "Встраивание субтитров: \
                                             подтверждено журналом yt-dlp.",
                                        );
                                    } else {
                                        ui.colored_label(
                                            egui::Color32::from_rgb(240, 120, 90),
                                            "Встраивание субтитров не \
                                             подтверждено журналом yt-dlp.",
                                        );
                                    }
                                }
                            }

                            if item.cover_problem {
                                ui.colored_label(
                                    egui::Color32::from_rgb(240, 180, 90),
                                    "В журнале есть предупреждение \
                                     про обложку.",
                                );
                            }

                            if item.status == Status::Downloading {
                                ui.add_space(8.0);

                                ui.add(egui::ProgressBar::new(item.percent).show_percentage());

                                if item.spec.playlist {
                                    ui.small(
                                        "Прогресс текущего потока, \
                                         не всего плейлиста.",
                                    );
                                }

                                ui.horizontal_wrapped(|ui| {
                                    if !item.speed.is_empty() {
                                        ui.label(format!("Скорость: {}", item.speed));
                                    }

                                    if !item.eta.is_empty() {
                                        ui.label(format!("Осталось: {}", item.eta));
                                    }
                                });
                            }

                            ui.label(&item.message);

                            ui.horizontal_wrapped(|ui| {
                                if item.status == Status::Waiting {
                                    let (up, down) = crate::queue::neighbors(&self.items, item.id);
                                    for (label, enabled, movement) in [
                                        ("Выше", up, crate::queue::Move::Up),
                                        ("Ниже", down, crate::queue::Move::Down),
                                        ("Следующей", up, crate::queue::Move::Next),
                                    ] {
                                        if ui
                                            .add_enabled(enabled, egui::Button::new(label))
                                            .clicked()
                                        {
                                            action = Some(CardAction::Move(item.id, movement));
                                        }
                                    }
                                }
                                if item.status.active() && ui.button("Отменить").clicked() {
                                    action = Some(CardAction::Cancel(item.id));
                                }

                                match item.status {
                                    Status::Interrupted => {
                                        if ui.button("Возобновить").clicked() {
                                            action = Some(CardAction::Resume(item.id));
                                        }
                                    }

                                    Status::Failed | Status::Cancelled => {
                                        if ui.button("Повторить").clicked() {
                                            action = Some(CardAction::Resume(item.id));
                                        }
                                    }

                                    _ => {}
                                }

                                if !item.status.active() && ui.button("Удалить из списка").clicked()
                                {
                                    action = Some(CardAction::Remove(item.id));
                                }
                            });

                            ui.collapsing("Журнал", |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        for line in &item.logs {
                                            ui.label(egui::RichText::new(line).monospace());
                                        }
                                    });
                            });
                        });
                    });

                    ui.add_space(10.0);
                }
            });

        match action {
            Some(CardAction::Cancel(id)) => self.cancel(id),
            Some(CardAction::Resume(id)) => self.resume(id),
            Some(CardAction::Move(id, movement)) => {
                crate::queue::move_waiting(&mut self.items, id, movement);
                ui.ctx().request_repaint();
            }

            Some(CardAction::Remove(id)) => {
                self.items.retain(|item| item.id != id);
            }

            None => {}
        }
    }

    pub(super) fn show_audio_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_audio_window {
            return;
        }

        let mut open = true;
        let mut apply = false;
        let mut cancel = false;

        egui::Window::new("Выбор озвучки")
            .open(&mut open)
            .default_width(700.0)
            .show(ctx, |ui| {
                if self.audio_receiver.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Получаем список аудиодорожек...");
                    });
                    return;
                }

                egui::ScrollArea::vertical()
                    .id_salt("audio_status")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        ui.label(&self.audio_status);
                    });

                ui.add_space(10.0);

                ui.small(
                    "Один язык может иметь несколько вариантов качества \
                     и кодека. Для WebM выбирайте совместимую дорожку.",
                );

                ui.add_space(10.0);

                egui::ScrollArea::vertical()
                    .id_salt("audio_options")
                    .max_height(330.0)
                    .show(ui, |ui| {
                        ui.radio_value(&mut self.temporary_audio_id, None, "Автоматически");

                        for option in &self.audio_options {
                            ui.radio_value(
                                &mut self.temporary_audio_id,
                                Some(option.id.clone()),
                                &option.label,
                            );
                        }
                    });

                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    if ui.button("Применить").clicked() {
                        apply = true;
                    }

                    if ui.button("Отмена").clicked() {
                        cancel = true;
                    }
                });
            });

        if apply {
            self.selected_audio = self
                .temporary_audio_id
                .as_ref()
                .and_then(|id| self.audio_options.iter().find(|option| &option.id == id))
                .cloned();
        }

        self.show_audio_window = open && !apply && !cancel;
    }

    pub(super) fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Настройки");
        ui.add_space(16.0);
        ui.label("Папка сохранения:");

        let choosing = self.folder_receiver.is_some();

        ui.horizontal(|ui| {
            let width = (ui.available_width() - 130.0).max(100.0);

            ui.add_enabled(
                !choosing,
                egui::TextEdit::singleline(&mut self.settings.output_dir).desired_width(width),
            );

            if ui
                .add_enabled(!choosing, egui::Button::new("Обзор…"))
                .clicked()
            {
                self.browse_output_folder();
            }

            if choosing {
                ui.spinner();
            }
        });

        ui.small("Новая папка применяется к следующим добавленным задачам.");

        ui.add_space(16.0);
        ui.separator();
        ui.heading("Сессия браузера");

        let mut changed = false;

        ui.add_enabled_ui(self.audio_receiver.is_none(), |ui| {
            changed |= ui
                .checkbox(
                    &mut self.settings.use_browser_cookies,
                    "Использовать cookies браузера для YouTube",
                )
                .changed();

            ui.add_enabled_ui(self.settings.use_browser_cookies, |ui| {
                egui::ComboBox::from_label("Браузер")
                    .selected_text(&self.settings.browser)
                    .show_ui(ui, |ui| {
                        for browser in BROWSERS {
                            changed |= ui
                                .selectable_value(
                                    &mut self.settings.browser,
                                    browser.to_owned(),
                                    browser,
                                )
                                .changed();
                        }
                    });
            });
        });

        if changed {
            self.reset_audio();
            self.show_audio_window = false;
        }

        ui.small(
            "Cookies читает yt-dlp из локального браузера. \
             Сами cookies в настройках не сохраняются.",
        );

        ui.add_space(16.0);
        ui.separator();
        ui.heading("Подключение");

        let mut proxy_changed = false;

        for (mode, label) in [
            (ProxyMode::Auto, "Авто: прокси только для YouTube"),
            (ProxyMode::Always, "Всегда через прокси"),
            (ProxyMode::Never, "Без прокси"),
        ] {
            proxy_changed |= ui
                .radio_value(&mut self.settings.proxy_mode, mode, label)
                .changed();
        }

        ui.add_enabled_ui(self.settings.proxy_mode != ProxyMode::Never, |ui| {
            ui.label("Адрес прокси:");

            proxy_changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.settings.proxy_url)
                        .hint_text("socks5h://127.0.0.1:12334")
                        .desired_width(350.0),
                )
                .changed();
        });

        if proxy_changed {
            self.reset_audio();
            self.show_audio_window = false;
        }

        if !rules::valid_proxy(self.settings.proxy_url.trim()) {
            ui.colored_label(egui::Color32::from_rgb(240, 120, 90), rules::PROXY_ERROR);
        }

        ui.small(
            "В режиме «Авто» VK, Rutube и другие сайты идут напрямую. \
             Если у вас системный VPN, оставьте адрес пустым.",
        );

        ui.small(
            "Прямое подключение передаётся как --proxy \"\", поэтому \
             переменная ALL_PROXY не должна влиять на такие задачи.",
        );

        ui.add_space(16.0);
        ui.separator();
        ui.heading("Обложки");

        ui.small(
            "MKV: yt-dlp прикрепляет jpg как вложение. Не все плееры \
             и файловые менеджеры показывают его.",
        );

        ui.small(
            "MP4: yt-dlp пробует mutagen, AtomicParsley и ffmpeg. \
             Если встраивание не подтверждено, проверьте журнал.",
        );

        ui.small(
            "Проверка файла: ffprobe -hide_banner файл.mkv \
             (без -select_streams v: вложения иначе не видны).",
        );

        ui.add_space(16.0);
        ui.separator();

        self.show_dependencies(ui);

        ui.add_space(16.0);
        ui.small(
            "Настройки и очередь сохраняются автоматически \
             и при штатном закрытии приложения.",
        );

        ui.small(format!(
            "История хранит не более {MAX_HISTORY} завершённых задач; \
             для каждой — последние {SAVED_LOG_LINES} строк журнала."
        ));
    }
}

impl App {
    fn show_media_card(&mut self, ui: &mut egui::Ui, link_count: usize) {
        let single = link_count == 1 && !self.settings.download_playlists;
        if !single {
            ui.small("Для группы ссылок и плейлистов используются общие пресеты и автоматическая озвучка.");
            return;
        }
        if ui
            .add_enabled(
                self.audio_receiver.is_none(),
                egui::Button::new("Анализировать ссылку"),
            )
            .clicked()
        {
            self.start_audio_selection();
        }
        if self.audio_receiver.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Получаем информацию о видео...");
            });
        }
        if !self.audio_status.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("analysis_status")
                .max_height(90.0)
                .show(ui, |ui| {
                    ui.label(&self.audio_status);
                });
        }
        let Some(info) = self.media.as_ref() else {
            return;
        };
        ui.separator();
        ui.label(egui::RichText::new(&info.title).strong());
        ui.label(format!(
            "Автор: {} · Длительность: {} · Источник: {}",
            info.author, info.duration, info.site
        ));
        let current = if self.settings.quality == Quality::AudioMp3 {
            "Только аудио (MP3)".into()
        } else {
            self.resolution
                .and_then(|i| info.resolutions.get(i))
                .map(|r| r.label())
                .unwrap_or_else(|| "Максимальное доступное".into())
        };
        egui::ComboBox::from_id_salt("real_quality")
            .selected_text(current)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        self.resolution.is_none() && self.settings.quality != Quality::AudioMp3,
                        "Максимальное доступное",
                    )
                    .clicked()
                {
                    self.resolution = None;
                    self.settings.quality = Quality::Best;
                }
                for (index, r) in info.resolutions.iter().enumerate() {
                    if ui
                        .selectable_label(
                            self.resolution == Some(index)
                                && self.settings.quality != Quality::AudioMp3,
                            r.label(),
                        )
                        .clicked()
                    {
                        self.resolution = Some(index);
                        self.settings.quality = Quality::Best;
                    }
                }
                if ui
                    .selectable_label(
                        self.settings.quality == Quality::AudioMp3,
                        "Только аудио (MP3)",
                    )
                    .clicked()
                {
                    self.resolution = None;
                    self.settings.quality = Quality::AudioMp3;
                }
            });
        ui.separator();
        ui.label(egui::RichText::new("Озвучка").strong());
        let audio_pairs = info.audio_pairs();
        if audio_pairs.is_empty() {
            ui.small(
                "Источник не вернул отдельных аудиодорожек: будет использован звук по умолчанию.",
            );
        } else {
            egui::ScrollArea::vertical()
                .id_salt("audio_tracks")
                .max_height(120.0)
                .show(ui, |ui| {
                    for pair in &audio_pairs {
                        let mut picked = self.audio_picks.contains(pair);
                        let label =
                            format!("{} · {}", crate::media::language_label(&pair.0), pair.1);
                        if ui.checkbox(&mut picked, label).changed() {
                            if !picked {
                                self.audio_picks.retain(|known| known != pair);
                            } else if self.audio_picks.len() < MAX_AUDIO_TRACKS {
                                self.audio_picks.push(pair.clone());
                            }
                        }
                    }
                });
            if self.audio_picks.is_empty() {
                ui.small("Ничего не выбрано: озвучка выберется автоматически.");
            } else {
                ui.small(format!(
                    "Выбрано дорожек: {} из {}. Первая выбранная становится основной.",
                    self.audio_picks.len(),
                    MAX_AUDIO_TRACKS
                ));
            }
            if self.settings.quality == Quality::AudioMp3 && self.audio_picks.len() > 1 {
                ui.colored_label(
                    egui::Color32::from_rgb(240, 180, 90),
                    "Для режима MP3 оставьте одну дорожку.",
                );
            }
            if self.audio_picks.len() > 1 && self.settings.container == VideoContainer::Mp4 {
                ui.small(
                    "MP4: часть плееров показывает только первую дорожку. \
                     Для переключения надёжнее MKV.",
                );
            }
        }
        ui.separator();
        ui.label(egui::RichText::new("Субтитры").strong());
        let audio_only = self.settings.quality == Quality::AudioMp3;
        let webm_container = !audio_only && self.settings.container == VideoContainer::Webm;
        if audio_only {
            ui.small("Для режима «Только аудио (MP3)» субтитры недоступны.");
        } else if info.subtitles.is_empty() {
            ui.small("Источник не вернул субтитры для этого видео.");
        } else {
            if info.subtitles.iter().any(|track| track.auto)
                && ui
                    .checkbox(&mut self.sub_show_auto, "Показать автоматические субтитры")
                    .changed()
                && !self.sub_show_auto
            {
                self.sub_selected.retain(|code| {
                    info.subtitles
                        .iter()
                        .any(|track| track.code == *code && !track.auto)
                });
            }
            egui::ScrollArea::vertical()
                .id_salt("subtitle_languages")
                .max_height(120.0)
                .show(ui, |ui| {
                    for track in info
                        .subtitles
                        .iter()
                        .filter(|track| !track.auto || self.sub_show_auto)
                    {
                        let mut selected = self.sub_selected.contains(&track.code);
                        if ui.checkbox(&mut selected, track.label()).changed() {
                            if !selected {
                                self.sub_selected.retain(|code| *code != track.code);
                            } else if self.sub_selected.len() < crate::subtitles::MAX_LANGUAGES {
                                self.sub_selected.push(track.code.clone());
                            }
                        }
                    }
                });
            ui.small(format!(
                "Выбрано языков: {} из {}.",
                self.sub_selected.len(),
                crate::subtitles::MAX_LANGUAGES
            ));
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.sub_save, "Сохранить отдельным файлом (srt)");
                ui.add_enabled(
                    !webm_container,
                    egui::Checkbox::new(&mut self.sub_embed, "Встроить в видео"),
                );
            });
            if webm_container {
                ui.small(
                    "Для WebM встраивание субтитров не поддерживается. \
                     Выберите MKV или MP4 либо сохраняйте субтитры файлом.",
                );
            }
            if self.sub_show_auto {
                ui.small(
                    "Автоматические субтитры могут не загрузиться: \
                     сайт иногда отвечает ошибкой 429.",
                );
            }
        }
        let webm = self.settings.quality != Quality::AudioMp3
            && self.settings.container == VideoContainer::Webm;
        let result = info.audio_options(&self.audio_picks, webm).and_then(|a| {
            info.selector(
                self.resolution.and_then(|i| info.resolutions.get(i)),
                self.settings.quality,
                self.settings.container,
                &a,
            )
        });
        match result {
            Ok(selector) => {
                ui.collapsing("Технические подробности", |ui| {
                    ui.monospace(format!("Выбранные ID: {selector}"));
                    egui::ScrollArea::vertical()
                        .id_salt("format_details")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for f in &info.formats {
                                ui.monospace(format!(
                                    "{} · {}p · {} fps · {} · {} · {} · {}",
                                    f.id, f.height, f.fps, f.ext, f.codec, f.language, f.track
                                ));
                            }
                        });
                });
            }
            Err(e) => {
                ui.colored_label(egui::Color32::from_rgb(240, 180, 90), e);
            }
        }
        ui.small("После анализа список качества заменяет пресеты. Совместимость проверяется перед добавлением.");
    }
}

impl App {
    fn show_dependencies(&mut self, ui: &mut egui::Ui) {
        use crate::dependencies::State;
        ui.heading("Зависимости");
        if ui
            .add_enabled(
                self.dependency_receiver.is_none() && self.install_receiver.is_none(),
                egui::Button::new("Проверить окружение повторно"),
            )
            .clicked()
        {
            self.check_dependencies();
        }
        if self.dependency_receiver.is_some() {
            ui.spinner();
            ui.label("Проверяем программы и версии...");
        }
        if self.install_receiver.is_some() {
            ui.spinner();
            ui.label("Ожидаем закрытия терминала установки.");
        }
        let Some(report) = &self.dependencies else {
            return;
        };
        for entry in &report.entries {
            let state = match entry.state {
                State::Ready => "Найден / проверен",
                State::Missing => "Не найден",
                State::Broken => "Ошибка проверки или запуска",
                State::Timeout => "Тайм-аут",
                State::Unverified => "Не проверен",
            };
            ui.label(format!("{} — {}", entry.name, state));
            ui.small(&entry.detail);
            if let Some(path) = &entry.path {
                ui.monospace(path.to_string_lossy().into_owned());
            }
        }
        ui.small("Наличие компонентов не гарантирует доступ к сайту. Для проверки YouTube проанализируйте ссылку.");
        ui.small("Версия Deno отображается для диагностики; совместимость с установленной версией yt-dlp требует проверки на реальной ссылке.");
        let packages = report.packages();
        if report.arch && !packages.is_empty() {
            if let Ok(command) = crate::dependencies::install_command(&packages) {
                ui.separator();
                ui.label("Предлагаемая команда установки:");
                ui.monospace(&command);
                ui.colored_label(egui::Color32::from_rgb(240,180,90),
                    "Внимание: -Syu обновляет всю систему. Прочитайте вывод pacman перед подтверждением.");
                if ui.button("Скопировать команду").clicked() {
                    ui.ctx().copy_text(command);
                }
                let can_install = self.install_receiver.is_none()
                    && self.dependency_receiver.is_none()
                    && !self.items.iter().any(|i| i.running.is_some());
                if ui
                    .add_enabled(can_install, egui::Button::new("Установить зависимости…"))
                    .clicked()
                {
                    self.install_packages = packages.iter().map(|p| (*p).to_owned()).collect();
                    self.install_confirmation = true;
                }
                ui.small("Уже установленные пакеты с --needed не переустанавливаются. Установка доступна после завершения текущей загрузки. PATH после установки может по-прежнему указывать на другую копию программы — смотрите пути выше.");
            }
        } else if !report.arch {
            ui.small("Автоустановка доступна только в Arch / Omarchy. На других системах установите компоненты вручную и проверьте PATH.");
        }
    }
    pub(super) fn show_installation_confirmation(&mut self, ctx: &egui::Context) {
        if !self.install_confirmation {
            return;
        }
        let refs: Vec<&str> = self.install_packages.iter().map(String::as_str).collect();
        let Ok(command) = crate::dependencies::install_command(&refs) else {
            self.install_confirmation = false;
            return;
        };
        let mut open = true;
        let mut install = false;
        let mut cancel = false;
        egui::Window::new("Подтверждение установки зависимостей").open(&mut open)
            .collapsible(false).resizable(true).default_width(620.0).show(ctx,|ui| {
                ui.label("Будет открыт терминал со следующей командой:");
                ui.monospace(&command);
                ui.label("Команда включает полное обновление системы. Потребуются интернет и подтверждение pacman. Проверьте список пакетов в терминале.");
                ui.label("Пароль вводится только в терминале для sudo; приложение его не получает. Очередь будет поставлена на паузу и останется на паузе после установки.");
                ui.horizontal(|ui| {
                    if ui.button("Подтвердить и открыть терминал").clicked() { install=true; }
                    if ui.button("Отмена").clicked() { cancel=true; }
                    if ui.button("Скопировать команду").clicked() { ctx.copy_text(command.clone()); }
                });
            });
        self.install_confirmation = open && !install && !cancel;
        if install {
            self.start_installation();
        }
    }
}
