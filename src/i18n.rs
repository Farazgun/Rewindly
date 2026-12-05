use fluent::FluentArgs;
use i18n_embed::{I18nAssets, LanguageLoader, fluent::FluentLanguageLoader};
use std::{borrow::Cow, cell::Cell, collections::HashMap, sync::LazyLock};
use unic_langid::LanguageIdentifier;

const EN: &str = include_str!("../locales/en/main.ftl");
const RU: &str = include_str!("../locales/ru/main.ftl");
thread_local! { static RUSSIAN: Cell<bool> = const { Cell::new(false) }; }
pub fn set_language(language: &str) {
    RUSSIAN.set(language == "ru");
}
struct Assets;
impl I18nAssets for Assets {
    fn get_files(&self, path: &str) -> Vec<Cow<'_, [u8]>> {
        match path {
            "en/main.ftl" => vec![Cow::Borrowed(EN.as_bytes())],
            "ru/main.ftl" => vec![Cow::Borrowed(RU.as_bytes())],
            _ => vec![],
        }
    }
    fn filenames_iter(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(
            ["en/main.ftl", "ru/main.ftl"]
                .into_iter()
                .map(str::to_owned),
        )
    }
}
struct Catalog {
    loader: FluentLanguageLoader,
    plain: HashMap<String, String>,
}
static CATALOGS: LazyLock<[Catalog; 2]> = LazyLock::new(|| {
    ["en", "ru"].map(|language| {
        let locale: LanguageIdentifier = language.parse().expect("bundled language identifier");
        let loader = FluentLanguageLoader::new("main", "en".parse().expect("English identifier"));
        loader
            .load_languages(&Assets, &[locale])
            .expect("bundled Fluent catalog");
        loader.set_use_isolating(false);
        let plain = EN
            .lines()
            .filter_map(|line| {
                let (id, value) = line.split_once(" = ")?;
                (!value.contains("$arg")).then(|| (id.to_owned(), loader.get(id)))
            })
            .collect();
        Catalog { loader, plain }
    })
});
pub fn t(id: &str) -> &'static str {
    CATALOGS[usize::from(RUSSIAN.get())]
        .plain
        .get(id)
        .map_or("Missing translation", String::as_str)
}
pub fn f(id: &str, values: &[(&str, String)]) -> String {
    let mut args = FluentArgs::new();
    for (name, value) in values {
        args.set(*name, value.as_str());
    }
    CATALOGS[usize::from(RUSSIAN.get())]
        .loader
        .get_args_fluent(id, Some(&args))
}
pub fn label(source: &str) -> &str {
    match source {
        "Processes" => t("processes"),
        "Custom" => t("profile-own"),
        "Главная" => t("menu-home"),
        "Настройки" => t("menu-settings"),
        "Видео" => t("menu-video"),
        "Звук" => t("menu-audio"),
        "Кодирование" => t("menu-encoding"),
        "Буфер" => t("menu-buffer"),
        "Внешний вид" => t("menu-appearance"),
        "Клиент" => t("menu-client"),
        "Стиль уведомлений" => t("menu-notice-style"),
        "Уведомления" => t("menu-notifications"),
        "Горячие клавиши" => t("menu-hotkeys"),
        "Клавиши" => t("menu-keys"),
        "Облако" => t("menu-cloud"),
        "Профили" => t("menu-profiles"),
        "Хранилище" => t("menu-storage"),
        "Галерея" => t("menu-gallery"),
        "Громкость приложений" => t("menu-apps"),
        "Назад" => t("menu-back"),
        "Запись" => t("menu-record"),
        "Начать запись" => t("menu-start"),
        "Остановить запись" => t("menu-stop"),
        "Мгновенный повтор" => t("menu-replay"),
        "Язык / Language" => t("language"),
        "Загрузить логотип…" => t("logo-load"),
        "Цветной" => t("logo-color"),
        "Монохромный" => t("logo-mono"),
        "Стандартный" => t("logo-standard"),
        "вкл." => t("on"),
        "выкл." => t("off"),
        "Включить" => t("enable"),
        "Выключить" => t("disable"),
        "NVENC (прямой)" => t("nvenc-direct"),
        "  [!] Высокое потребление ОЗУ" => t("ram-warning"),
        "системный WAV" => t("system-wav"),
        "Игры" => t("profile-games"),
        "Учёба" => t("profile-study"),
        "Свой" => t("profile-own"),
        "Игры · 1080p · 144 FPS · NVENC" => t("profile-game-preset"),
        "Учёба · 720p · 30 FPS · CPU" => t("profile-study-preset"),
        "Свой профиль" => t("profile-custom"),
        "Создать новый профиль" => t("profile-create"),
        "Выбрать сохранённый профиль" => t("profile-load"),
        "HEX-код #RRGGBB" => t("hint-hex"),
        "Угол градиента: 0–360 градусов" => t("hint-angle"),
        "От 0.0 до 2.0 с шагом 0.1" => t("hint-volume"),
        "Клавиша или сочетание, например F10 или Ctrl+Shift+F9" => {
            t("hint-hotkey")
        }
        "Высота в пикселях" => t("hint-height"),
        "Кадров в секунду" => t("hint-fps"),
        "Мбит/с" => t("hint-mbps"),
        "Введите HEX-код в формате #RRGGBB, например #FF5555" => {
            t("hint-hex-example")
        }
        "Длительность повтора в секундах (1–60)" => t("hint-replay"),
        "Введите имя нового профиля (до 64 символов)" => {
            t("hint-profile")
        }
        "Введите URL API" => t("hint-url"),
        "Введите название поля файла" => t("hint-field"),
        "Секунд перед началом записи: 0–60 (0 — без отсчёта)" => {
            t("hint-countdown")
        }
        "Дней до удаления; 0 отключает" => t("hint-days"),
        "Лимит в ГБ; 0 отключает" => t("hint-limit"),
        "Введите значение" => t("hint-value"),
        "Нужен HEX-код #RRGGBB" => t("error-hex"),
        "Угол должен быть от 0 до 360" => t("error-angle"),
        "Неверный номер" => t("error-number"),
        "Нет такого устройства" => t("error-device"),
        "Нужное значение больше или равно нулю" => {
            t("error-positive")
        }
        "Нужен HEX-код в формате #RRGGBB" => t("error-hex-format"),
        "Выберите предложенное значение" => t("error-choice"),
        "Путь не представим в UTF-8" => t("error-path-utf8"),
        "Папка недоступна" => t("error-folder"),
        "Неизвестный сигнал" => t("error-sound"),
        "Одна основная клавиша, отдельно или с Ctrl / Alt / Shift" => {
            t("error-one-key")
        }
        "Настройки сохранены" => t("saved-settings"),
        "Нет сохранённых файлов" => t("error-no-files"),
        "Путь скопирован" => t("path-copied"),
        "Буфер повтора недоступен" => t("error-buffer"),
        "Сохранение повтора…" => t("saving-replay"),
        "Запись отменена" => t("record-cancelled"),
        "Сбой обновления списка" => t("error-list"),
        "Нет активных аудиосессий" => t("no-sessions"),
        "Пока нет записей" => t("no-recordings"),
        "Настройка" => t("setting"),
        "Enter — сохранить · Esc — отмена" => t("input-help"),
        "Нажмите одну клавишу или сочетание с Ctrl / Alt / Shift" => {
            t("hold-hint")
        }
        "Numpad: включите Num Lock. Esc — отмена" => t("hold-numlock"),
        "Свободно: —" => t("free-unknown"),
        "Тема сохранена" => t("theme-saved"),
        "Режим логотипа сохранён" => t("logo-saved"),
        "Выбран прямой NVENC. Доступность проверяется при запуске захвата" => {
            t("nvenc-selected")
        }
        "Клавиша отпущена слишком рано" => t("key-released"),
        "Хоткей сохранён" => t("hotkey-saved"),
        "Файл удалён" => t("file-deleted"),
        "Удаление отменено" => t("delete-cancelled"),
        "Удалить файл? (Y/N)" => t("delete-confirm"),
        "Нет сохранённых профилей. Создайте новый профиль" => {
            t("no-profiles")
        }
        "Используются текущие настройки" => t("profile-using"),
        "Профиль сохранён" => t("profile-saved"),
        "Цвет сохранён" => t("color-saved"),
        "← → вкладки" => t("gallery-help"),
        "← → громкость записи · шаг 5%" => t("volume-help"),
        "Папка записей" => t("dialog-folder"),
        "Выберите звук" => t("dialog-sound"),
        "Выберите логотип" => t("dialog-logo"),
        "Сохранение записи…" => t("saving-recording"),
        "Подготовка записи…" => t("preparing-recording"),
        "[ ARCHIVE EMPTY / Пока нет записей ]" => t("archive-empty"),
        "[..] Назад" => t("archive-parent"),
        "[Открыть]" => t("open"),
        "Сбор данных процессов Rewindly…" => t("collecting-metrics"),
        " [← Главная]" => t("home-button"),
        "[ Видео ]" => t("video-tab"),
        "[ Повторы ]" => t("replay-tab"),
        "[Q] В трей" => t("tray-button"),
        "[S] Настройки" => t("settings-button"),
        "Имя файла" => t("file-name"),
        "Размер" => t("file-size"),
        "Время" => t("file-time"),
        "Действие" => t("file-action"),
        " Hardware · Rewindly · 1s " => t("hardware-title"),
        "Private" => t("private-memory"),
        "Процессы" => t("processes"),
        "Запись началась" => t("record-started"),
        "Запись сохранена" => t("record-saved"),
        "Повтор сохранён" => t("replay-saved"),
        "Буфер пока пуст" => t("buffer-empty"),
        "Предыдущий повтор ещё сохраняется" => t("replay-busy"),
        _ => source,
    }
}
pub fn status(source: &str) -> String {
    if let Some(rest) = source.strip_prefix("Буфер активен · ") {
        let (seconds, resolution) = rest.split_once(" с · ").unwrap_or((rest, ""));
        return f(
            "buffer-active",
            &[("arg0", seconds.into()), ("arg1", resolution.into())],
        );
    }
    for (prefix, id) in [
        ("Ошибка повтора: ", "replay-error"),
        ("Ошибка сохранения повтора: ", "replay-save-error"),
    ] {
        if let Some(error) = source.strip_prefix(prefix) {
            return f(id, &[("arg0", error.into())]);
        }
    }
    if source == "[REC] Запись пошла... Нажмите Enter для остановки."
    {
        return t("record-running").into();
    }
    label(source).into()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogs_parse_and_have_matching_keys() {
        let keys = |text: &str| {
            text.lines()
                .filter_map(|line| line.split_once(" = ").map(|(key, _)| key.to_owned()))
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(keys(EN), keys(RU));
        for source in [EN, RU] {
            assert!(fluent_bundle::FluentResource::try_new(source.to_owned()).is_ok());
        }
        for catalog in CATALOGS.iter() {
            for id in keys(EN) {
                assert!(catalog.loader.has(&id));
                let mut args = FluentArgs::new();
                for name in ["arg0", "arg1", "arg2", "arg3"] {
                    args.set(name, "example");
                }
                let text = catalog.loader.get_args_fluent(&id, Some(&args));
                assert!(
                    !text.contains("{ $") && !text.contains("{$"),
                    "Unresolved {id}: {text}"
                );
            }
            assert!(
                catalog
                    .plain
                    .values()
                    .all(|text| !text.is_empty() && !text.contains("{ $"))
            );
        }
    }
    #[test]
    fn language_switch_and_arguments_work_without_files() {
        set_language("en");
        assert_eq!(t("menu-settings"), "Settings");
        assert_eq!(f("free-space", &[("arg0", "25.3".into())]), "Free: 25.3 GB");
        set_language("ru");
        assert_eq!(t("menu-settings"), "Настройки");
        assert_eq!(
            f("free-space", &[("arg0", "25.3".into())]),
            "Свободно: 25.3 ГБ"
        );
        set_language("unknown");
        assert_eq!(t("menu-settings"), "Settings");
    }
}
