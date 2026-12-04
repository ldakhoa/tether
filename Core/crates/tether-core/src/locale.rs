//! A device's language and region, for `set_device_language` and `get_device_settings`.
//!
//! Mirrors `TetherCore`'s `DeviceLocale.swift`. The language is a language code with an optional
//! script (`fr`, `pt`, `zh-Hans`), the region a country code (`FR`, `BR`, `419`). A locale such as
//! `fr_FR` or `pt-BR` names both. This side checks the shape, so a typo is one sentence before the
//! device is asked; whether the device has the language is up to the device.

/// What a device is set to now, or is asked to be set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLocale {
    /// `fr`, `pt`, `zh-Hans`.
    pub language: String,
    /// `FR`, `BR`; `None` when the device has no region of its own.
    pub region: Option<String>,
}

impl DeviceLocale {
    pub fn new(language: impl Into<String>, region: Option<String>) -> Self {
        Self {
            language: language.into(),
            region,
        }
    }

    /// `fr-FR`, or `fr` without a region: how a device lists a language.
    pub fn language_tag(&self) -> String {
        match &self.region {
            Some(region) => format!("{}-{region}", self.language),
            None => self.language.clone(),
        }
    }

    /// `fr_FR`, or `fr` without a region: how a device names a locale.
    pub fn identifier(&self) -> String {
        match &self.region {
            Some(region) => format!("{}_{region}", self.language),
            None => self.language.clone(),
        }
    }

    /// `French (fr)`.
    pub fn language_text(&self) -> String {
        named(&self.language, language_name(&self.language))
    }

    /// `France (FR)`, or `none` when there is no region.
    pub fn region_text(&self) -> String {
        match &self.region {
            Some(region) => named(region, region_name(region)),
            None => "none".into(),
        }
    }
}

fn named(code: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{name} ({code})"),
        None => code.to_owned(),
    }
}

/// What the device reports about the change it made, so the result can say what to expect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocaleChange {
    /// What the device restarted to show the change ("the home screen").
    pub restarted: Vec<String>,
    /// Whether an app that is already running follows the change by itself (Android does; on a
    /// simulator it keeps its old language until it is launched again).
    pub running_apps_follow: bool,
}

/// What an agent asked to change: either part may be left out, and a part left out stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleRequest {
    pub language: Option<String>,
    pub region: Option<String>,
}

impl LocaleRequest {
    /// `current` with the asked-for parts replaced.
    pub fn applied_to(&self, current: Option<&DeviceLocale>) -> DeviceLocale {
        let language = self
            .language
            .clone()
            .or_else(|| current.map(|c| c.language.clone()))
            .unwrap_or_else(|| "en".into());
        let region = self
            .region
            .clone()
            .or_else(|| current.and_then(|c| c.region.clone()));
        DeviceLocale { language, region }
    }
}

/// A language code as the device spells it: lower-case language, then an optional script in title
/// case (`zh-Hans`). `fr`, `FR` and `fr_` give `fr`; a region in it is refused, because a region
/// has its own argument (or `locale`).
pub fn parse_language(text: &str) -> Result<String, String> {
    let wrong = || {
        format!(
            "\"{}\" is not a language code. Use a code such as \"fr\", \"pt\" or \"zh-Hans\"; the region goes in \"region\" or in \"locale\" (\"fr_FR\").",
            text.trim()
        )
    };
    let text = text.trim().replace('_', "-");
    let mut parts = text.split('-');
    let language = parts.next().unwrap_or("");
    if !(2..=3).contains(&language.len()) || !language.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(wrong());
    }
    let mut result = language.to_ascii_lowercase();
    if let Some(script) = parts.next() {
        if script.len() == 4 && script.chars().all(|c| c.is_ascii_alphabetic()) {
            let (first, rest) = script.split_at(1);
            result.push('-');
            result.push_str(&first.to_ascii_uppercase());
            result.push_str(&rest.to_ascii_lowercase());
        } else {
            return Err(wrong());
        }
    }
    if parts.next().is_some() {
        return Err(wrong());
    }
    Ok(result)
}

