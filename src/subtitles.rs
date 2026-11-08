//! Субтитры: список языков из анализа ссылки и аргументы yt-dlp.
use crate::models::{Quality, VideoContainer};
use serde_json::Value;

/// Предел языков за один запрос: много автоматических переводов
/// чаще приводят к ответу 429.
pub const MAX_LANGUAGES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub code: String,
    pub name: String,
    pub auto: bool,
}

impl Track {
    pub fn label(&self) -> String {
        let base = if self.name.is_empty() || self.name == self.code {
            self.code.clone()
        } else {
            format!("{} — {}", self.code, self.name)
        };
        if self.auto {
            format!("{base} (автоматические)")
        } else {
            base
        }
    }
}

/// Код попадает в регулярное выражение --sub-langs, поэтому допускаем только простые коды.
fn safe_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 32
        && !code.starts_with('-')
        && code != "all"
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn collect(root: &Value, key: &str, auto: bool, out: &mut Vec<Track>) {
    let Some(map) = root.get(key).and_then(Value::as_object) else {
        return;
    };
    for (code, entries) in map {
        if code == "live_chat" || !safe_code(code) {
            continue;
        }
        let Some(list) = entries.as_array().filter(|list| !list.is_empty()) else {
            continue;
        };
        if out.iter().any(|track| track.code == *code) {
            continue;
        }
        let name = list
            .iter()
            .find_map(|entry| entry.get("name").and_then(Value::as_str))
            .unwrap_or("")
            .to_owned();
        out.push(Track {
            code: code.clone(),
            name,
            auto,
        });
    }
}

/// Ручные субтитры идут первыми; если язык есть в обоих списках, остаётся ручной.
pub fn parse_tracks(root: &Value) -> Vec<Track> {
    let mut tracks = Vec::new();
    collect(root, "subtitles", false, &mut tracks);
    collect(root, "automatic_captions", true, &mut tracks);
    tracks.sort_by(|a, b| (a.auto, &a.code).cmp(&(b.auto, &b.code)));
    tracks
}

/// Проверенный запрос на субтитры для одной задачи.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub langs: Vec<String>,
    pub auto: bool,
    pub save: bool,
    pub embed: bool,
}

pub fn build_request(
    tracks: &[Track],
    selected: &[String],
    save: bool,
    embed: bool,
    quality: Quality,
    container: VideoContainer,
    single: bool,
) -> Result<Request, String> {
    if selected.is_empty() {
        return Ok(Request::default());
    }
    if !single {
        return Err(
            "Субтитры можно выбрать только для одной проанализированной ссылки.".to_owned(),
        );
    }
    if quality == Quality::AudioMp3 {
        return Err("Для режима «Только аудио» снимите выбор субтитров.".to_owned());
    }
    if selected.len() > MAX_LANGUAGES {
        return Err(format!(
            "Можно выбрать не больше {MAX_LANGUAGES} языков субтитров."
        ));
    }
    if !save && !embed {
        return Err("Выберите, как получить субтитры: отдельным файлом или встроить.".to_owned());
    }
    if embed && container == VideoContainer::Webm {
        return Err("Для WebM встраивание субтитров не поддерживается. \
             Выберите MKV или MP4 либо снимите «Встроить в видео»."
            .to_owned());
    }
    let mut auto = false;
    for code in selected {
        match tracks.iter().find(|track| track.code == *code) {
            Some(track) => auto |= track.auto,
            None => {
                return Err(format!(
                    "Язык субтитров «{code}» недоступен для этой ссылки."
                ))
            }
        }
    }
    Ok(Request {
        langs: selected.to_vec(),
        auto,
        save,
        embed,
    })
}

/// Режим «только встроить» не передаёт --write-subs: yt-dlp сам удалит файлы после встраивания.
pub fn push_args(args: &mut Vec<String>, langs: &[String], auto: bool, save: bool, embed: bool) {
    if save {
        args.push("--write-subs".to_owned());
    }
    if auto {
        args.push("--write-auto-subs".to_owned());
    }
    args.push("--sub-langs".to_owned());
    args.push(langs.join(","));
    args.push("--convert-subs".to_owned());
    args.push("srt".to_owned());
    if embed {
        args.push("--embed-subs".to_owned());
    }
}

