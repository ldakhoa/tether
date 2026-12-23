//! A worker that makes a device when the hub asks for one: what the Swift daemon does for
//! [`tether_hub_link::creation`].

use std::sync::Arc;

use async_trait::async_trait;
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::creation::{Entry, Failure, Installed, Offer};

use super::{FfiDeviceFacts, measured};

/// A device this Mac could make, with the Mac's own names for its type and system.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOffer {
    /// `iOS`, `iPadOS` or `android`.
    pub platform: String,
    /// The model name the finished device carries.
    pub name: String,
    pub os_version: String,
    /// The device type or hardware profile.
    pub template: String,
    /// The runtime, or the system image's folder in the SDK.
    pub runtime: String,
    /// The public name of the runtime or image.
    pub image: String,
    pub facts: FfiDeviceFacts,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInstalled {
    pub offers: Vec<FfiOffer>,
    /// What each of these devices can do, a Swift DeviceCapabilities mask.
    pub capabilities: u32,
}

/// Whether the device was made. A reason is one of [`Failure`]'s words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMade {
    Made { device: String },
    Failed { reason: String },
}

/// Makes one device in its life, implemented in Swift.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDeviceMaker: Send + Sync {
    /// What this Mac could make now; none when that could not be read.
    async fn installed(&self) -> Option<FfiInstalled>;
    /// Makes a device and leaves it shut down.
    async fn create_device(&self, template: String, runtime: String) -> FfiMade;
    /// Starts the device it made, with the service tier `service_tier` (JSON) when one is given,
    /// and returns why it could not, one of [`Failure`]'s words.
    async fn boot_created(&self, service_tier: Option<String>) -> Option<String>;
    /// Nobody uses the device: delete it, also one that is still being made. Returns promptly.
    fn discard_created(&self);
}

/// An offer in the fleet's words. None for a device whose model has no key.
fn offer(offer: FfiOffer) -> Option<Offer> {
    let kind = if offer.platform == "android" {
        "emulator"
    } else {
        "simulator"
    };
    let traits = measured(kind, &offer.platform, Some(&offer.name), &offer.facts, true);
    Some(Offer {
        entry: Entry {
            platform: offer.platform,
            model_key: traits.model_key?,
            name: offer.name,
            form: traits.form,
            os_version: offer.os_version,
            abi: traits.abi.into_iter().next(),
            image: offer.image,
        },
        template: offer.template,
        runtime: offer.runtime,
    })
}

pub(super) async fn installed(maker: &Arc<dyn FfiDeviceMaker>) -> Option<Installed> {
    let found = maker.installed().await?;
    Some(Installed {
        offers: found.offers.into_iter().filter_map(offer).collect(),
        capabilities: tether_device_agent::device_capabilities(tether_core::model::Capabilities(
            found.capabilities,
        )),
    })
}

pub(super) async fn create(
    maker: &Arc<dyn FfiDeviceMaker>,
    template: String,
    runtime: String,
) -> Result<String, Failure> {
    match maker.create_device(template, runtime).await {
        FfiMade::Made { device } => Ok(device),
        FfiMade::Failed { reason } => Err(Failure::parse(&reason)),
    }
}

pub(super) async fn boot(
    maker: &Arc<dyn FfiDeviceMaker>,
    tier: Option<ServiceTier>,
) -> Result<(), Failure> {
    let tier = match tier.map(|tier| serde_json::to_string(&tier)).transpose() {
        Ok(tier) => tier,
        Err(_) => return Err(Failure::Boot),
    };
    match maker.boot_created(tier).await {
        None => Ok(()),
        Some(reason) => Err(Failure::parse(&reason)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Maker;

    #[async_trait]
    impl FfiDeviceMaker for Maker {
        async fn installed(&self) -> Option<FfiInstalled> {
            let phone = FfiOffer {
                platform: "iOS".into(),
                name: "iPhone 17 Pro".into(),
                os_version: "26.3.1".into(),
                template: "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro".into(),
                runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into(),
                image: "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into(),
                facts: FfiDeviceFacts {
                    device_type: Some("com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro".into()),
                    form: Some("phone".into()),
                    architectures: vec!["arm64".into()],
                    metal: true,
                    ..Default::default()
                },
            };
            let nameless = FfiOffer {
                platform: "android".into(),
                facts: FfiDeviceFacts::default(),
                ..phone.clone()
            };
            Some(FfiInstalled {
                offers: vec![phone, nameless],
                capabilities: 1 << 4,
            })
        }
        async fn create_device(&self, template: String, _: String) -> FfiMade {
            if template == "full" {
                FfiMade::Failed {
                    reason: "low_disk".into(),
                }
            } else {
                FfiMade::Made { device: template }
            }
        }
        async fn boot_created(&self, tier: Option<String>) -> Option<String> {
            assert_eq!(tier.as_deref(), Some(r#"{"name":"lean","keep":["push"]}"#));
            Some("a word of a later version".into())
        }
        fn discard_created(&self) {}
    }

    #[tokio::test]
    async fn an_offer_says_what_the_finished_device_will_say_of_itself() {
        let maker: Arc<dyn FfiDeviceMaker> = Arc::new(Maker);
        let found = installed(&maker).await.unwrap();
        // The device whose model is not known is left out.
        assert_eq!(found.offers.len(), 1);
        let entry = &found.offers[0].entry;
        assert!(entry.valid());
        assert_eq!(entry.model_key, "apple/iphone-17-pro");
        assert_eq!(entry.abi.as_deref(), Some("arm64"));
        assert_eq!(entry.form.as_deref(), Some("phone"));
        assert!(!found.capabilities.is_empty());
    }

    #[tokio::test]
    async fn a_failure_is_named_by_its_word() {
        let maker: Arc<dyn FfiDeviceMaker> = Arc::new(Maker);
        assert_eq!(
            create(&maker, "one".into(), "".into()).await,
            Ok("one".into())
        );
        assert_eq!(
            create(&maker, "full".into(), "".into()).await,
            Err(Failure::LowDisk)
        );
        let tier = ServiceTier::new("lean", vec!["push".into()]).unwrap();
        assert_eq!(boot(&maker, Some(tier)).await, Err(Failure::Unknown));
    }
}