/// A region code: two letters (`FR`) or three digits (`419`), upper-cased.
pub fn parse_region(text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    let letters = trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic());
    let digits = trimmed.len() == 3 && trimmed.chars().all(|c| c.is_ascii_digit());
    if letters || digits {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(format!(
            "\"{trimmed}\" is not a region code. Use a two-letter country code such as \"FR\" or \"BR\"."
        ))
    }
}

/// A locale identifier such as `fr_FR`, `pt-BR` or `zh-Hans_CN`: the language, then a region.
pub fn parse_locale(text: &str) -> Result<DeviceLocale, String> {
    let wrong = || {
        format!(
            "\"{}\" is not a locale. Use a language and a region such as \"fr_FR\" or \"pt-BR\".",
            text.trim()
        )
    };
    let normalized = text.trim().replace('_', "-");
    let parts: Vec<&str> = normalized.split('-').collect();
    let (language, region) = match parts.as_slice() {
        [language, region] => (*language, *region),
        [language, script, region] => {
            let language = parse_language(&format!("{language}-{script}")).map_err(|_| wrong())?;
            let region = parse_region(region).map_err(|_| wrong())?;
            return Ok(DeviceLocale::new(language, Some(region)));
        }
        _ => return Err(wrong()),
    };
    let language = parse_language(language).map_err(|_| wrong())?;
    let region = parse_region(region).map_err(|_| wrong())?;
    Ok(DeviceLocale::new(language, Some(region)))
}

/// Parses a device's own spelling: `fr-FR`, `fr_FR`, `fr`, `zh-Hans-CN`. Anything that is not a
/// locale gives `None`, so a device that reports something odd is shown as it reported it.
pub fn parse_reported(text: &str) -> Option<DeviceLocale> {
    let text = text.trim();
    parse_locale(text).ok().or_else(|| {
        parse_language(text)
            .ok()
            .map(|l| DeviceLocale::new(l, None))
    })
}

/// The English name of a language the tools see often; `None` for the rest, which are shown by
/// their code alone.
pub fn language_name(code: &str) -> Option<&'static str> {
    let base = code.split('-').next().unwrap_or(code);
    Some(match (code, base) {
        ("zh-Hans", _) => "Chinese, Simplified",
        ("zh-Hant", _) => "Chinese, Traditional",
        (_, "ar") => "Arabic",
        (_, "cs") => "Czech",
        (_, "da") => "Danish",
        (_, "de") => "German",
        (_, "el") => "Greek",
        (_, "en") => "English",
        (_, "es") => "Spanish",
        (_, "fi") => "Finnish",
        (_, "fr") => "French",
        (_, "he") => "Hebrew",
        (_, "hi") => "Hindi",
        (_, "hu") => "Hungarian",
        (_, "id") => "Indonesian",
        (_, "it") => "Italian",
        (_, "ja") => "Japanese",
        (_, "ko") => "Korean",
        (_, "nb") => "Norwegian Bokmål",
        (_, "nl") => "Dutch",
        (_, "pl") => "Polish",
        (_, "pt") => "Portuguese",
        (_, "ro") => "Romanian",
        (_, "ru") => "Russian",
        (_, "sv") => "Swedish",
        (_, "th") => "Thai",
        (_, "tr") => "Turkish",
        (_, "uk") => "Ukrainian",
        (_, "vi") => "Vietnamese",
        (_, "zh") => "Chinese",
        _ => return None,
    })
}

