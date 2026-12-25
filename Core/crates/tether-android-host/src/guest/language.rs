//! The language and region of the device. Android lets nothing but root change them, so they can
//! only be read.

use std::time::Duration;

use tether_core::device::DeviceSession;
use tether_core::locale::{DeviceLocale, parse_language, parse_locale};
use tether_core::model::{DeviceError, DeviceResult};

use crate::session::AndroidSession;

/// Reads a device's own spelling: `fr-FR`, `fr_FR`, `fr`, `zh-Hans-CN`. Anything that is not a locale
/// gives `None`.
fn parse_reported(text: &str) -> Option<DeviceLocale> {
    let text = text.trim();
    parse_locale(text).ok().or_else(|| {
        parse_language(text)
            .ok()
            .map(|language| DeviceLocale::new(language, None))
    })
}

/// The language and region in the first line of `am get-config`
/// (`config: mcc310-mnc260-en-rUS-…`). A language with a script is written `b+sr+Latn+RS`.
pub fn in_config(output: &str) -> Option<DeviceLocale> {
    let line = output
        .lines()
        .find_map(|line| line.strip_prefix("config:"))?;
    let tokens: Vec<&str> = line.trim().split('-').collect();
    if let Some(tagged) = tokens.iter().find_map(|token| token.strip_prefix("b+")) {
        return parse_reported(&tagged.replace('+', "-"));
    }
    let at = tokens.iter().position(|token| is_language(token))?;
    let region = tokens
        .get(at + 1)
        .and_then(|token| token.strip_prefix('r'))
        .filter(|region| region.len() == 2 && region.bytes().all(|c| c.is_ascii_uppercase()));
    Some(DeviceLocale::new(tokens[at], region.map(str::to_owned)))
}

/// Two or three lower-case letters, and not one of the other qualifiers that look like that.
fn is_language(token: &str) -> bool {
    matches!(token.len(), 2 | 3)
        && token.bytes().all(|c| c.is_ascii_lowercase())
        && !matches!(token, "tv" | "car" | "any" | "ldr")
}

impl AndroidSession {
    pub(crate) async fn device_locale(&self) -> DeviceResult<DeviceLocale> {
        let limit = Duration::from_secs(15);
        let config = self.shell("am get-config", limit).await?.output();
        if let Some(locale) = in_config(&config) {
            return Ok(locale);
        }
        let properties = self
            .shell(
                "getprop persist.sys.locale; getprop ro.product.locale",
                limit,
            )
            .await?
            .output();
        properties.lines().find_map(parse_reported).ok_or_else(|| {
            DeviceError::OperationFailed(format!(
                "{} does not say which language it uses.",
                self.device().name
            ))
        })
    }

    pub(crate) fn language_is_fixed(&self) -> DeviceError {
        DeviceError::OperationFailed(format!(
            "Android does not let adb change the system language without root, so the language of \
             {} cannot be changed from here; Settings › System › Languages changes it by hand.",
            self.device().name
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_adb::Reply;
    use crate::session::tests::session_with;

    #[test]
    fn reads_the_language_out_of_the_configuration() {
        let read = |config: &str| in_config(config).map(|locale| locale.language_tag());
        assert_eq!(
            read("config: mcc310-mnc260-en-rUS-ldltr-sw360dp-w360dp\nrecentConfigs:").as_deref(),
            Some("en-US")
        );
        assert_eq!(read("config: vi-ldltr-sw411dp").as_deref(), Some("vi"));
        assert_eq!(
            read("config: mcc310-b+sr+Latn+RS-ldltr").as_deref(),
            Some("sr-Latn-RS")
        );
        assert_eq!(read("config: mcc310-ldltr-car"), None);
        assert_eq!(read("Exception occurred"), None);
    }

    #[test]
    fn a_devices_own_spelling_is_read() {
        let read = |text| parse_reported(text).map(|locale| locale.language_tag());
        assert_eq!(read(" en-VN\r").as_deref(), Some("en-VN"));
        assert_eq!(read("fr_FR").as_deref(), Some("fr-FR"));
        assert_eq!(read("fr").as_deref(), Some("fr"));
        assert_eq!(read("???"), None);
    }

    #[tokio::test]
    async fn reads_the_language_and_says_why_it_cannot_change_it() {
        let (session, _adb) = session_with(
            |command| match command {
                "am get-config" => Reply::ok("config: mcc310\n"),
                _ => Reply::ok("\nen-US\n"),
            },
            None,
            None,
        )
        .await;
        let locale = session.locale().await.unwrap();
        assert_eq!(locale, DeviceLocale::new("en", Some("US".into())));
        let error = session.set_locale(&locale).await.unwrap_err().to_string();
        assert!(error.contains("without root"), "{error}");
    }
}
