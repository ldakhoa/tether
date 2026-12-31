//! Filters that a client can carry from a listing to the grant of a particular device.
//! A revision pins the device, but a Mac's groups, tags and declarations can change while
//! that same device waits. Use the discovery matcher for both bookings and direct claims.

use super::{DeviceFilter, Map, Value};
use crate::device_traits::valid_model_key;

type Fields = Map<String, Value>;
const KEYS: [&str; 7] = [
    "tag",
    "pool",
    "form",
    "imageTag",
    "capabilities",
    "model",
    "baseline",
];
const INVALID: &str = "Check the device grant filters and the selected revision.";

impl DeviceFilter {
    /// The predicates a listing client needs to send with a pinned claim.
    pub fn pinned_fields(&self) -> Fields {
        let mut fields = self.grant_fields();
        // The revision already pins stable capabilities. A pool can narrow the lease
        // channel, and ABI reports can change as the Mac learns more about a device.
        if !self.capabilities.iter().any(|name| {
            super::LEASE_CAPABILITIES.contains(&name.as_str())
                || matches!(
                    name.as_str(),
                    super::SCREEN_H264 | super::ARM64_ONLY | super::X86_ONLY
                )
        }) {
            fields.remove("capabilities");
        }
        fields
    }

    /// A named booking can follow the same device across a reconnect. Its new
    /// revision still identifies that device, but the host handshake can change.
    pub fn named_booking_fields(&self) -> Fields {
        if self.capabilities.iter().any(|name| {
            super::HOST_CAPABILITIES
                .iter()
                .any(|&(_, capability)| capability == name)
        }) {
            self.grant_fields()
        } else {
            self.pinned_fields()
        }
    }

    /// All the grant fields as submitted, including explicit capability checks for admission.
    pub fn grant_fields(&self) -> Fields {
        let mut fields = Fields::new();
        if !self.capabilities.is_empty() {
            fields.insert("capabilities".into(), self.capabilities.join(",").into());
        }
        // A revision pins the model label. A measured key can disappear at the same revision.
        if let Some(key) = self.model.as_deref().filter(|key| valid_model_key(key)) {
            fields.insert("model".into(), key.into());
        }
        if !self.tags.is_empty() {
            fields.insert("tag".into(), self.tags.join(",").into());
        }
        for (key, value) in [
            ("pool", &self.pool),
            ("form", &self.form),
            ("imageTag", &self.image_tag),
            ("baseline", &self.baseline),
        ] {
            if let Some(value) = value {
                fields.insert(key.into(), value.as_str().into());
            }
        }
        fields
    }

    /// A grant may narrow a pin. Only a canonical model key can accompany it.
    /// Opaque model labels stay in the discovery request. A baseline name must have
    /// resolved to one version while the whole matching inventory was available.
    pub fn parse_grant(fields: &Fields) -> Result<Self, &'static str> {
        if !fields.keys().all(|key| KEYS.contains(&key.as_str())) {
            return Err(INVALID);
        }
        let mut filter = Self::parse(fields)?;
        if filter
            .model
            .as_deref()
            .is_some_and(|key| !valid_model_key(key))
            || filter
                .baseline
                .as_deref()
                .is_some_and(|id| crate::baseline::version(id).is_err())
        {
            return Err(INVALID);
        }
        filter.measured_model_only = filter.model.is_some();
        Ok(filter)
    }
}

fn pinned(query: &str) -> bool {
    // The caller still validates the complete revision, candidate list and wait budget.
    if query.split('&').any(|pair| {
        let key = pair.split('=').next().unwrap_or_default();
        key == "filters" || KEYS.contains(&key)
    }) {
        return false;
    }
    let mut parts = query.split('&');
    let first = parts.next().unwrap_or_default();
    first
        .strip_prefix("revision=")
        .is_some_and(|id| !id.is_empty())
        || first.starts_with("wait=")
            && parts.any(|pair| {
                pair.strip_prefix("candidate=")
                    .and_then(|pair| pair.split_once('.'))
                    .is_some_and(|(id, revision)| !id.is_empty() && !revision.is_empty())
            })
}

