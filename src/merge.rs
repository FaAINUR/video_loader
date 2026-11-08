//! Добавление своей звуковой дорожки в готовое видео через FFmpeg.
//! Исходные файлы не меняются: результат пишется в новый файл рядом с видео.

use crate::platform;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FFMPEG: &str = "ffmpeg";
const FFPROBE: &str = "ffprobe";
const MAX_TITLE_CHARS: usize = 100;
const MAX_LOG_LINES: usize = 200;
const DURATION_TOLERANCE_SECONDS: f64 = 2.0;

/// Двухбуквенные коды, у которых нет разночтений в трёхбуквенной записи.
const TWO_LETTER_CODES: [(&str, &str); 12] = [
    ("ru", "rus"),
    ("en", "eng"),
    ("uk", "ukr"),
    ("be", "bel"),
    ("kk", "kaz"),
    ("pl", "pol"),
    ("tr", "tur"),
    ("es", "spa"),
    ("it", "ita"),
    ("pt", "por"),
    ("ja", "jpn"),
    ("ko", "kor"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mkv,
    Mp4,
}

impl Container {
    fn extension(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Mp4 => "mp4",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub video: PathBuf,
    pub audio: PathBuf,
    pub title: String,
    pub language: String,
    pub make_default: bool,
}

#[derive(Debug)]
pub struct Report {
    pub result: Result<PathBuf, String>,
    pub warnings: Vec<String>,
    pub log: Vec<String>,
}

#[derive(Debug)]
struct Plan {
    container: Container,
    output: PathBuf,
    language: String,
    title: String,
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_lowercase()
}

/// MKV и WebM дают MKV, MP4 даёт MP4. MP3 нельзя положить в WebM.
pub fn container_for(video: &Path) -> Result<Container, String> {
    match extension(video).as_str() {
        "mp4" | "m4v" => Ok(Container::Mp4),
        "mkv" | "webm" => Ok(Container::Mkv),
        _ => Err("Поддерживаются видеофайлы MKV, MP4 и WebM.".to_owned()),
    }
}

pub fn output_path(video: &Path) -> Result<PathBuf, String> {
    let container = container_for(video)?;
    let stem = video
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or("Не удалось определить имя видеофайла.")?;

    Ok(video.with_file_name(format!("{stem}.dub.{}", container.extension())))
}

pub fn normalize_language(input: &str) -> Result<String, String> {
    let code = input.trim().to_lowercase();

    if code.len() == 3 && code.chars().all(|c| c.is_ascii_lowercase()) {
        return Ok(code);
    }

    if let Some(entry) = TWO_LETTER_CODES.iter().find(|entry| entry.0 == code) {
        return Ok(entry.1.to_owned());
    }

    Err("Укажите язык трёхбуквенным кодом, например rus или eng.".to_owned())
}

pub fn clean_title(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();

    cleaned.trim().to_owned()
}

pub fn count_audio_streams(probe_output: &str) -> usize {
    probe_output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

pub fn parse_duration(text: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// `existing_audio` — число звуковых дорожек в видео: это номер новой дорожки.
pub fn build_args(
    request: &Request,
    output: &Path,
    container: Container,
    existing_audio: usize,
    language: &str,
    title: &str,
) -> Vec<String> {
    let n = existing_audio;
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-n", "-i"]
        .iter()
        .map(|part| (*part).to_owned())
        .collect();

    args.push(request.video.to_string_lossy().into_owned());
    args.push("-i".to_owned());
    args.push(request.audio.to_string_lossy().into_owned());

    for map in ["0:v", "0:a?", "0:s?", "1:a:0"] {
        args.push("-map".to_owned());
        args.push(map.to_owned());
    }

    args.push("-c".to_owned());
    args.push("copy".to_owned());

    if container == Container::Mp4 {
        args.push(format!("-c:a:{n}"));
        args.push("aac".to_owned());
        args.push(format!("-b:a:{n}"));
        args.push("192k".to_owned());
    }

    args.push(format!("-metadata:s:a:{n}"));
    args.push(format!("language={language}"));

    if !title.is_empty() {
        args.push(format!("-metadata:s:a:{n}"));
        args.push(format!("title={title}"));
    }

    if request.make_default {
        for index in 0..n {
            args.push(format!("-disposition:a:{index}"));
            args.push("0".to_owned());
        }
        args.push(format!("-disposition:a:{n}"));
        args.push("default".to_owned());
    }

    args.push(output.to_string_lossy().into_owned());
    args
}

fn plan(request: &Request) -> Result<Plan, String> {
    if !request.video.is_file() {
        return Err("Видеофайл не найден.".to_owned());
    }
    if !request.audio.is_file() {
        return Err("Файл MP3 не найден.".to_owned());
    }
    if extension(&request.audio) != "mp3" {
        return Err("В этой версии поддерживается только MP3.".to_owned());
    }

    let container = container_for(&request.video)?;
    let output = output_path(&request.video)?;

    if output.exists() {
        return Err(format!(
            "Файл результата уже существует: {}. Переименуйте или удалите его.",
            output.display()
        ));
    }

    Ok(Plan {
        container,
        output,
        language: normalize_language(&request.language)?,
        title: clean_title(&request.title),
    })
}

struct Captured {
    success: bool,
    stdout: String,
    stderr: String,
}

fn capture(program: &str, args: &[String]) -> Result<Captured, String> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    platform::hide_console(&mut command);

    let output = command.output().map_err(|error| {
        format!(
            "Не удалось запустить {program}: {error}. \
             Проверьте установку FFmpeg в настройках, раздел «Зависимости»."
        )
    })?;

    Ok(Captured {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn probe_args(entries: &[&str], path: &Path) -> Vec<String> {
    let mut args: Vec<String> = ["-v", "error"]
        .iter()
        .map(|part| (*part).to_owned())
        .collect();

    args.extend(entries.iter().map(|part| (*part).to_owned()));
    args.push("-i".to_owned());
    args.push(path.to_string_lossy().into_owned());
    args
}

fn duration_of(path: &Path) -> Option<f64> {
    let args = probe_args(
        &[
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ],
        path,
    );

    capture(FFPROBE, &args)
        .ok()
        .filter(|result| result.success)
        .and_then(|result| parse_duration(&result.stdout))
}

fn tail(text: &str) -> Vec<String> {
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let start = lines.len().saturating_sub(MAX_LOG_LINES);
    lines[start..].to_vec()
}

fn run_inner(
    request: &Request,
    warnings: &mut Vec<String>,
    log: &mut Vec<String>,
) -> Result<PathBuf, String> {
    let plan = plan(request)?;

    let probe = capture(
        FFPROBE,
        &probe_args(
            &[
                "-select_streams",
                "a",
                "-show_entries",
                "stream=index",
                "-of",
                "csv=p=0",
            ],
            &request.video,
        ),
    )?;

    if !probe.success {
        log.extend(tail(&probe.stderr));
        return Err(
            "Не удалось прочитать звуковые дорожки видео. Подробности — в журнале.".to_owned(),
        );
    }

    let existing_audio = count_audio_streams(&probe.stdout);

    if let (Some(video), Some(audio)) = (duration_of(&request.video), duration_of(&request.audio)) {
        if (video - audio).abs() > DURATION_TOLERANCE_SECONDS {
            warnings.push(format!(
                "Длительность отличается: видео {video:.1} с, звук {audio:.1} с. \
                 Возможен рассинхрон."
            ));
        }
    }

    let args = build_args(
        request,
        &plan.output,
        plan.container,
        existing_audio,
        &plan.language,
        &plan.title,
    );
    let result = capture(FFMPEG, &args)?;
    log.extend(tail(&result.stderr));

    if result.success {
        Ok(plan.output)
    } else {
        let _ = std::fs::remove_file(&plan.output);
        Err("FFmpeg завершился с ошибкой. Подробности — в журнале.".to_owned())
    }
}

/// Блокирующий вызов: запускайте из отдельного потока.
pub fn run(request: &Request) -> Report {
    let mut warnings = Vec::new();
    let mut log = Vec::new();
    let result = run_inner(request, &mut warnings, &mut log);

    Report {
        result,
        warnings,
        log,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(video: &str, make_default: bool) -> Request {
        Request {
            video: PathBuf::from(video),
            audio: PathBuf::from("/v/dub.mp3"),
            title: "Русский перевод".to_owned(),
            language: "ru".to_owned(),
            make_default,
        }
    }

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let index = args.iter().position(|arg| arg == flag)?;
        args.get(index + 1).map(String::as_str)
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("video-loader-merge-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn containers_follow_video_extension() {
        assert_eq!(container_for(Path::new("a.MKV")), Ok(Container::Mkv));
        assert_eq!(container_for(Path::new("a.webm")), Ok(Container::Mkv));
        assert_eq!(container_for(Path::new("a.mp4")), Ok(Container::Mp4));
        assert_eq!(container_for(Path::new("a.m4v")), Ok(Container::Mp4));
        assert!(container_for(Path::new("a.avi")).is_err());
        assert!(container_for(Path::new("noext")).is_err());
    }

    #[test]
    fn output_is_next_to_video() {
        assert_eq!(
            output_path(Path::new("/v/Film [x].webm")).unwrap(),
            PathBuf::from("/v/Film [x].dub.mkv")
        );
        assert_eq!(
            output_path(Path::new("/v/film.mp4")).unwrap(),
            PathBuf::from("/v/film.dub.mp4")
        );
    }

    #[test]
    fn language_codes() {
        assert_eq!(normalize_language(" RUS ").unwrap(), "rus");
        assert_eq!(normalize_language("ru").unwrap(), "rus");
        assert_eq!(normalize_language("en").unwrap(), "eng");
        assert!(normalize_language("").is_err());
        assert!(normalize_language("xx").is_err());
        assert!(normalize_language("русский").is_err());
        assert!(normalize_language("ru;rm").is_err());
    }

    #[test]
    fn title_is_cleaned_and_limited() {
        assert_eq!(clean_title("  Перевод\n\t "), "Перевод");
        assert_eq!(
            clean_title(&"я".repeat(300)).chars().count(),
            MAX_TITLE_CHARS
        );
    }

    #[test]
    fn probe_output_parsing() {
        assert_eq!(count_audio_streams("1\n2\n"), 2);
        assert_eq!(count_audio_streams("\n"), 0);
        assert_eq!(parse_duration("123.456\n"), Some(123.456));
        assert_eq!(parse_duration("N/A\n"), None);
        assert_eq!(parse_duration("-5\n"), None);
    }

    #[test]
    fn mkv_copies_audio_and_labels_it() {
        let args = build_args(
            &request("/v/film.mkv", false),
            Path::new("/v/film.dub.mkv"),
            Container::Mkv,
            2,
            "rus",
            "Русский перевод",
        );

        assert!(has(&args, "-n"));
        assert_eq!(value_after(&args, "-c"), Some("copy"));
        assert!(!has(&args, "-c:a:2"));
        assert!(has(&args, "1:a:0"));
        assert!(!has(&args, "-disposition:a:2"));
        assert_eq!(value_after(&args, "-metadata:s:a:2"), Some("language=rus"));
        assert!(args.contains(&"title=Русский перевод".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("/v/film.dub.mkv"));
    }

    #[test]
    fn mp4_encodes_only_new_track() {
        let args = build_args(
            &request("/v/film.mp4", false),
            Path::new("/v/film.dub.mp4"),
            Container::Mp4,
            1,
            "rus",
            "",
        );

        assert_eq!(value_after(&args, "-c:a:1"), Some("aac"));
        assert_eq!(value_after(&args, "-b:a:1"), Some("192k"));
        assert!(!args.iter().any(|arg| arg.starts_with("title=")));
    }

    #[test]
    fn default_flag_resets_other_tracks() {
        let args = build_args(
            &request("/v/film.mkv", true),
            Path::new("/v/film.dub.mkv"),
            Container::Mkv,
            2,
            "rus",
            "x",
        );

        assert_eq!(value_after(&args, "-disposition:a:0"), Some("0"));
        assert_eq!(value_after(&args, "-disposition:a:1"), Some("0"));
        assert_eq!(value_after(&args, "-disposition:a:2"), Some("default"));
    }

    #[test]
    fn plan_checks_files_and_output() {
        let dir = temp_dir("plan");
        let video = dir.join("film.mkv");
        let audio = dir.join("dub.mp3");
        std::fs::write(&video, b"v").unwrap();
        std::fs::write(&audio, b"a").unwrap();

        let good = Request {
            video: video.clone(),
            audio: audio.clone(),
            title: String::new(),
            language: "ru".to_owned(),
            make_default: false,
        };
        let planned = plan(&good).unwrap();
        assert_eq!(planned.language, "rus");
        assert_eq!(planned.output, dir.join("film.dub.mkv"));

        std::fs::write(&planned.output, b"x").unwrap();
        assert!(plan(&good).unwrap_err().contains("уже существует"));

        let wrong_audio = dir.join("dub.wav");
        std::fs::write(&wrong_audio, b"a").unwrap();
        let bad = Request {
            audio: wrong_audio,
            ..good.clone()
        };
        assert!(plan(&bad).is_err());

        let missing = Request {
            video: dir.join("none.mkv"),
            ..good
        };
        assert!(plan(&missing).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
