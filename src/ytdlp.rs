//! Всё, что связано с yt-dlp: аргументы, разбор JSON, запуск процесса.

use crate::models::*;
use crate::platform;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

const YT_DLP: &str = "yt-dlp";

// --------------------------------------------------
// Селектор форматов и аргументы
// --------------------------------------------------

pub fn build_format(quality: Quality, audio_id: Option<&str>, container: VideoContainer) -> String {
    if quality == Quality::AudioMp3 {
        return audio_id
            .map(str::to_owned)
            .unwrap_or_else(|| "bestaudio/best".to_owned());
    }

    let height = quality.height_filter();

    match container {
        VideoContainer::Mkv | VideoContainer::Mp4 => match audio_id {
            Some(id) => format!("bv{height}+{id}"),
            None => format!("bv*{height}+ba/b{height}"),
        },

        VideoContainer::Webm => {
            let video = format!("bv{height}[ext=webm]");

            match audio_id {
                Some(id) => format!("{video}+{id}"),

                None => format!("{video}+ba[ext=webm]/b{height}[ext=webm]"),
            }
        }
    }
}

fn output_template(playlist: bool) -> &'static str {
    if playlist {
        "%(playlist_title|Плейлист)s/\
         %(playlist_index|0)03d - %(title)s [%(id)s].%(ext)s"
    } else {
        "%(title)s [%(id)s].%(ext)s"
    }
}

fn push_connection(args: &mut Vec<String>, browser: Option<&str>, proxy: Option<&str>) {
    if let Some(browser) = browser {
        args.push("--cookies-from-browser".to_owned());
        args.push(browser.to_owned());
    }

    if let Some(proxy) = proxy {
        args.push("--proxy".to_owned());
        args.push(proxy.to_owned());
    }
}

/// Аргументы для получения списка форматов (без скачивания).
pub fn info_args(url: &str, browser: Option<&str>, proxy: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "--ignore-config",
        "--no-playlist",
        "--skip-download",
        "--dump-single-json",
        "--socket-timeout",
        "30",
        "--extractor-retries",
        "1",
    ]
    .iter()
    .map(|part| (*part).to_owned())
    .collect();

    let browser = browser.filter(|_| crate::rules::is_youtube(url));
    push_connection(&mut args, browser, proxy);

    args.push("--".to_owned());
    args.push(url.to_owned());
    args
}

/// Аргументы для скачивания. URL всегда последний, после «--».
pub fn download_args(spec: &DownloadSpec) -> Vec<String> {
    let mut args: Vec<String> = [
        "--ignore-config",
        "--newline",
        "--no-colors",
        "--progress",
        "--socket-timeout",
        "30",
        "--extractor-retries",
        "1",
    ]
    .iter()
    .map(|part| (*part).to_owned())
    .collect();

    if spec.playlist {
        args.push("--yes-playlist".to_owned());
        args.push("--no-abort-on-error".to_owned());
    } else {
        args.push("--no-playlist".to_owned());
    }

    let browser = spec
        .browser
        .as_deref()
        .filter(|_| crate::rules::is_youtube(&spec.url));
    push_connection(&mut args, browser, spec.proxy.as_deref());

    if spec.embed_cover {
        args.push("--embed-thumbnail".to_owned());
    }

    if spec.save_cover {
        args.push("--write-thumbnail".to_owned());
    }

    if spec.embed_cover || spec.save_cover {
        args.push("--convert-thumbnails".to_owned());
        args.push("jpg".to_owned());
    }

    if spec.quality != Quality::AudioMp3
        && !spec.playlist
        && !spec.subtitle_langs.is_empty()
        && (spec.subtitle_save || spec.subtitle_embed)
    {
        crate::subtitles::push_args(
            &mut args,
            &spec.subtitle_langs,
            spec.subtitle_auto,
            spec.subtitle_save,
            spec.subtitle_embed,
        );
    }

    if spec.quality == Quality::AudioMp3 {
        for part in ["-x", "--audio-format", "mp3", "--audio-quality", "0"] {
            args.push(part.to_owned());
        }
    } else {
        args.push("--merge-output-format".to_owned());
        args.push(spec.container.extension().to_owned());
        args.push("--remux-video".to_owned());
        args.push(spec.container.extension().to_owned());
    }

    if spec.quality != Quality::AudioMp3 && !spec.extra_audio_ids.is_empty() {
        args.push("--audio-multistreams".to_owned());
    }

    args.push("-f".to_owned());
    args.push(
        spec.format_override.clone().unwrap_or_else(|| {
            build_format(spec.quality, spec.audio_id.as_deref(), spec.container)
        }),
    );

    args.push("-P".to_owned());
    args.push(spec.output_dir.to_string_lossy().into_owned());

    args.push("-o".to_owned());
    args.push(output_template(spec.playlist).to_owned());

    args.push("--".to_owned());
    args.push(spec.url.clone());
    args
}