/// Append the optional suffix last. Older hubs reject extra query fields before upgrade,
/// so a request that carries a predicate cannot succeed as an unrestricted claim.
pub fn append_grant(path: &mut String, fields: &Fields) -> Result<(), &'static str> {
    if fields.is_empty() {
        return Ok(());
    }
    if !path.split_once('?').is_some_and(|(_, query)| pinned(query)) {
        return Err(
            "Filtered claims need a device revision. List devices again on an updated hub.",
        );
    }
    DeviceFilter::parse_grant(fields)?;
    // Values use letters, digits, dots, underscores and dashes, with commas between
    // list entries, a slash in a model key and @ before a baseline version.
    path.push_str("&filters=1");
    for key in KEYS {
        if let Some(value) = fields.get(key).and_then(Value::as_str) {
            path.push('&');
            path.push_str(key);
            path.push('=');
            path.push_str(value);
        }
    }
    Ok(())
}

/// Separate the suffix from a direct or queued claim. Leave the original query for the
/// route's own strict parser, including its checks on candidate count, identity and order.
pub fn split_grant(
    query: Option<&str>,
) -> Result<(Option<&str>, Option<DeviceFilter>), &'static str> {
    let Some((prefix, suffix)) = query.and_then(|text| text.split_once("&filters=")) else {
        if query.is_some_and(|text| text.starts_with("filters=")) {
            return Err(INVALID);
        }
        return Ok((query, None));
    };
    // Allow 512 bytes each for tags and capabilities, plus field names and the other values.
    if !pinned(prefix) || suffix.len() > 1536 {
        return Err(INVALID);
    }
    let mut fields = Fields::new();
    for part in suffix.strip_prefix("1&").ok_or(INVALID)?.split('&') {
        let (key, value) = part.split_once('=').ok_or(INVALID)?;
        if !KEYS.contains(&key) || fields.insert(key.into(), value.into()).is_some() {
            return Err(INVALID);
        }
    }
    let filter = DeviceFilter::parse_grant(&fields)?;
    Ok((Some(prefix), Some(filter)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grant_filters_follow_single_and_flexible_pins_without_changing_their_order() {
        let list = json!({"tag":"fast,ci","pool":"mobile","imageTag":"google_apis",
            "form":"tablet","platform":"android","model":"Pixel","minOs":"35"});
        let filters = DeviceFilter::parse(list.as_object().unwrap())
            .unwrap()
            .grant_fields();
        for prefix in [
            "revision=one",
            "revision=two&wait=8",
            "wait=7&candidate=A.one&candidate=B.two",
            "wait=3&routing=warm&candidate=B.two&candidate=A.one",
        ] {
            let mut path = format!("/path?{prefix}");
            append_grant(&mut path, &filters).unwrap();
            assert_eq!(
                path,
                format!(
                    "/path?{prefix}&filters=1&tag=fast,ci&pool=mobile&form=tablet&imageTag=google_apis"
                )
            );
            let (query, got) = split_grant(path.split_once('?').map(|(_, text)| text)).unwrap();
            assert_eq!(query, Some(prefix));
            let check = got.unwrap();
            assert_eq!(check.grant_fields(), filters);
            let mut row = json!({"tags":["ci","fast"],"pools":["other","mobile"],
                "declared":{"form":"tablet"},"workerImage":"android-36.google_apis.arm64-v8a"});
            assert!(check.matches_statement(&row));
            for key in ["tags", "pools", "declared", "workerImage"] {
                let old = row[key].take();
                assert!(!check.matches_statement(&row), "{key}");
                row[key] = old;
            }
        }
    }

    #[test]
    fn a_named_booking_keeps_the_capabilities_supplied_by_the_host_handshake() {
        for &(_, capability) in crate::device_filter::HOST_CAPABILITIES {
            let request = json!({"capabilities":format!("ui_tree,{capability}")});
            let fields = request.as_object().unwrap();
            let list = DeviceFilter::parse(fields).unwrap();
            // A direct request cannot follow the device to another connection.
            assert!(list.pinned_fields().is_empty());
            assert_eq!(&list.named_booking_fields(), fields);
            let grant = DeviceFilter::parse_grant(fields).unwrap();
            let mut row = json!({"revision":"two","capabilities":["ui_tree",capability]});
            assert!(grant.matches(&row));
            row["capabilities"] = json!(["ui_tree"]);
            assert!(!grant.matches(&row));
        }
    }

    #[test]
    fn grant_filters_require_an_exact_baseline_version_even_at_the_same_revision() {
        let request = json!({"baseline":"shop@10"});
        let fields = request.as_object().unwrap();
        let mut path = "/A?revision=one".to_owned();
        append_grant(&mut path, fields).unwrap();
        assert_eq!(path, "/A?revision=one&filters=1&baseline=shop@10");
        let (_, filter) = split_grant(path.split_once('?').map(|(_, query)| query)).unwrap();
        let filter = filter.unwrap();
        assert_eq!(&filter.pinned_fields(), fields);
        let mut row = json!({"revision":"one","baseline":{"name":"shop","version":10,
            "kind":"image","platform":"ios","digest":"0".repeat(64)}});
        assert!(filter.matches(&row));
        row["baseline"]["version"] = json!(11);
        assert!(!filter.matches(&row));
        row["baseline"] = Value::Null;
        assert!(!filter.matches(&row));

        for text in [
            "shop",
            "shop@0",
            "shop@01",
            "shop@+1",
            "shop@4294967296",
            "shop@1&pool=qa",
            "Shop@1",
        ] {
            let bad = json!({"baseline":text});
            assert!(
                DeviceFilter::parse_grant(bad.as_object().unwrap()).is_err(),
                "{text}"
            );
            let mut path = "/A?revision=one".to_owned();
            assert!(append_grant(&mut path, bad.as_object().unwrap()).is_err());
            assert_eq!(path, "/A?revision=one");
        }
        assert!(split_grant(Some("revision=r&filters=1&baseline=shop@1&baseline=shop@2")).is_err());
    }

    #[test]
    fn grant_filters_recheck_measured_model_keys_on_every_pin() {
        let criteria = json!({"model":"apple/iphone-17-pro","pool":"qa"});
        let fields = criteria.as_object().unwrap();
        let pin = DeviceFilter::parse(fields).unwrap().pinned_fields();
        assert_eq!(&pin, fields);
        for prefix in ["revision=one", "wait=5&candidate=A.one&candidate=B.two"] {
            let mut path = format!("/path?{prefix}");
            append_grant(&mut path, &pin).unwrap();
            assert_eq!(
                path,
                format!("/path?{prefix}&filters=1&pool=qa&model=apple/iphone-17-pro")
            );
            let (query, grant) = split_grant(path.split_once('?').map(|(_, q)| q)).unwrap();
            assert_eq!(query, Some(prefix));
            let grant = grant.unwrap();
            assert_eq!(grant.grant_fields(), pin);
            let mut row = json!({"revision":"one","pools":["qa"],"model":"iPhone 17 Pro",
                "traits":{"modelKey":"apple/iphone-17-pro"}});
            assert!(grant.matches(&row));
            row["traits"]["modelKey"] = Value::Null;
            assert!(!grant.matches(&row));
            row["traits"]["modelKey"] = json!("apple/iphone-17");
            assert!(!grant.matches(&row));
        }
    }

    #[test]
    fn grant_filters_need_the_measurement_even_if_the_label_looks_like_a_key() {
        let request = json!({"model":"apple/iphone-17-pro"});
        let fields = request.as_object().unwrap();
        let list = DeviceFilter::parse(fields).unwrap();
        let grant = DeviceFilter::parse_grant(fields).unwrap();
        let mut row =
            json!({"model":"apple/iphone-17-pro","traits":{"modelKey":"apple/iphone-17-pro"}});
        assert!(grant.matches(&row));
        for missing_or_different in [Value::Null, json!("apple/iphone-17")] {
            row["traits"]["modelKey"] = missing_or_different;
            assert!(list.matches(&row));
            assert!(!grant.matches(&row));
        }
    }

    #[test]
    fn grant_filters_leave_model_labels_local_and_refuse_malformed_keys() {
        for label in [
            "iPhone 17 Pro",
            "Test / QA & Review",
            "Apple/iphone-17",
            "apple/iphone--17",
            "apple/iphone/17",
            "apple%2Fiphone-17",
            "apple/iphone-17&wait=1",
        ] {
            let criteria = json!({"model":label});
            let fields = criteria.as_object().unwrap();
            let list = DeviceFilter::parse(fields).unwrap();
            assert!(list.matches(&json!({"model":label})));
            assert!(list.pinned_fields().is_empty());
            assert!(DeviceFilter::parse_grant(fields).is_err());
            let mut path = "/A?revision=r".to_owned();
            assert!(append_grant(&mut path, fields).is_err());
            assert_eq!(path, "/A?revision=r");
            let query = format!("revision=r&filters=1&model={label}");
            assert!(split_grant(Some(&query)).is_err(), "{label}");
        }
        assert!(
            split_grant(Some(
                "revision=r&filters=1&model=google/pixel&model=google/pixel"
            ))
            .is_err()
        );
    }

    #[test]
    fn grant_filters_preserve_channel_and_encoder_requirements() {
        let fields = json!({"capabilities":"screen,screen_h264,touch","pool":"qa"});
        let mut path = "/A?revision=one".to_owned();
        let wanted = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        append_grant(&mut path, &wanted.pinned_fields()).unwrap();
        let (query, filter) = split_grant(path.split_once('?').map(|(_, q)| q)).unwrap();
        assert_eq!(query, Some("revision=one"));
        let filter = filter.unwrap();
        assert_eq!(filter.grant_fields(), *fields.as_object().unwrap());
        let mut listed = json!({"revision":"one","pools":["qa"],"capabilities":["screen","screen_h264","touch"]});
        assert!(filter.matches(&listed));
        listed["capabilities"] = json!(["touch"]);
        assert!(!filter.matches(&listed));
        let stable = json!({"capabilities":"ui_tree,logs"});
        assert!(
            DeviceFilter::parse(stable.as_object().unwrap())
                .unwrap()
                .pinned_fields()
                .is_empty()
        );
    }

    #[test]
    fn grant_filters_leave_legacy_requests_unchanged_and_refuse_partial_queries() {
        for query in [None, Some("revision=one"), Some("wait=2&candidate=A.one")] {
            let (unchanged, filter) = split_grant(query).unwrap();
            assert_eq!(unchanged, query);
            assert!(filter.is_none());
            let mut path = query.map_or_else(|| "/A".into(), |q| format!("/A?{q}"));
            let original = path.clone();
            append_grant(&mut path, &Fields::new()).unwrap();
            assert_eq!(path, original);
        }
        let fields = json!({"pool":"mobile"});
        for original in [
            "/A",
            "/A?revision=",
            "/any?wait=8",
            "/A?revision=r&filters=1&tag=ci",
        ] {
            let mut path = original.to_owned();
            assert!(append_grant(&mut path, fields.as_object().unwrap()).is_err());
            assert_eq!(path, original);
        }
        for suffix in [
            "1",
            "2&pool=mobile",
            "1&",
            "1&pool=mobile&",
            "1&pool=ci&pool=ci",
            "1&form=small",
            "1&tag=fast,fast",
            "1&pool=mobile&filters=1&tag=ci",
            "1&create=true",
            "1&model=any",
            "1&tag=ci&candidate=other.revision",
            "1&imageTag=bad%20tag",
            "1&pool=mobile&wait=9",
            "1&capabilities=screen,screen",
            "1&capabilities=screen&capabilities=touch",
        ] {
            let query = format!("revision=r&filters={suffix}");
            assert!(split_grant(Some(&query)).is_err(), "{query}");
        }
        for invalid in [
            json!({"pool":null}),
            json!({"tag":["ci"]}),
            json!({"model":"any"}),
            json!({"pool":"mobile&wait=2"}),
            json!({"form":"phone","require":"tag=ci"}),
        ] {
            let mut path = "/A?revision=r".to_owned();
            let fields = invalid.as_object().unwrap();
            assert!(DeviceFilter::parse_grant(fields).is_err());
            assert!(append_grant(&mut path, fields).is_err());
            assert_eq!(path, "/A?revision=r");
        }
    }
}
