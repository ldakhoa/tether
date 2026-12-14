//! Host trait for `request_review`: presents a review request to the person (in Tether's mirror
//! window) and returns once they approve, submit notes, or decline.

use std::time::SystemTime;

use async_trait::async_trait;

use crate::host::AgentClient;

/// An agent's request for the person to review a device's screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRequest {
    pub id: String,
    pub client: Option<AgentClient>,
    pub device_id: String,
    pub device_name: String,
    pub message: String,
    pub created_at: SystemTime,
}

/// How the person answered a [`ReviewRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewHostOutcome {
    /// The person approved the screen with no notes.
    Approved,
    /// The person submitted a review that is now saved in [`super::ReviewStore`] under `review_id`.
    Submitted { review_id: String },
    /// The person declined the review request.
    Declined,
    /// The request was withdrawn (the agent disconnected or cancelled).
    Cancelled,
    /// Nobody is watching Tether to present the review UI.
    NobodyThere,
}

/// Presents a review request to the person. Dropping the future withdraws the request.
#[async_trait]
pub trait ReviewHost: Send + Sync {
    async fn request_review(&self, request: ReviewRequest) -> ReviewHostOutcome;
}

/// Answers every review request the same way. For tests and headless use.
pub struct FixedReviewHost(pub ReviewHostOutcome);

#[async_trait]
impl ReviewHost for FixedReviewHost {
    async fn request_review(&self, _request: ReviewRequest) -> ReviewHostOutcome {
        self.0.clone()
    }
}