// --------------------------------------------------
// Аудиодорожки
// --------------------------------------------------

pub fn load_info_json(
    url: &str,
    browser: Option<&str>,
    proxy: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(YT_DLP);

    command.args(info_args(url, browser, proxy));
    command.stdin(Stdio::null());
    platform::hide_console(&mut command);

    let output = command
        .output()
        .map_err(|error| format!("Не удалось запустить yt-dlp: {error}"))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).into_owned();

        return Err(if error.trim().is_empty() {
            format!("yt-dlp завершился с кодом: {}", output.status)
        } else {
            error
        });
    }

    Ok(output.stdout)
}

// --------------------------------------------------
// Запущенная загрузка
// --------------------------------------------------

pub struct RunningDownload {
    child: Child,
    pub lines: Receiver<String>,
    readers: Vec<JoinHandle<()>>,
    finished: bool,
}

impl RunningDownload {
    pub fn start(spec: &DownloadSpec) -> Result<Self, String> {
        std::fs::create_dir_all(&spec.output_dir)
            .map_err(|error| format!("Не удалось создать папку: {error}"))?;

        let mut command = Command::new(YT_DLP);

        command
            .args(download_args(spec))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        platform::prepare_process(&mut command);

        let mut child = command
            .spawn()
            .map_err(|error| format!("Не удалось запустить yt-dlp: {error}"))?;

        let (sender, lines) = mpsc::channel();
        let mut readers = Vec::new();

        if let Some(stdout) = child.stdout.take() {
            readers.push(spawn_reader(stdout, sender.clone()));
        }

        if let Some(stderr) = child.stderr.take() {
            readers.push(spawn_reader(stderr, sender.clone()));
        }

        drop(sender);

        Ok(Self {
            child,
            lines,
            readers,
            finished: false,
        })
    }

    /// Проверяет завершение без блокировки. Some — процесс закончился.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        match self.child.try_wait() {
            Ok(Some(status)) => {
                if !self.readers.iter().all(|reader| reader.is_finished()) {
                    return None;
                }

                self.finished = true;

                Some(if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "yt-dlp завершился с ошибкой: {status}. \
                         Подробности в журнале."
                    ))
                })
            }

            Ok(None) => None,

            Err(error) => Some(Err(format!("Ошибка проверки процесса: {error}"))),
        }
    }

    pub fn stop(&mut self) -> Result<(), String> {
        if self.finished {
            return Ok(());
        }

        match self.child.try_wait() {
            Ok(Some(_)) => {
                self.finished = true;
                return Ok(());
            }

            Ok(None) => {}

            Err(error) => return Err(error.to_string()),
        }

        if let Err(error) = platform::kill_process_tree(self.child.id()) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                self.finished = true;
                return Ok(());
            }

            return Err(error);
        }

        self.child
            .wait()
            .map_err(|error| format!("Ошибка ожидания остановки: {error}"))?;

        self.finished = true;
        Ok(())
    }
}

impl Drop for RunningDownload {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.stop();
        }
    }
}