/// The English name of a region the tools see often.
pub fn region_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "AE" => "United Arab Emirates",
        "AR" => "Argentina",
        "AT" => "Austria",
        "AU" => "Australia",
        "BE" => "Belgium",
        "BR" => "Brazil",
        "CA" => "Canada",
        "CH" => "Switzerland",
        "CL" => "Chile",
        "CN" => "China",
        "CO" => "Colombia",
        "CZ" => "Czechia",
        "DE" => "Germany",
        "DK" => "Denmark",
        "EG" => "Egypt",
        "ES" => "Spain",
        "FI" => "Finland",
        "FR" => "France",
        "GB" => "United Kingdom",
        "GR" => "Greece",
        "HK" => "Hong Kong",
        "HU" => "Hungary",
        "ID" => "Indonesia",
        "IE" => "Ireland",
        "IL" => "Israel",
        "IN" => "India",
        "IT" => "Italy",
        "JP" => "Japan",
        "KR" => "South Korea",
        "MX" => "Mexico",
        "NL" => "Netherlands",
        "NO" => "Norway",
        "NZ" => "New Zealand",
        "PL" => "Poland",
        "PT" => "Portugal",
        "RO" => "Romania",
        "RU" => "Russia",
        "SA" => "Saudi Arabia",
        "SE" => "Sweden",
        "SG" => "Singapore",
        "TH" => "Thailand",
        "TR" => "Türkiye",
        "TW" => "Taiwan",
        "UA" => "Ukraine",
        "US" => "United States",
        "VN" => "Vietnam",
        "ZA" => "South Africa",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_normalized() {
        assert_eq!(parse_language("FR").as_deref(), Ok("fr"));
        assert!(
            parse_language(" pt_br ")
                .unwrap_err()
                .contains("not a language")
        );
        assert_eq!(parse_language("zh-hans").as_deref(), Ok("zh-Hans"));
        assert!(parse_language("french").is_err());
        assert!(parse_language("f").is_err());
        assert!(parse_language("fr-FR").is_err());
        assert!(parse_language("").is_err());
    }

    #[test]
    fn regions_are_normalized() {
        assert_eq!(parse_region("fr").as_deref(), Ok("FR"));
        assert_eq!(parse_region("419").as_deref(), Ok("419"));
        assert!(parse_region("France").is_err());
        assert!(parse_region("F1").is_err());
    }

    #[test]
    fn locales_name_both_parts() {
        let locale = parse_locale("fr_FR").unwrap();
        assert_eq!(locale, DeviceLocale::new("fr", Some("FR".into())));
        assert_eq!(locale.language_tag(), "fr-FR");
        assert_eq!(locale.identifier(), "fr_FR");
        assert_eq!(parse_locale("pt-br").unwrap().identifier(), "pt_BR");
        assert_eq!(
            parse_locale("zh-Hans_CN").unwrap().language_tag(),
            "zh-Hans-CN"
        );
        assert!(parse_locale("fr").is_err());
        assert!(parse_locale("fr_FR_x").is_err());
        assert!(parse_locale("fr_France").is_err());
    }

    #[test]
    fn a_devices_own_spelling_is_read() {
        assert_eq!(
            parse_reported("en-VN"),
            Some(DeviceLocale::new("en", Some("VN".into())))
        );
        assert_eq!(parse_reported("fr"), Some(DeviceLocale::new("fr", None)));
        assert_eq!(parse_reported("???"), None);
    }

    #[test]
    fn a_request_changes_only_what_it_names() {
        let current = DeviceLocale::new("en", Some("VN".into()));
        let language_only = LocaleRequest {
            language: Some("fr".into()),
            region: None,
        };
        assert_eq!(
            language_only.applied_to(Some(&current)).identifier(),
            "fr_VN"
        );
        let region_only = LocaleRequest {
            language: None,
            region: Some("FR".into()),
        };
        assert_eq!(region_only.applied_to(Some(&current)).identifier(), "en_FR");
        assert_eq!(region_only.applied_to(None).identifier(), "en_FR");
    }

    #[test]
    fn names_read_for_people() {
        let locale = parse_locale("fr_FR").unwrap();
        assert_eq!(locale.language_text(), "French (fr)");
        assert_eq!(locale.region_text(), "France (FR)");
        assert_eq!(DeviceLocale::new("xx", None).language_text(), "xx");
        assert_eq!(DeviceLocale::new("xx", None).region_text(), "none");
        assert_eq!(language_name("zh-Hant"), Some("Chinese, Traditional"));
    }
}
