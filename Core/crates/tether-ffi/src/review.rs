//! UniFFI bindings for visual reviews: [`FfiReviewHost`] (implemented by Tether.app to answer
//! `request_review`) and [`FfiReviewStore`] (shared on-disk store between the UI and MCP server).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
use tether_core::review::{
    NoteStatus, ReviewHost, ReviewHostOutcome, ReviewRequest, ReviewStore, format_copy_prompt,
};

use crate::hosts::FfiAgentClient;
use crate::runtime;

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

/// The list row or detail the person acted on. Review numbers can be reused.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiReviewVersion {
    pub id: String,
    pub device_id: String,
    pub edit_token: String,
}

/// The shared visual review store exposed to Swift (`LiveReviewService`).
#[derive(uniffi::Object)]
pub struct FfiReviewStore {
    store: Arc<ReviewStore>,
}

#[uniffi::export]
impl FfiReviewStore {
    #[uniffi::constructor]
    pub fn new(root_path: String) -> Arc<Self> {
        Arc::new(Self {
            store: ReviewStore::shared(PathBuf::from(root_path)),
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
        review.editor_json().ok()
    }

    pub fn editor_image(&self, version: FfiReviewVersion, filename: String) -> Option<Vec<u8>> {
        self.store.editor_image(
            &version.id,
            &version.device_id,
            &version.edit_token,
            &filename,
        )
    }

    pub fn copy_prompt(&self, version: FfiReviewVersion) -> Option<String> {
        let review = self.store.get(&version.id, Some(&version.device_id))?;
        if review.edit_token() != version.edit_token {
            return None;
        }
        let folder = self.store.review_dir(&review.id);
        Some(format_copy_prompt(&review, &folder))
    }

    pub fn discard_screen(&self, device_id: String) {
        self.store.discard_screen(&device_id);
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
        saved.editor_json().map_err(|e| FfiReviewError::Failed {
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
        updated.editor_json().map_err(|e| FfiReviewError::Failed {
            message: format!("Could not encode updated review: {e}"),
        })
    }

    pub fn set_note_status(
        &self,
        version: FfiReviewVersion,
        note: u32,
        status: String,
        reopen_comment: Option<String>,
    ) -> Result<String, FfiReviewError> {
        let parsed = NoteStatus::parse(&status).ok_or_else(|| FfiReviewError::Failed {
            message: format!("Unknown note status \"{status}\"."),
        })?;
        let updated = self
            .store
            .set_note_status_on(
                &version.id,
                Some(&version.device_id),
                Some(&version.edit_token),
                note,
                parsed,
                reopen_comment,
            )
            .map_err(|message| FfiReviewError::Failed { message })?;
        updated.editor_json().map_err(|e| FfiReviewError::Failed {
            message: format!("Could not encode updated review: {e}"),
        })
    }

    pub fn delete_review(&self, version: FfiReviewVersion) -> Result<(), FfiReviewError> {
        self.store
            .delete_on(
                &version.id,
                Some(&version.device_id),
                Some(&version.edit_token),
            )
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
