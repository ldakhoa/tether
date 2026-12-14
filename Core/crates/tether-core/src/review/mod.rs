//! Visual reviews: freeze a device screen with its accessibility snapshot, annotate regions or
//! elements with numbered notes, store the marked screenshots and crops, and pass them to agents
//! through `request_review`, `list_reviews`, `get_review`, `resolve_note`, and `save_review`.

pub mod format;
pub mod host;
pub mod model;
pub mod render;
pub mod store;

pub use format::{
    build_review_tool_output, build_review_tool_output_with, format_copy_prompt, format_json,
    format_list_json, format_list_text, format_markdown,
};
pub use host::{FixedReviewHost, ReviewHost, ReviewHostOutcome, ReviewRequest};
pub use model::{
    AnnotationShape, DEFAULT_COLOR, ElementAnchor, NetworkAttachment, NoteKind, NoteResolution,
    NoteStatus, PendingReviewInfo, Review, ReviewContextOptions, ReviewDraft, ReviewNote,
    ReviewNoteDraft, ReviewOutcome, ReviewScreen, ReviewScreenDraft, ReviewSummary,
};
pub use render::{compute_crop_rect, render_marked_screen, render_note_crop};
pub use store::{ReviewEvent, ReviewStore};
