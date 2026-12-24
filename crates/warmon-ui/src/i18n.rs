//! Compile-time-verified Fluent i18n runtime (`ADR-0006`).

use std::collections::HashMap;

include!(concat!(env!("OUT_DIR"), "/i18n_keys.rs"));

/// Runtime Fluent localization service supporting instant locale switching and per-key `en-US` fallback.
#[derive(Debug, Clone)]
pub struct I18n {
    active_locale: String,
    overrides: HashMap<String, String>,
}

impl gpui::Global for I18n {}

impl Default for I18n {
    fn default() -> Self {
        Self::new("en-US")
    }
}

impl I18n {
    pub fn new(locale: impl Into<String>) -> Self {
        Self {
            active_locale: locale.into(),
            overrides: HashMap::new(),
        }
    }

    pub fn active_locale(&self) -> &str {
        &self.active_locale
    }

    pub fn set_locale(
        &mut self,
        locale: impl Into<String>,
        bundle_overrides: HashMap<String, String>,
    ) {
        self.active_locale = locale.into();
        self.overrides = bundle_overrides;
    }

    /// Resolve a parameterless Fluent message, falling back cleanly to `en-US`.
    pub fn t(&self, key: MsgKey) -> &str {
        self.overrides
            .get(key.as_str())
            .map_or_else(|| key.default_en_us(), String::as_str)
    }

    /// Resolve a parameterized Fluent message (`{ $var }`), substituting all named parameters.
    pub fn tf(&self, key: MsgKey, args: &[(&str, &str)]) -> String {
        let mut template = self.t(key).to_owned();
        for (name, val) in args {
            let needle_spaced = format!("{{ ${name} }}");
            let needle_tight = format!("{{${name}}}");
            template = template.replace(&needle_spaced, val);
            template = template.replace(&needle_tight, val);
        }
        template
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_time_ftl_keys_and_fallback_work() {
        const {
            assert!(TOTAL_FTL_KEYS >= 60);
        }
        let mut i18n = I18n::default();
        assert_eq!(i18n.t(MsgKey::AppName), "WarMon");
        assert_eq!(
            i18n.tf(MsgKey::InventorySafeCount, &[("count", "4")]),
            "Safe (4)"
        );
        assert_eq!(MsgKey::InventorySafeCount.expected_params(), &["count"]);

        // Non-English locale overrides specific keys while falling back to en-US for others.
        let mut fr = HashMap::new();
        fr.insert("nav-world".to_owned(), "Monde".to_owned());
        i18n.set_locale("fr-FR", fr);
        assert_eq!(i18n.t(MsgKey::NavWorld), "Monde");
        assert_eq!(i18n.t(MsgKey::AppName), "WarMon");
    }
}
