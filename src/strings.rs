//! Every sentence the app shows, by key, per language.
//!
//! Slint asks for a string with `Strings.t("key")` (see `ui/main.slint`) and
//! Rust code calls [`tr`] or [`tf`], so a new language is one more table here:
//! add it to [`table`] and nothing else changes. A key missing from a table
//! falls back to English, and a key missing from English shows as itself.
//! Strings of the shared Material components (`koon-m3`) come from
//! `koon-i18n` and are not repeated here.

use koon_i18n::Lang;

type Table = &'static [(&'static str, &'static str)];

const EN: Table = &[
    ("app.title", "Kōon Notes"),
    ("untitled", "Untitled"),
    ("search.placeholder", "Search notes"),
    ("search.label", "Search notes"),
    ("note.new", "New note"),
    ("title.placeholder", "Title"),
    ("title.label", "Note title"),
    ("body.placeholder", "Start writing…"),
    ("body.label", "Note text"),
    ("list.empty", "No notes yet"),
    ("list.empty_hint", "Press Ctrl+N or the + button to write your first note."),
    ("list.no_results", "No matching notes"),
    ("list.no_results_hint", "Try other words, or press Esc to clear the search."),
    ("list.count", "Notes: {n}"),
    ("pane.empty", "Select a note or create a new one"),
    ("pane.empty_hint", "Ctrl+N new note · Ctrl+F search"),
    ("action.pin", "Pin note"),
    ("action.unpin", "Unpin note"),
    ("action.export", "Export or copy"),
    ("action.delete", "Delete note"),
    ("menu.copy_md", "Copy as Markdown"),
    ("menu.copy_text", "Copy as plain text"),
    ("menu.export_md", "Export as .md"),
    ("menu.export_txt", "Export as .txt"),
    ("status.saved", "Saved"),
    ("status.saving", "Saving…"),
    ("status.failed", "Save failed"),
    ("status.counts", "Words: {w} · Characters: {c}"),
    ("theme.open", "Appearance"),
    ("theme.title", "Appearance"),
    ("theme.mode", "Theme"),
    ("theme.system", "System"),
    ("theme.light", "Light"),
    ("theme.dark", "Dark"),
    ("theme.accent", "Accent color"),
    ("accent.system", "System (wallpaper)"),
    ("accent.blue", "Blue"),
    ("accent.violet", "Violet"),
    ("accent.teal", "Teal"),
    ("accent.green", "Green"),
    ("accent.amber", "Amber"),
    ("accent.coral", "Coral"),
    ("accent.slate", "Slate"),
    ("toast.deleted", "Note moved to trash"),
    ("toast.undo", "Undo"),
    ("toast.restored", "Note restored"),
    ("toast.copied_md", "Copied as Markdown"),
    ("toast.copied_text", "Copied as plain text"),
    ("toast.exported", "Exported to {path}"),
    ("toast.export_failed", "Export failed: {error}"),
    ("toast.delete_failed", "Could not delete the note: {error}"),
    ("toast.restore_failed", "Could not restore the note: {error}"),
    ("toast.skipped", "Skipped {n} unreadable file(s) in the notes folder"),
    ("toast.settings_failed", "Could not save settings: {error}"),
    ("toast.settings_problem", "Settings ignored: {error}"),
];

