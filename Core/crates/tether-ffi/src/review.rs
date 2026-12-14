//! UniFFI bindings for visual reviews: [`FfiReviewHost`] (implemented by Tether.app to answer
//! `request_review`) and [`FfiReviewStore`] (shared on-disk store between the UI and MCP server).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use tether_core::identity::AppIdentity;
use tether_core::review::{
    NoteStatus, ReviewHost, ReviewHostOutcome, ReviewRequest, ReviewStore, format_copy_prompt,
};
use tether_core::tools::HostPaths;

use crate::hosts::FfiAgentClient;
use crate::runtime;
use crate::types::optional_path;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiReviewError {
    #[error("{message}")]
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiReviewRequest {
    pub id: String,
    pub client: Option<FfiAgentClient>,
    pub device_id: String,
    pub device_name: String,
    pub message: String,
    pub created_at: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiReviewOutcome {
    Approved,
    Submitted { review_id: String },
    Declined,
    Cancelled,
    NobodyThere,
}

impl From<FfiReviewOutcome> for ReviewHostOutcome {
    fn from(value: FfiReviewOutcome) -> Self {
        match value {
            FfiReviewOutcome::Approved => Self::Approved,
            FfiReviewOutcome::Submitted { review_id } => Self::Submitted { review_id },
            FfiReviewOutcome::Declined => Self::Declined,
            FfiReviewOutcome::Cancelled => Self::Cancelled,
            FfiReviewOutcome::NobodyThere => Self::NobodyThere,
        }
    }
}

/// Implemented in Swift (`ReviewCenter`) to present an agent's `request_review` in Tether's mirror.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiReviewHost: Send + Sync {
    async fn request_review(&self, request: FfiReviewRequest) -> FfiReviewOutcome;
}

pub struct ReviewHostAdapter(pub Arc<dyn FfiReviewHost>);

#[async_trait]
impl ReviewHost for ReviewHostAdapter {
    async fn request_review(&self, request: ReviewRequest) -> ReviewHostOutcome {
        let created_at = request
            .created_at
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let ffi_request = FfiReviewRequest {
            id: request.id,
            client: request.client.map(Into::into),
            device_id: request.device_id,
            device_name: request.device_name,
            message: request.message,
            created_at,
        };
        self.0.request_review(ffi_request).await.into()
    }
}

/// Told whenever the shared [`ReviewStore`] saves, resolves, updates, or deletes a review.
#[uniffi::export(with_foreign)]
pub trait FfiReviewObserver: Send + Sync {
    fn reviews_changed(&self);
}

/// The shared visual review store exposed to Swift (`LiveReviewService`).
#[derive(uniffi::Object)]
pub struct FfiReviewStore {
    store: Arc<ReviewStore>,
}

#[uniffi::export]
impl FfiReviewStore {
    #[uniffi::constructor]
    pub fn new(root_path: Option<String>) -> Arc<Self> {
        let root = optional_path(root_path).unwrap_or_else(|| {
            let home = HostPaths::from_environment().home;
            AppIdentity::release().reviews_folder(&home)
        });
        Arc::new(Self {
            store: ReviewStore::shared(root),
        })
    }

    pub fn root_path(&self) -> String {
        self.store.root().to_string_lossy().into_owned()
    }

    pub fn list_json(&self, device_id: Option<String>, open_only: bool, limit: u32) -> String {
        let list = self
            .store
            .list(device_id.as_deref(), open_only, limit as usize);
        serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
    }

    pub fn get_json(&self, id: String, device_id: Option<String>) -> Option<String> {
        let review = self.store.get(&id, device_id.as_deref())?;
        serde_json::to_string(&review).ok()
    }

    pub fn copy_prompt(&self, id: String) -> Option<String> {
        let review = self.store.get(&id, None)?;
        let folder = self.store.review_dir(&review.id);
        Some(format_copy_prompt(&review, &folder))
    }

    pub fn save_review(
        &self,
        draft_json: String,
        screen_pngs: Vec<Vec<u8>>,
    ) -> Result<String, FfiReviewError> {
        let saved = self
            .store
            .save_review_json(&draft_json, screen_pngs)
            .map_err(|message| FfiReviewError::Failed { message })?;
        serde_json::to_string(&saved).map_err(|e| FfiReviewError::Failed {
            message: format!("Could not encode saved review: {e}"),
        })
    }

    pub fn update_review(
        &self,
        review_id: String,
        draft_json: String,
        screen_pngs: Vec<Vec<u8>>,
    ) -> Result<String, FfiReviewError> {
        let updated = self
            .store
            .update_review_json(&review_id, &draft_json, screen_pngs)
            .map_err(|message| FfiReviewError::Failed { message })?;
        serde_json::to_string(&updated).map_err(|e| FfiReviewError::Failed {
            message: format!("Could not encode updated review: {e}"),
        })
    }

    pub fn set_note_status(
        &self,
        review_id: String,
        note: u32,
        status: String,
        reopen_comment: Option<String>,
    ) -> Result<String, FfiReviewError> {
        let parsed = NoteStatus::parse(&status).ok_or_else(|| FfiReviewError::Failed {
            message: format!("Unknown note status \"{status}\"."),
        })?;
        let updated = self
            .store
            .set_note_status(&review_id, note, parsed, reopen_comment)
            .map_err(|message| FfiReviewError::Failed { message })?;
        serde_json::to_string(&updated).map_err(|e| FfiReviewError::Failed {
            message: format!("Could not encode updated review: {e}"),
        })
    }

    pub fn delete_review(&self, review_id: String) -> Result<(), FfiReviewError> {
        self.store
            .delete(&review_id)
            .map_err(|message| FfiReviewError::Failed { message })
    }

    /// Starts forwarding store change notifications to `observer`.
    pub fn observe(&self, observer: Arc<dyn FfiReviewObserver>) {
        let mut rx = self.store.subscribe();
        let weak = Arc::downgrade(&observer);
        runtime().spawn(async move {
            let _keep = observer;
            while let Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =
                rx.recv().await
            {
                if let Some(obs) = weak.upgrade() {
                    obs.reviews_changed();
                } else {
                    break;
                }
            }
        });
    }
}

pub(crate) fn review_store_for_config(
    configured: Option<String>,
    home: &std::path::Path,
) -> Arc<ReviewStore> {
    let root: PathBuf =
        optional_path(configured).unwrap_or_else(|| AppIdentity::release().reviews_folder(home));
    ReviewStore::shared(root)
}