pub fn summary(langs: &[String], save: bool, embed: bool) -> String {
    let mode = match (save, embed) {
        (true, true) => "отдельный файл и встраивание",
        (true, false) => "отдельный файл",
        (false, true) => "встроить в видео",
        (false, false) => "не сохраняются",
    };
    format!("Субтитры: {} · {mode}", langs.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tracks() -> Vec<Track> {
        parse_tracks(&json!({
            "subtitles": {
                "ru": [{"ext": "vtt", "name": "Russian"}],
                "live_chat": [{"ext": "json"}],
                "-bad": [{"ext": "vtt"}],
                "a.b": [{"ext": "vtt"}],
                "en": []
            },
            "automatic_captions": {
                "ru": [{"ext": "vtt", "name": "Russian"}],
                "en": [{"ext": "vtt", "name": "English"}]
            }
        }))
    }

    #[test]
    fn parse_filters_and_orders() {
        let tracks = tracks();
        let codes: Vec<(&str, bool)> = tracks
            .iter()
            .map(|track| (track.code.as_str(), track.auto))
            .collect();
        assert_eq!(codes, vec![("ru", false), ("en", true)]);
    }

    #[test]
    fn labels_mark_automatic() {
        let tracks = tracks();
        assert_eq!(tracks[0].label(), "ru — Russian");
        assert!(tracks[1].label().contains("автоматические"));
    }

    #[test]
    fn missing_keys_give_no_tracks() {
        assert!(parse_tracks(&json!({})).is_empty());
    }

    fn request(selected: &[&str], save: bool, embed: bool) -> Result<Request, String> {
        let selected: Vec<String> = selected.iter().map(|s| (*s).to_owned()).collect();
        build_request(
            &tracks(),
            &selected,
            save,
            embed,
            Quality::Best,
            VideoContainer::Mkv,
            true,
        )
    }

    #[test]
    fn empty_selection_is_default() {
        assert_eq!(request(&[], false, false).unwrap(), Request::default());
    }

    #[test]
    fn valid_selection_detects_auto() {
        let manual = request(&["ru"], true, false).unwrap();
        assert!(!manual.auto);
        let both = request(&["ru", "en"], true, true).unwrap();
        assert!(both.auto);
        assert_eq!(both.langs, vec!["ru", "en"]);
    }

    #[test]
    fn rejects_unknown_language_and_no_mode() {
        assert!(request(&["de"], true, false).is_err());
        assert!(request(&["ru"], false, false).is_err());
    }

    #[test]
    fn rejects_too_many_languages() {
        assert!(request(&["ru", "en", "ru", "en"], true, false).is_err());
    }

    #[test]
    fn webm_blocks_embedding_but_allows_file() {
        let selected = vec!["ru".to_owned()];
        let build = |embed| {
            build_request(
                &tracks(),
                &selected,
                true,
                embed,
                Quality::Best,
                VideoContainer::Webm,
                true,
            )
        };
        assert!(build(true).is_err());
        assert!(build(false).is_ok());
    }

    #[test]
    fn mp3_and_groups_are_rejected() {
        let selected = vec!["ru".to_owned()];
        assert!(build_request(
            &tracks(),
            &selected,
            true,
            false,
            Quality::AudioMp3,
            VideoContainer::Mkv,
            true
        )
        .is_err());
        assert!(build_request(
            &tracks(),
            &selected,
            true,
            false,
            Quality::Best,
            VideoContainer::Mkv,
            false
        )
        .is_err());
    }

    #[test]
    fn summary_describes_mode() {
        let langs = vec!["ru".to_owned(), "en".to_owned()];
        assert_eq!(
            summary(&langs, true, false),
            "Субтитры: ru, en · отдельный файл"
        );
        assert!(summary(&langs, false, true).contains("встроить"));
    }
}
