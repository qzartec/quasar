use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc, Mutex, OnceLock,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Language {
    #[default]
    En,
    Ru,
    De,
    Es,
    Fr,
    Zh,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Language {
    pub const ALL: [Self; 6] = [Self::En, Self::Ru, Self::De, Self::Es, Self::Fr, Self::Zh];
    pub fn code(self) -> &'static str {
        ["en", "ru", "de", "es", "fr", "zh"][self as usize]
    }
    #[allow(dead_code)]
    pub fn short(self) -> &'static str {
        ["Eng", "Rus", "Deu", "Esp", "Fra", "中文"][self as usize]
    }
    pub fn native_name(self) -> &'static str {
        [
            "English",
            "Русский",
            "Deutsch",
            "Español",
            "Français",
            "简体中文",
        ][self as usize]
    }
    pub fn from_locale(locale: &str) -> Self {
        let normalized = locale.trim().to_ascii_lowercase().replace('_', "-");
        let language = normalized.split(['-', '.', '@']).next().unwrap_or("");
        match language {
            "en" => Self::En,
            "ru" => Self::Ru,
            "de" => Self::De,
            "es" => Self::Es,
            "fr" => Self::Fr,
            "zh" => Self::Zh,
            _ => match normalized
                .split('-')
                .nth(1)
                .unwrap_or("")
                .split('.')
                .next()
                .unwrap_or("")
            {
                "ru" => Self::Ru,
                "de" | "at" => Self::De,
                "es" => Self::Es,
                "fr" => Self::Fr,
                "cn" => Self::Zh,
                _ => Self::En,
            },
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preference {
    language: Option<Language>,
}

static ACTIVE: AtomicU8 = AtomicU8::new(0);

pub fn initialize_child(locale: Option<&str>) {
    let selected = locale
        .map(Language::from_locale)
        .unwrap_or_else(|| Language::from_locale(&system_locale()));
    ACTIVE.store(selected as u8, Ordering::Release);
}
struct Writer {
    sender: Option<mpsc::Sender<Language>>,
    errors: mpsc::Receiver<String>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Writer {
    fn start() -> Self {
        let (sender, receiver) = mpsc::channel();
        let (errors_tx, errors) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            while let Ok(language) = receiver.recv() {
                if let Err(error) = crate::storage::save(
                    "language.json",
                    &Preference {
                        language: Some(language),
                    },
                ) {
                    let _ = errors_tx.send(format!("{error:#}"));
                }
            }
        });
        Self {
            sender: Some(sender),
            errors,
            thread: Some(thread),
        }
    }
    fn finish(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
static WRITER: OnceLock<Mutex<Writer>> = OnceLock::new();

#[cfg(windows)]
fn system_locale() -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, count: i32) -> i32;
    }
    let mut name = [0u16; 85];
    let count = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if count > 1 {
        String::from_utf16_lossy(&name[..count as usize - 1])
    } else {
        String::new()
    }
}
#[cfg(not(windows))]
fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

pub fn initialize() -> anyhow::Result<()> {
    let preference = crate::storage::load::<Preference>("language.json");
    let selected = preference
        .as_ref()
        .ok()
        .and_then(|p| p.language)
        .unwrap_or_else(|| Language::from_locale(&system_locale()));
    ACTIVE.store(selected as u8, Ordering::Release);
    WRITER.get_or_init(|| Mutex::new(Writer::start()));
    preference.map(|_| ())
}

pub fn reload_external() -> bool {
    let Ok(Preference {
        language: Some(selected),
    }) = crate::storage::load::<Preference>("language.json")
    else {
        return false;
    };
    let next = selected as u8;
    if ACTIVE.load(Ordering::Acquire) == next {
        return false;
    }
    ACTIVE.store(next, Ordering::Release);
    true
}

#[derive(Debug)]
pub struct LocalizedError(pub &'static str);

impl std::fmt::Display for LocalizedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(text(self.0))
    }
}

impl std::error::Error for LocalizedError {}

#[cfg(any(test, feature = "test-support"))]
thread_local! { static TEST_LANGUAGE: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) }; }
pub fn language() -> Language {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(language) = TEST_LANGUAGE.with(|value| value.get()) {
        return language;
    }
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(locale) = std::env::var("QZARTEC_TEST_LANGUAGE") {
        return Language::from_locale(&locale);
    }
    Language::ALL[ACTIVE.load(Ordering::Acquire) as usize]
}
#[cfg(any(test, feature = "test-support"))]
pub fn with_language<T>(language: Language, body: impl FnOnce() -> T) -> T {
    struct Restore(Option<Language>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_LANGUAGE.with(|value| value.set(self.0));
        }
    }
    let _restore = Restore(TEST_LANGUAGE.with(|value| value.replace(Some(language))));
    body()
}
pub fn select(language: Language) {
    #[cfg(any(test, feature = "test-support"))]
    if TEST_LANGUAGE.with(|value| {
        if value.get().is_some() {
            value.set(Some(language));
            true
        } else {
            false
        }
    }) {
        return;
    }
    ACTIVE.store(language as u8, Ordering::Release);
    if let Some(writer) = WRITER.get() {
        if let Ok(writer) = writer.lock() {
            if let Some(sender) = &writer.sender {
                let _ = sender.send(language);
            }
        }
    }
}