fn spawn_reader<R>(reader: R, sender: Sender<String>) -> JoinHandle<()>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            match line {
                Ok(line) => {
                    if sender.send(line).is_err() {
                        break;
                    }
                }

                Err(error) => {
                    let _ = sender.send(format!("Ошибка чтения журнала: {error}"));
                    break;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let index = args.iter().position(|arg| arg == flag)?;
        args.get(index + 1).map(String::as_str)
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    // ---------- селектор форматов ----------

    #[test]
    fn best_quality_without_audio() {
        assert_eq!(
            build_format(Quality::Best, None, VideoContainer::Mkv),
            "bv*+ba/b"
        );
    }

    #[test]
    fn limit_applies_to_both_branches() {
        assert_eq!(
            build_format(Quality::H720, None, VideoContainer::Mp4),
            "bv*[height<=720]+ba/b[height<=720]"
        );
    }

    #[test]
    fn explicit_audio_has_no_fallback() {
        assert_eq!(
            build_format(Quality::H720, Some("251"), VideoContainer::Mkv),
            "bv[height<=720]+251"
        );
    }

    #[test]
    fn webm_filters_streams() {
        assert_eq!(
            build_format(Quality::H720, None, VideoContainer::Webm),
            "bv[height<=720][ext=webm]+ba[ext=webm]/b[height<=720][ext=webm]"
        );
        assert_eq!(
            build_format(Quality::Best, Some("251"), VideoContainer::Webm),
            "bv[ext=webm]+251"
        );
    }

    #[test]
    fn mp3_format() {
        assert_eq!(
            build_format(Quality::AudioMp3, None, VideoContainer::Mkv),
            "bestaudio/best"
        );
        assert_eq!(
            build_format(Quality::AudioMp3, Some("140"), VideoContainer::Mkv),
            "140"
        );
    }

    // ---------- аргументы загрузки ----------

    #[test]
    fn url_is_last_after_separator() {
        let args = download_args(&sample_spec());
        let n = args.len();

        assert_eq!(args[n - 2], "--");
        assert_eq!(args[n - 1], "https://example.org/video");
    }

    #[test]
    fn default_args() {
        let args = download_args(&sample_spec());

        assert!(has(&args, "--no-playlist"));
        assert!(!has(&args, "--yes-playlist"));
        assert!(!has(&args, "--proxy"));
        assert!(!has(&args, "--cookies-from-browser"));
        assert!(!has(&args, "--embed-thumbnail"));
        assert!(!has(&args, "--write-thumbnail"));
        assert!(!has(&args, "--convert-thumbnails"));
        assert_eq!(value_after(&args, "--merge-output-format"), Some("mkv"));
        assert_eq!(value_after(&args, "--remux-video"), Some("mkv"));
        assert_eq!(value_after(&args, "-f"), Some("bv*+ba/b"));
        assert_eq!(value_after(&args, "-P"), Some("/tmp/videos"));
    }

    #[test]
    fn direct_connection_passes_empty_proxy() {
        let mut spec = sample_spec();
        spec.proxy = Some(String::new());

        let args = download_args(&spec);

        assert_eq!(value_after(&args, "--proxy"), Some(""));
    }

    #[test]
    fn proxy_and_cookies_are_passed() {
        let mut spec = sample_spec();
        spec.url = "https://youtu.be/test".to_owned();
        spec.proxy = Some("socks5h://127.0.0.1:12334".to_owned());
        spec.browser = Some("firefox".to_owned());

        let args = download_args(&spec);

        assert_eq!(
            value_after(&args, "--proxy"),
            Some("socks5h://127.0.0.1:12334")
        );
        assert_eq!(
            value_after(&args, "--cookies-from-browser"),
            Some("firefox")
        );
    }

    #[test]
    fn cover_flags() {
        let mut spec = sample_spec();
        spec.embed_cover = true;

        let args = download_args(&spec);
        assert!(has(&args, "--embed-thumbnail"));
        assert!(!has(&args, "--write-thumbnail"));
        assert_eq!(value_after(&args, "--convert-thumbnails"), Some("jpg"));

        spec.embed_cover = false;
        spec.save_cover = true;

        let args = download_args(&spec);
        assert!(!has(&args, "--embed-thumbnail"));
        assert!(has(&args, "--write-thumbnail"));
        assert_eq!(value_after(&args, "--convert-thumbnails"), Some("jpg"));
    }

    #[test]
    fn playlist_args() {
        let mut spec = sample_spec();
        spec.playlist = true;

        let args = download_args(&spec);

        assert!(has(&args, "--yes-playlist"));
        assert!(has(&args, "--no-abort-on-error"));
        assert!(!has(&args, "--no-playlist"));
        assert!(value_after(&args, "-o").unwrap().contains("playlist_index"));
    }

    #[test]
    fn single_video_template_has_no_folder() {
        let args = download_args(&sample_spec());

        assert!(!value_after(&args, "-o").unwrap().contains('/'));
    }

    #[test]
    fn mp3_args() {
        let mut spec = sample_spec();
        spec.quality = Quality::AudioMp3;

        let args = download_args(&spec);

        assert!(has(&args, "-x"));
        assert_eq!(value_after(&args, "--audio-format"), Some("mp3"));
        assert!(!has(&args, "--merge-output-format"));
        assert!(!has(&args, "--remux-video"));
    }

    #[test]
    fn container_extension_is_passed() {
        let mut spec = sample_spec();
        spec.container = VideoContainer::Mp4;

        let args = download_args(&spec);

        assert_eq!(value_after(&args, "--merge-output-format"), Some("mp4"));
        assert_eq!(value_after(&args, "--remux-video"), Some("mp4"));
    }

    #[test]
    fn info_args_end_with_url() {
        let args = info_args("https://example.org/v", Some("firefox"), Some(""));
        let n = args.len();

        assert!(has(&args, "--dump-single-json"));
        assert!(has(&args, "--skip-download"));
        assert_eq!(value_after(&args, "--proxy"), Some(""));
        assert_eq!(args[n - 2], "--");
        assert_eq!(args[n - 1], "https://example.org/v");
    }
}

#[cfg(test)]
mod cookies_guard_tests {
    use super::*;
    #[test]
    fn non_youtube_ignores_saved_browser() {
        let mut spec = sample_spec();
        spec.browser = Some("firefox".to_owned());
        assert!(!download_args(&spec)
            .iter()
            .any(|a| a == "--cookies-from-browser"));
        assert!(!info_args(&spec.url, Some("firefox"), None)
            .iter()
            .any(|a| a == "--cookies-from-browser"));
        assert!(info_args("https://youtu.be/x", Some("firefox"), None)
            .iter()
            .any(|a| a == "--cookies-from-browser"));
    }
}

#[cfg(test)]
mod analyzed_format_tests {
    use super::*;
    #[test]
    fn analyzed_selector_overrides_preset() {
        let mut spec = sample_spec();
        spec.format_override = Some("137+140".into());
        let args = download_args(&spec);
        let at = args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(args[at + 1], "137+140");
    }
}

#[cfg(test)]
mod subtitle_args_tests {
    use super::*;

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let index = args.iter().position(|arg| arg == flag)?;
        args.get(index + 1).map(String::as_str)
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    fn spec(save: bool, embed: bool, auto: bool) -> DownloadSpec {
        let mut spec = sample_spec();
        spec.subtitle_langs = vec!["ru".to_owned(), "en".to_owned()];
        spec.subtitle_auto = auto;
        spec.subtitle_save = save;
        spec.subtitle_embed = embed;
        spec
    }

    #[test]
    fn no_subtitle_flags_by_default() {
        let args = download_args(&sample_spec());
        for flag in [
            "--write-subs",
            "--write-auto-subs",
            "--sub-langs",
            "--convert-subs",
            "--embed-subs",
        ] {
            assert!(!has(&args, flag), "{flag}");
        }
    }

    #[test]
    fn save_only_writes_file() {
        let args = download_args(&spec(true, false, false));
        assert!(has(&args, "--write-subs"));
        assert!(!has(&args, "--write-auto-subs"));
        assert!(!has(&args, "--embed-subs"));
        assert_eq!(value_after(&args, "--sub-langs"), Some("ru,en"));
        assert_eq!(value_after(&args, "--convert-subs"), Some("srt"));
    }

    #[test]
    fn embed_only_does_not_keep_file() {
        let args = download_args(&spec(false, true, false));
        assert!(has(&args, "--embed-subs"));
        assert!(!has(&args, "--write-subs"));
    }

    #[test]
    fn both_and_auto() {
        let args = download_args(&spec(true, true, true));
        assert!(has(&args, "--write-subs"));
        assert!(has(&args, "--write-auto-subs"));
        assert!(has(&args, "--embed-subs"));
    }

    #[test]
    fn mp3_and_playlist_ignore_subtitles() {
        let mut mp3 = spec(true, true, false);
        mp3.quality = Quality::AudioMp3;
        assert!(!has(&download_args(&mp3), "--write-subs"));

        let mut playlist = spec(true, true, false);
        playlist.playlist = true;
        assert!(!has(&download_args(&playlist), "--write-subs"));
    }

    #[test]
    fn url_stays_last_with_subtitles() {
        let args = download_args(&spec(true, true, true));
        let n = args.len();
        assert_eq!(args[n - 2], "--");
        assert_eq!(args[n - 1], "https://example.org/video");
    }
}

#[cfg(test)]
mod multi_audio_args_tests {
    use super::*;

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    #[test]
    fn multistreams_only_with_extra_audio() {
        assert!(!has(&download_args(&sample_spec()), "--audio-multistreams"));

        let mut spec = sample_spec();
        spec.audio_id = Some("a1".into());
        spec.extra_audio_ids = vec!["a2".into()];
        spec.format_override = Some("v1+a1+a2".into());
        let args = download_args(&spec);
        assert!(has(&args, "--audio-multistreams"));
        let at = args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(args[at + 1], "v1+a1+a2");
    }

    #[test]
    fn mp3_never_uses_multistreams() {
        let mut spec = sample_spec();
        spec.quality = Quality::AudioMp3;
        spec.extra_audio_ids = vec!["a2".into()];
        assert!(!has(&download_args(&spec), "--audio-multistreams"));
    }
}
