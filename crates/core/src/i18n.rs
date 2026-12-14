use std::collections::HashMap;

const EN_JSON: &str = include_str!("../../../locales/en.json");
const TR_JSON: &str = include_str!("../../../locales/tr.json");

#[derive(Debug, Clone)]
pub struct LanguageInfo {
    pub code: String,
    pub display_name: String,
}

/// Lightweight JSON-backed localization engine with fallback to English and key name.
#[derive(Debug, Clone)]
pub struct I18n {
    active_is_tr: bool,
    en: HashMap<String, String>,
    tr: HashMap<String, String>,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new("en")
    }
}

impl I18n {
    pub fn new(initial_lang: &str) -> Self {
        let en = serde_json::from_str::<HashMap<String, String>>(EN_JSON).unwrap_or_default();
        let tr = serde_json::from_str::<HashMap<String, String>>(TR_JSON).unwrap_or_default();

        let mut instance = Self {
            active_is_tr: false,
            en,
            tr,
        };
        instance.set_language(initial_lang);
        instance
    }

    pub fn active_language(&self) -> &str {
        if self.active_is_tr && !self.tr.is_empty() {
            "tr"
        } else {
            "en"
        }
    }

    pub fn set_language(&mut self, code: &str) {
        self.active_is_tr = code.trim().eq_ignore_ascii_case("tr") && !self.tr.is_empty();
    }

    pub fn available_languages(&self) -> Vec<LanguageInfo> {
        let mut langs = Vec::with_capacity(2);
        if !self.en.is_empty() {
            langs.push(LanguageInfo {
                code: "en".to_string(),
                display_name: "English".to_string(),
            });
        }
        if !self.tr.is_empty() {
            langs.push(LanguageInfo {
                code: "tr".to_string(),
                display_name: "Türkçe".to_string(),
            });
        }
        langs
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        if self.active_is_tr {
            if let Some(val) = self.tr.get(key) {
                return val.as_str();
            }
        }
        if let Some(val) = self.en.get(key) {
            return val.as_str();
        }
        key
    }

    pub fn t_fmt(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let tmpl = self.t(key);
        if vars.is_empty() || !tmpl.contains('{') {
            return tmpl.to_string();
        }
        let mut out = String::with_capacity(tmpl.len() + vars.len() * 8);
        let mut rest = tmpl;
        while let Some(open_idx) = rest.find('{') {
            out.push_str(&rest[..open_idx]);
            let after_open = &rest[open_idx + 1..];
            if let Some(close_rel) = after_open.find('}') {
                let token = &after_open[..close_rel];
                if let Some(&(_, value)) = vars.iter().find(|&&(name, _)| name == token) {
                    out.push_str(value);
                } else {
                    out.push('{');
                    out.push_str(token);
                    out.push('}');
                }
                rest = &after_open[close_rel + 1..];
            } else {
                out.push('{');
                rest = after_open;
                break;
            }
        }
        out.push_str(rest);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn en_and_tr_locales_have_exact_key_parity_and_placeholders() {
        let en: HashMap<String, String> = serde_json::from_str(EN_JSON).expect("valid en.json");
        let tr: HashMap<String, String> = serde_json::from_str(TR_JSON).expect("valid tr.json");

        let en_keys: BTreeSet<&String> = en.keys().collect();
        let tr_keys: BTreeSet<&String> = tr.keys().collect();

        let missing_in_tr: Vec<_> = en_keys.difference(&tr_keys).collect();
        let extra_in_tr: Vec<_> = tr_keys.difference(&en_keys).collect();

        assert!(
            missing_in_tr.is_empty(),
            "Missing keys in tr.json: {missing_in_tr:?}"
        );
        assert!(
            extra_in_tr.is_empty(),
            "Extra keys in tr.json: {extra_in_tr:?}"
        );

        let extract_placeholders = |s: &str| -> BTreeSet<String> {
            let mut out = BTreeSet::new();
            let mut rest = s;
            while let Some(start) = rest.find('{') {
                let after = &rest[start + 1..];
                if let Some(end) = after.find('}') {
                    out.insert(after[..end].to_string());
                    rest = &after[end + 1..];
                } else {
                    break;
                }
            }
            out
        };

        for (key, en_val) in &en {
            let tr_val = &tr[key];
            assert_eq!(
                extract_placeholders(en_val),
                extract_placeholders(tr_val),
                "Placeholder mismatch for key `{key}`: en={en_val:?}, tr={tr_val:?}"
            );
        }
    }

    #[test]
    fn translation_and_fallback_work() {
        let mut i18n = I18n::new("tr");
        assert_eq!(i18n.t("app.title"), "Omvix Hub");
        assert_eq!(i18n.t("nav.battery"), "Batarya Bakımı");
        assert_eq!(
            i18n.t_fmt("fan.rpm", &[("rpm", "2400")]),
            "2400 RPM".to_string()
        );
        assert_eq!(i18n.t("non.existent.key"), "non.existent.key");

        i18n.set_language("fr");
        assert_eq!(i18n.active_language(), "en");
    }
}