pub fn shutdown() {
    if let Some(writer) = WRITER.get() {
        if let Ok(mut writer) = writer.lock() {
            writer.finish();
        }
    }
}

pub fn take_error() -> Option<String> {
    let writer = WRITER.get()?;
    let writer = writer.lock().ok()?;
    writer
        .errors
        .try_recv()
        .ok()
        .map(|error| phrase("msg.d85271aeb6b9c392", &[("error", error)]))
}

type Catalog = BTreeMap<String, String>;

fn catalogs() -> &'static [Catalog; 6] {
    static CATALOGS: OnceLock<[Catalog; 6]> = OnceLock::new();
    CATALOGS.get_or_init(|| {
        [
            include_str!("../../../locales/en.json"),
            include_str!("../../../locales/ru.json"),
            include_str!("../../../locales/de.json"),
            include_str!("../../../locales/es.json"),
            include_str!("../../../locales/fr.json"),
            include_str!("../../../locales/zh.json"),
        ]
        .map(|data| serde_json::from_str(data).expect("validated localization dictionary"))
    })
}

fn source_index() -> &'static Catalog {
    static INDEX: OnceLock<Catalog> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(include_str!("../../../locales/source-index.json"))
            .expect("validated localization source index")
    })
}

pub fn legacy_window_title(title: &str) -> &str {
    static SOURCES: OnceLock<BTreeMap<&'static str, &'static str>> = OnceLock::new();
    let sources = SOURCES.get_or_init(|| {
        let mut reverse = BTreeMap::new();
        for (source, id) in source_index() {
            assert!(
                reverse.insert(id.as_str(), source.as_str()).is_none(),
                "localization source index contains a duplicate message ID"
            );
        }
        reverse
    });
    sources.get(title).copied().unwrap_or(title)
}

pub fn text(source: &str) -> &str {
    text_in(language(), source)
}
pub fn text_in(language: Language, source: &str) -> &str {
    let dictionaries = catalogs();
    let id = if dictionaries[Language::Ru as usize].contains_key(source)
        || dictionaries[Language::En as usize].contains_key(source)
        || dictionaries[language as usize].contains_key(source)
    {
        source
    } else if let Some(id) = source_index().get(source) {
        id.as_str()
    } else {
        return source;
    };
    dictionaries[language as usize]
        .get(id)
        .or_else(|| dictionaries[Language::En as usize].get(id))
        .or_else(|| dictionaries[Language::Ru as usize].get(id))
        .map(String::as_str)
        .unwrap_or(source)
}

pub fn phrase(source: &str, values: &[(&str, String)]) -> String {
    let template = text(source);
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            result.push_str(&rest[start..]);
            return result;
        };
        let name = &rest[start + 1..start + end];
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == name) {
            result.push_str(value);
        } else {
            result.push_str(&rest[start..=start + end]);
        }
        rest = &rest[start + end + 1..];
    }
    result.push_str(rest);
    result
}

#[allow(dead_code)]
pub const SELECTOR_HEIGHT: f32 = 32.;

pub fn selector(ui: &mut egui::Ui) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let current = language();
        let response = ui
            .add(
                egui::Label::new(
                    RichText::new(current.native_name())
                        .size(15.)
                        .color(egui::Color32::WHITE)
                        .underline(),
                )
                .selectable(false)
                .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        #[cfg(any(test, feature = "test-support"))]
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique("qa-language-trigger"), response.rect);
        });
        let popup = response.id.with("languages");
        if response.clicked() {
            egui::Popup::toggle_id(ui.ctx(), popup);
        }
        if let Some(chosen) = egui::Popup::from_response(&response)
            .id(popup)
            .open_memory(None)
            .align(egui::RectAlign::TOP_START)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let width = (ui.ctx().content_rect().width() - 24.).clamp(1., 510.);
                ui.set_width(width);
                egui::ScrollArea::horizontal()
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            let mut chosen = None;
                            for item in Language::ALL {
                                let option =
                                    ui.selectable_label(item == current, item.native_name());
                                #[cfg(any(test, feature = "test-support"))]
                                ui.ctx().data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::unique(("qa-language-link", item.code())),
                                        option.rect,
                                    );
                                });
                                if option.clicked() {
                                    chosen = Some(item);
                                }
                            }
                            chosen
                        })
                        .inner
                    })
                    .inner
            })
            .and_then(|r| r.inner)
        {
            select(chosen);
            egui::Popup::close_id(ui.ctx(), popup);
            ui.ctx().request_repaint();
        }
    });
    while let Some(message) = take_error() {
        crate::ui_widgets::notify(
            ui.ctx(),
            egui::Id::unique("language-preference-save"),
            &message,
        );
    }
}