const TR: Table = &[
    ("untitled", "Başlıksız"),
    ("search.placeholder", "Notlarda ara"),
    ("search.label", "Notlarda ara"),
    ("note.new", "Yeni not"),
    ("title.placeholder", "Başlık"),
    ("title.label", "Not başlığı"),
    ("body.placeholder", "Yazmaya başla…"),
    ("body.label", "Not metni"),
    ("list.empty", "Henüz not yok"),
    ("list.empty_hint", "İlk notunu yazmak için Ctrl+N'ye veya + düğmesine bas."),
    ("list.no_results", "Eşleşen not yok"),
    ("list.no_results_hint", "Başka sözcükler dene ya da aramayı temizlemek için Esc'ye bas."),
    ("list.count", "Not sayısı: {n}"),
    ("pane.empty", "Bir not seç ya da yeni bir not oluştur"),
    ("pane.empty_hint", "Ctrl+N yeni not · Ctrl+F ara"),
    ("action.pin", "Notu sabitle"),
    ("action.unpin", "Sabitlemeyi kaldır"),
    ("action.export", "Dışa aktar veya kopyala"),
    ("action.delete", "Notu sil"),
    ("menu.copy_md", "Markdown olarak kopyala"),
    ("menu.copy_text", "Düz metin olarak kopyala"),
    ("menu.export_md", ".md olarak dışa aktar"),
    ("menu.export_txt", ".txt olarak dışa aktar"),
    ("status.saved", "Kaydedildi"),
    ("status.saving", "Kaydediliyor…"),
    ("status.failed", "Kaydedilemedi"),
    ("status.counts", "Sözcük: {w} · Karakter: {c}"),
    ("theme.open", "Görünüm"),
    ("theme.title", "Görünüm"),
    ("theme.mode", "Tema"),
    ("theme.system", "Sistem"),
    ("theme.light", "Açık"),
    ("theme.dark", "Koyu"),
    ("theme.accent", "Vurgu rengi"),
    ("accent.system", "Sistem (duvar kâğıdı)"),
    ("accent.blue", "Mavi"),
    ("accent.violet", "Mor"),
    ("accent.teal", "Turkuaz"),
    ("accent.green", "Yeşil"),
    ("accent.amber", "Kehribar"),
    ("accent.coral", "Mercan"),
    ("accent.slate", "Arduvaz"),
    ("toast.deleted", "Not çöpe taşındı"),
    ("toast.undo", "Geri al"),
    ("toast.restored", "Not geri yüklendi"),
    ("toast.copied_md", "Markdown olarak kopyalandı"),
    ("toast.copied_text", "Düz metin olarak kopyalandı"),
    ("toast.exported", "Şuraya aktarıldı: {path}"),
    ("toast.export_failed", "Dışa aktarılamadı: {error}"),
    ("toast.delete_failed", "Not silinemedi: {error}"),
    ("toast.restore_failed", "Not geri yüklenemedi: {error}"),
    ("toast.skipped", "Not klasöründeki {n} okunamayan dosya atlandı"),
    ("toast.settings_failed", "Ayarlar kaydedilemedi: {error}"),
    ("toast.settings_problem", "Ayarlar yok sayıldı: {error}"),
];

fn table(lang: Lang) -> Table {
    match lang {
        Lang::Tr => TR,
        _ => EN,
    }
}

fn find(table: Table, key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// The text for `key` in `lang`.
pub fn tr(lang: Lang, key: &str) -> String {
    find(table(lang), key).or_else(|| find(EN, key)).unwrap_or(key).to_owned()
}

/// [`tr`] with `{name}` placeholders filled in.
pub fn tf(lang: Lang, key: &str, args: &[(&str, &str)]) -> String {
    args.iter().fold(tr(lang, key), |text, (name, value)| text.replace(&format!("{{{name}}}"), value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_english_and_then_to_the_key() {
        assert_eq!(tr(Lang::En, "status.saved"), "Saved");
        assert_eq!(tr(Lang::Tr, "status.saved"), "Kaydedildi");
        // Not translated into Turkish: English.
        assert_eq!(tr(Lang::Tr, "app.title"), "Kōon Notes");
        // Not translated at all.
        assert_eq!(tr(Lang::De, "status.saved"), "Saved");
        assert_eq!(tr(Lang::En, "no.such.key"), "no.such.key");
    }

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(tf(Lang::En, "status.counts", &[("w", "3"), ("c", "14")]), "Words: 3 · Characters: 14");
        assert_eq!(tf(Lang::Tr, "list.count", &[("n", "2")]), "Not sayısı: 2");
    }

    #[test]
    fn every_translation_has_an_english_original_and_the_same_placeholders() {
        fn placeholders(s: &str) -> Vec<&str> {
            let mut found: Vec<&str> = s.split('{').skip(1).filter_map(|p| p.split('}').next()).collect();
            found.sort_unstable();
            found
        }
        for (key, text) in TR {
            let english = find(EN, key).unwrap_or_else(|| panic!("{key} is missing in English"));
            assert_eq!(placeholders(text), placeholders(english), "{key}");
        }
    }

    #[test]
    fn both_languages_have_the_same_keys() {
        // `app.title` is a brand name and stays English-only.
        let missing: Vec<_> =
            EN.iter().map(|(k, _)| *k).filter(|k| *k != "app.title" && find(TR, k).is_none()).collect();
        assert!(missing.is_empty(), "not translated into Turkish: {missing:?}");
    }

    #[test]
    fn every_accent_has_a_name_in_both_languages() {
        for accent in crate::settings::Accent::ALL {
            for table in [EN, TR] {
                assert!(find(table, accent.key()).is_some(), "{}", accent.key());
            }
        }
    }

    #[test]
    fn keys_are_unique() {
        for table in [EN, TR] {
            let mut keys: Vec<_> = table.iter().map(|(k, _)| *k).collect();
            keys.sort_unstable();
            let len = keys.len();
            keys.dedup();
            assert_eq!(keys.len(), len);
        }
    }
}
