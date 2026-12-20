//! Persistent on-disk store for visual reviews and broker for live `request_review` calls.
//!
//! Each review lives in `<root>/<id>/` (`review.json`, `screen-<n>.png`, `screen-<n>-marked.png`,
//! `note-<n>.png`, and `note-<n>-after.png`). Like [`crate::build_history::BuildHistory`], one
//! [`ReviewStore`] is shared per root folder across the MCP server and the app's UI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use chrono::{SecondsFormat, Utc};
use tokio::sync::{broadcast, oneshot};

use crate::ax_refs::ReviewSnapshot;
use crate::review::host::{ReviewHostOutcome, ReviewRequest};
use crate::review::model::{
    ElementAnchor, NoteResolution, NoteStatus, PendingReviewInfo, Review, ReviewDraft, ReviewNote,
    ReviewOutcome, ReviewScreen, ReviewSummary,
};
use crate::review::render::{compute_crop_rect, render_marked_screen, render_note_crop};

/// Notifications emitted whenever the store changes, so the Mac app updates live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewEvent {
    Saved { review_id: String },
    Updated { review_id: String },
    NoteUpdated { review_id: String, note: u32 },
    Deleted { review_id: String },
    PendingChanged,
}

struct PendingEntry {
    info: PendingReviewInfo,
    responder: Option<oneshot::Sender<ReviewHostOutcome>>,
}

/// Manages saved reviews on disk and coordinates pending `request_review` calls.
pub struct ReviewStore {
    root: PathBuf,
    io_lock: Mutex<()>,
    pending: Mutex<HashMap<String, PendingEntry>>,
    events: broadcast::Sender<ReviewEvent>,
    /// Only the most recently frozen screen on each device can still be live at submission.
    mac_drafts: Mutex<HashMap<String, (ReviewSnapshot, Vec<ElementAnchor>)>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Validates a review identifier so it can safely name a subdirectory inside `root`.
pub fn is_valid_review_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl ReviewStore {
    /// Creates an isolated store at `root` (for tests or a dedicated directory).
    pub fn new(root: PathBuf) -> Self {
        let (events, _) = broadcast::channel(64);
        Self {
            root,
            io_lock: Mutex::new(()),
            pending: Mutex::new(HashMap::new()),
            events,
            mac_drafts: Mutex::default(),
        }
    }

    /// Returns the shared store for `root` in this process, so the MCP server and the UI see the
    /// same reviews and live events.
    pub fn shared(root: PathBuf) -> Arc<Self> {
        static SHARED: OnceLock<Mutex<HashMap<PathBuf, Weak<ReviewStore>>>> = OnceLock::new();
        let table = SHARED.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = lock(table);
        if let Some(existing) = guard.get(&root).and_then(Weak::upgrade) {
            return existing;
        }
        let store = Arc::new(Self::new(root.clone()));
        guard.insert(root, Arc::downgrade(&store));
        store
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn review_dir(&self, review_id: &str) -> PathBuf {
        self.root.join(review_id)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ReviewEvent> {
        self.events.subscribe()
    }

    fn emit(&self, event: ReviewEvent) {
        let _ = self.events.send(event);
    }

    // MARK: Pending request_review coordination

    /// Registers an active `request_review` call so paired browsers and UI listeners can see and
    /// answer it. Returns a receiver that resolves if answered through the store (e.g. from a
    /// paired browser).
    pub fn register_pending(
        &self,
        request: &ReviewRequest,
    ) -> oneshot::Receiver<ReviewHostOutcome> {
        let (tx, rx) = oneshot::channel();
        let info = PendingReviewInfo {
            id: request.id.clone(),
            device_id: request.device_id.clone(),
            device_name: request.device_name.clone(),
            client_name: request.client.as_ref().map(|c| c.name.clone()),
            message: request.message.clone(),
            created_at: now_iso(),
        };
        lock(&self.pending).insert(
            request.id.clone(),
            PendingEntry {
                info,
                responder: Some(tx),
            },
        );
        self.emit(ReviewEvent::PendingChanged);
        rx
    }

    /// Removes a pending request once it has completed or been cancelled.
    pub fn clear_pending(&self, request_id: &str) {
        if lock(&self.pending).remove(request_id).is_some() {
            self.emit(ReviewEvent::PendingChanged);
        }
    }

    /// Resolves a pending `request_review` call with `outcome` (e.g. from a paired browser).
    /// Returns `true` if a waiting request was answered.
    pub fn answer_pending(&self, request_id: &str, outcome: ReviewHostOutcome) -> bool {
        let entry = lock(&self.pending).remove(request_id);
        if let Some(mut entry) = entry {
            if let Some(tx) = entry.responder.take() {
                let _ = tx.send(outcome);
            }
            self.emit(ReviewEvent::PendingChanged);
            true
        } else {
            false
        }
    }

    /// Lists currently waiting `request_review` calls, optionally filtered to one device.
    pub fn pending(&self, device_id: Option<&str>) -> Vec<PendingReviewInfo> {
        let guard = lock(&self.pending);
        let mut list: Vec<PendingReviewInfo> = guard
            .values()
            .filter(|e| device_id.is_none_or(|id| e.info.device_id == id))
            .map(|e| e.info.clone())
            .collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }

    pub(crate) fn stage_screen(
        &self,
        device_id: &str,
        snapshot: ReviewSnapshot,
        elements: &[ElementAnchor],
    ) {
        lock(&self.mac_drafts).insert(device_id.to_owned(), (snapshot, elements.to_vec()));
    }

    /// Share only the screen the person submitted from the Mac. A refusal while the
    /// draft was being edited predates that decision. One during the save wins.
    fn save_from_mac(&self, id: Option<&str>, draft: ReviewDraft) -> Result<Review, String> {
        let device_id = draft.device_id.clone();
        let pending = if draft.context.include_elements
            && matches!(
                draft.outcome,
                ReviewOutcome::Submitted | ReviewOutcome::Approved
            )
            && let Some(screen) = draft.screens.last()
            && !screen.elements.is_empty()
        {
            let mut drafts = lock(&self.mac_drafts);
            if let Some((_, elements)) = drafts.get(&device_id)
                && elements.len() == screen.elements.len()
                && elements
                    .iter()
                    .zip(&screen.elements)
                    .all(|(a, b)| a.reference == b.reference && a.same_element(b))
            {
                drafts.remove(&device_id)
            } else {
                None
            }
        } else {
            None
        };
        let save = || match id {
            Some(id) => self.update_review(id, draft),
            None => self.save_review(draft),
        };
        let Some((snapshot, elements)) = pending else {
            return save();
        };
        let submission = snapshot.begin_submission();
        match save() {
            Ok(saved) => {
                snapshot.publish_submission(submission);
                Ok(saved)
            }
            Err(error) => {
                // Allow a retry unless the person has started a new draft.
                lock(&self.mac_drafts)
                    .entry(device_id)
                    .or_insert((snapshot, elements));
                Err(error)
            }
        }
    }

    // MARK: Persistence

    /// Saves a draft review to disk: writes raw screen PNGs, renders marked PNGs and per-note
    /// crops, writes `review.json`, and returns the saved [`Review`].
    pub fn save_review(&self, draft: ReviewDraft) -> Result<Review, String> {
        let _guard = lock(&self.io_lock);
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("Could not create reviews folder: {e}"))?;

        let id = self.next_id();
        let review = self.write_review_locked(id.clone(), None, draft)?;
        drop(_guard);
        self.emit(ReviewEvent::Saved { review_id: id });
        Ok(review)
    }

    /// Updates an existing saved review in place: replaces its screens and notes, re-renders
    /// marked PNGs and per-note crops, preserves `created_at` and any unchanged note resolutions,
    /// and returns the updated [`Review`].
    pub fn update_review(&self, id: &str, draft: ReviewDraft) -> Result<Review, String> {
        if !is_valid_review_id(id) {
            return Err(format!("Invalid review id \"{id}\"."));
        }
        let _guard = lock(&self.io_lock);
        let dir = self.root.join(id);
        let existing =
            read_review_json(&dir).map_err(|_| format!("Review \"{id}\" does not exist."))?;
        let review = self.write_review_locked(id.to_owned(), Some(existing), draft)?;
        drop(_guard);
        self.emit(ReviewEvent::Updated {
            review_id: id.to_owned(),
        });
        Ok(review)
    }

    fn write_review_locked(
        &self,
        id: String,
        existing: Option<Review>,
        draft: ReviewDraft,
    ) -> Result<Review, String> {
        let dir = self.root.join(&id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Could not create review folder {id}: {e}"))?;

        // When updating in place, remove stale rendered marked/crop PNGs before writing fresh ones
        // (keep existing after-crops that may still belong to unchanged resolved notes).
        if existing.is_some()
            && let Ok(entries) = std::fs::read_dir(&dir)
        {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let is_marked = name.starts_with("screen-") && name.ends_with("-marked.png");
                let is_note_crop = name.starts_with("note-")
                    && name.ends_with(".png")
                    && !name.ends_with("-after.png");
                if is_marked || is_note_crop {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }

        let timestamp = now_iso();
        let mut screens = Vec::with_capacity(draft.screens.len());
        let mut raw_pngs: HashMap<u32, (Vec<u8>, crate::model::Size)> = HashMap::new();

        for (idx, screen) in draft.screens.into_iter().enumerate() {
            let screen_index = (idx + 1) as u32;
            let image_file = format!("screen-{screen_index}.png");
            if !screen.png_bytes.is_empty() {
                std::fs::write(dir.join(&image_file), &screen.png_bytes)
                    .map_err(|e| format!("Could not write {image_file}: {e}"))?;
                raw_pngs.insert(screen_index, (screen.png_bytes, screen.size));
            } else if let Ok(bytes) = std::fs::read(dir.join(&image_file)) {
                raw_pngs.insert(screen_index, (bytes, screen.size));
            }
            screens.push(ReviewScreen {
                index: screen_index,
                title: screen.title,
                bundle_id: screen.bundle_id,
                size: screen.size,
                scale: screen.scale,
                captured_at: timestamp.clone(),
                image_file,
                marked_image_file: None,
                elements: if draft.context.include_elements {
                    screen.elements
                } else {
                    Vec::new()
                },
            });
        }

        let prev_notes: HashMap<u32, &ReviewNote> = existing
            .as_ref()
            .map(|r| r.notes.iter().map(|n| (n.number, n)).collect())
            .unwrap_or_default();

        let mut notes = Vec::with_capacity(draft.notes.len());
        for (idx, note) in draft.notes.into_iter().enumerate() {
            let number = if note.number == 0 {
                (idx + 1) as u32
            } else {
                note.number
            };
            let screen_index = if note.screen_index == 0 {
                1
            } else {
                note.screen_index
            };
            // Preserve resolution state only when the edited note kept the same screen and text.
            let (status, resolution) = match prev_notes.get(&number) {
                Some(prev)
                    if prev.screen_index == screen_index
                        && prev.text == note.text
                        && prev.kind == note.kind =>
                {
                    (prev.status, prev.resolution.clone())
                }
                _ => (NoteStatus::Open, None),
            };
            let mut built = ReviewNote {
                number,
                screen_index,
                kind: note.kind,
                text: note.text,
                shapes: note.shapes,
                elements: if draft.context.include_elements {
                    note.elements
                } else {
                    Vec::new()
                },
                linked_notes: note.linked_notes,
                network: note.network,
                crop_rect: None,
                crop_file: None,
                status,
                resolution,
            };

            if let Some((png, screen_size)) = raw_pngs.get(&screen_index)
                && let Some(crop_rect) = compute_crop_rect(&built, *screen_size)
            {
                built.crop_rect = Some(crop_rect);
                if let Ok(crop_png) = render_note_crop(png, *screen_size, &built, crop_rect, true) {
                    let crop_file = format!("note-{number}.png");
                    if std::fs::write(dir.join(&crop_file), &crop_png).is_ok() {
                        built.crop_file = Some(crop_file);
                    }
                }
            }
            notes.push(built);
        }

        // Render marked full-screen images for screens that have notes.
        for screen in &mut screens {
            let screen_notes: Vec<ReviewNote> = notes
                .iter()
                .filter(|n| n.screen_index == screen.index)
                .cloned()
                .collect();
            if screen_notes.is_empty() {
                continue;
            }
            if let Some((png, screen_size)) = raw_pngs.get(&screen.index)
                && let Ok(marked) = render_marked_screen(png, *screen_size, &screen_notes)
            {
                let marked_file = format!("screen-{}-marked.png", screen.index);
                if std::fs::write(dir.join(&marked_file), &marked).is_ok() {
                    screen.marked_image_file = Some(marked_file);
                }
            }
        }

        let created_at = existing
            .as_ref()
            .map(|r| r.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());
        let requested_by = draft
            .requested_by
            .or_else(|| existing.as_ref().and_then(|r| r.requested_by.clone()));
        let prompt = draft
            .prompt
            .or_else(|| existing.as_ref().and_then(|r| r.prompt.clone()));
        let network_summary = draft
            .network_summary
            .or_else(|| existing.as_ref().and_then(|r| r.network_summary.clone()));
        let logs_summary = draft
            .logs_summary
            .or_else(|| existing.as_ref().and_then(|r| r.logs_summary.clone()));

        let review = Review {
            id,
            device_id: draft.device_id,
            device_name: draft.device_name,
            device_kind: draft.device_kind,
            requested_by,
            prompt,
            created_at,
            updated_at: timestamp,
            outcome: draft.outcome,
            context: draft.context,
            screens,
            notes,
            network_summary,
            logs_summary,
        };

        write_review_json(&dir, &review)?;
        Ok(review)
    }

    /// Saves a draft encoded as camelCase JSON plus raw PNG buffers for each screen. Used by
    /// `tether-ffi` so Swift submits drafts without duplicating nested FFI records.
    pub fn save_review_json(
        &self,
        draft_json: &str,
        screen_pngs: Vec<Vec<u8>>,
    ) -> Result<Review, String> {
        let draft = parse_draft_json(draft_json, screen_pngs)?;
        self.save_from_mac(None, draft)
    }

    /// Updates an existing saved review in place from camelCase draft JSON plus raw PNG buffers.
    pub fn update_review_json(
        &self,
        id: &str,
        draft_json: &str,
        screen_pngs: Vec<Vec<u8>>,
    ) -> Result<Review, String> {
        let draft = parse_draft_json(draft_json, screen_pngs)?;
        self.save_from_mac(Some(id), draft)
    }

    /// Reads one review by `id`, or `"latest"` for the newest saved review (optionally for
    /// `device_id`).
    pub fn get(&self, id: &str, device_id: Option<&str>) -> Option<Review> {
        let _guard = lock(&self.io_lock);
        if id.eq_ignore_ascii_case("latest") {
            let reviews = self.load_all_locked(device_id, false);
            return reviews.into_iter().next();
        }
        if !is_valid_review_id(id) {
            return None;
        }
        read_review_json(&self.root.join(id)).ok()
    }

    /// Lists saved reviews, newest first.
    pub fn list(
        &self,
        device_id: Option<&str>,
        open_only: bool,
        limit: usize,
    ) -> Vec<ReviewSummary> {
        let _guard = lock(&self.io_lock);
        let mut summaries: Vec<ReviewSummary> = self
            .load_all_locked(device_id, open_only)
            .into_iter()
            .map(|r| r.summary())
            .collect();
        if limit > 0 && summaries.len() > limit {
            summaries.truncate(limit);
        }
        summaries
    }

    /// Marks `note_number` in `review_id` as resolved (or `NeedsUser`) and optionally writes an
    /// aligned before/after crop from `after_png`.
    pub fn resolve_note(
        &self,
        review_id: &str,
        note_number: u32,
        summary: String,
        needs_user: bool,
        resolved_by: Option<String>,
        after_png: Option<&[u8]>,
    ) -> Result<(Review, ReviewNote), String> {
        if !is_valid_review_id(review_id) {
            return Err(format!("Invalid review id \"{review_id}\"."));
        }
        let _guard = lock(&self.io_lock);
        let dir = self.root.join(review_id);
        let mut review =
            read_review_json(&dir).map_err(|_| format!("Review \"{review_id}\" was not found."))?;
        let note_pos = review
            .notes
            .iter()
            .position(|n| n.number == note_number)
            .ok_or_else(|| format!("Review {review_id} has no note #{note_number}."))?;

        let screen_size = review
            .screens
            .iter()
            .find(|s| s.index == review.notes[note_pos].screen_index)
            .map(|s| s.size);

        let mut after_crop_file = None;
        if !needs_user
            && let Some(png) = after_png
            && !png.is_empty()
            && let Some(screen_size) = screen_size
            && let Some(crop_rect) = review.notes[note_pos]
                .crop_rect
                .or_else(|| compute_crop_rect(&review.notes[note_pos], screen_size))
            && let Ok(after_crop) =
                render_note_crop(png, screen_size, &review.notes[note_pos], crop_rect, false)
        {
            let file = format!("note-{note_number}-after.png");
            if std::fs::write(dir.join(&file), &after_crop).is_ok() {
                after_crop_file = Some(file);
            }
        }

        let timestamp = now_iso();
        let note = &mut review.notes[note_pos];
        note.status = if needs_user {
            NoteStatus::NeedsUser
        } else {
            NoteStatus::Resolved
        };
        note.resolution = Some(NoteResolution {
            summary,
            resolved_at: timestamp.clone(),
            resolved_by,
            needs_user,
            after_crop_file,
        });
        let updated_note = note.clone();
        review.updated_at = timestamp;
        write_review_json(&dir, &review)?;
        drop(_guard);

        self.emit(ReviewEvent::NoteUpdated {
            review_id: review_id.to_owned(),
            note: note_number,
        });
        Ok((review, updated_note))
    }

    /// Updates a note's status from the UI (Accept or Reopen with an optional follow-up comment).
    pub fn set_note_status(
        &self,
        review_id: &str,
        note_number: u32,
        status: NoteStatus,
        reopen_comment: Option<String>,
    ) -> Result<Review, String> {
        if !is_valid_review_id(review_id) {
            return Err(format!("Invalid review id \"{review_id}\"."));
        }
        let _guard = lock(&self.io_lock);
        let dir = self.root.join(review_id);
        let mut review =
            read_review_json(&dir).map_err(|_| format!("Review \"{review_id}\" was not found."))?;
        let note = review
            .notes
            .iter_mut()
            .find(|n| n.number == note_number)
            .ok_or_else(|| format!("Review {review_id} has no note #{note_number}."))?;
        note.status = status;
        if status == NoteStatus::Open {
            if let Some(comment) = reopen_comment
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if note.text.is_empty() {
                    note.text = comment.to_owned();
                } else {
                    note.text.push_str("\nFollow-up: ");
                    note.text.push_str(comment);
                }
            }
            note.resolution = None;
        }
        review.updated_at = now_iso();
        write_review_json(&dir, &review)?;
        drop(_guard);

        self.emit(ReviewEvent::NoteUpdated {
            review_id: review_id.to_owned(),
            note: note_number,
        });
        Ok(review)
    }

    /// Deletes a saved review and its image directory.
    pub fn delete(&self, review_id: &str) -> Result<(), String> {
        if !is_valid_review_id(review_id) {
            return Err(format!("Invalid review id \"{review_id}\"."));
        }
        let _guard = lock(&self.io_lock);
        let dir = self.root.join(review_id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| format!("Could not delete review {review_id}: {e}"))?;
        }
        drop(_guard);
        self.emit(ReviewEvent::Deleted {
            review_id: review_id.to_owned(),
        });
        Ok(())
    }

    fn next_id(&self) -> String {
        let mut highest = 0u64;
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && let Some(num) = name.strip_prefix('r').and_then(|s| s.parse::<u64>().ok())
                {
                    highest = highest.max(num);
                }
            }
        }
        format!("r{}", highest + 1)
    }

    fn load_all_locked(&self, device_id: Option<&str>, open_only: bool) -> Vec<Review> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut reviews = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Ok(review) = read_review_json(&path) else {
                continue;
            };
            if let Some(filter) = device_id
                && review.device_id != filter
            {
                continue;
            }
            if open_only && review.open_note_count() == 0 {
                continue;
            }
            reviews.push(review);
        }
        reviews.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| parse_review_num(&b.id).cmp(&parse_review_num(&a.id)))
        });
        reviews
    }
}

fn parse_draft_json(draft_json: &str, screen_pngs: Vec<Vec<u8>>) -> Result<ReviewDraft, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ScreenPayload {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        bundle_id: Option<String>,
        size: crate::model::Size,
        #[serde(default = "default_scale")]
        scale: f64,
        #[serde(default)]
        elements: Vec<crate::review::model::ElementAnchor>,
    }
    fn default_scale() -> f64 {
        1.0
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct NotePayload {
        #[serde(default)]
        number: u32,
        #[serde(default = "default_screen")]
        screen_index: u32,
        #[serde(default)]
        kind: crate::review::model::NoteKind,
        #[serde(default)]
        text: String,
        #[serde(default)]
        shapes: Vec<crate::review::model::AnnotationShape>,
        #[serde(default)]
        elements: Vec<crate::review::model::ElementAnchor>,
        #[serde(default)]
        linked_notes: Vec<u32>,
        #[serde(default)]
        network: Vec<crate::review::model::NetworkAttachment>,
    }
    fn default_screen() -> u32 {
        1
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DraftPayload {
        device_id: String,
        device_name: String,
        device_kind: String,
        #[serde(default)]
        requested_by: Option<String>,
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        outcome: ReviewOutcome,
        #[serde(default)]
        context: crate::review::model::ReviewContextOptions,
        #[serde(default)]
        screens: Vec<ScreenPayload>,
        #[serde(default)]
        notes: Vec<NotePayload>,
        #[serde(default)]
        network_summary: Option<String>,
        #[serde(default)]
        logs_summary: Option<String>,
    }

    let payload: DraftPayload =
        serde_json::from_str(draft_json).map_err(|e| format!("Invalid review draft JSON: {e}"))?;
    let mut pngs = screen_pngs.into_iter();
    let screens = payload
        .screens
        .into_iter()
        .map(|s| crate::review::model::ReviewScreenDraft {
            title: s.title,
            bundle_id: s.bundle_id,
            size: s.size,
            scale: s.scale,
            png_bytes: pngs.next().unwrap_or_default(),
            elements: s.elements,
        })
        .collect();
    let notes = payload
        .notes
        .into_iter()
        .map(|n| crate::review::model::ReviewNoteDraft {
            number: n.number,
            screen_index: n.screen_index,
            kind: n.kind,
            text: n.text,
            shapes: n.shapes,
            elements: n.elements,
            linked_notes: n.linked_notes,
            network: n.network,
        })
        .collect();
    Ok(ReviewDraft {
        device_id: payload.device_id,
        device_name: payload.device_name,
        device_kind: payload.device_kind,
        requested_by: payload.requested_by,
        prompt: payload.prompt,
        outcome: payload.outcome,
        context: payload.context,
        screens,
        notes,
        network_summary: payload.network_summary,
        logs_summary: payload.logs_summary,
    })
}

fn parse_review_num(id: &str) -> u64 {
    id.strip_prefix('r')
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0)
}

fn read_review_json(dir: &Path) -> Result<Review, String> {
    let bytes = std::fs::read(dir.join("review.json"))
        .map_err(|e| format!("Could not read review.json: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Could not parse review.json: {e}"))
}

fn write_review_json(dir: &Path, review: &Review) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(review)
        .map_err(|e| format!("Could not encode review.json: {e}"))?;
    let tmp = dir.join("review.json.tmp");
    std::fs::write(&tmp, &json).map_err(|e| format!("Could not write review.json: {e}"))?;
    std::fs::rename(&tmp, dir.join("review.json"))
        .map_err(|e| format!("Could not save review.json: {e}"))?;
    Ok(())
}

/// Convenience helper for an approved review with no notes.
pub fn approved_draft(
    device_id: String,
    device_name: String,
    device_kind: String,
    requested_by: Option<String>,
    prompt: Option<String>,
) -> ReviewDraft {
    ReviewDraft {
        device_id,
        device_name,
        device_kind,
        requested_by,
        prompt,
        outcome: ReviewOutcome::Approved,
        context: Default::default(),
        screens: Vec::new(),
        notes: Vec::new(),
        network_summary: None,
        logs_summary: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::pixels::Pixels;
    use crate::model::{Rect, Size};
    use crate::review::format::{format_copy_prompt, format_markdown};
    use crate::review::model::{
        AnnotationShape, ElementAnchor, NoteKind, ReviewContextOptions, ReviewNoteDraft,
        ReviewScreenDraft,
    };

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tether-review-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
        for _ in 0..(w as usize * h as usize) {
            rgb.extend_from_slice(&color);
        }
        Pixels {
            width: w,
            height: h,
            rgb,
        }
        .to_png()
    }

    #[test]
    fn saves_renders_lists_resolves_and_reopens_reviews() {
        let root = scratch("lifecycle");
        let store = ReviewStore::new(root.clone());

        let draft = ReviewDraft {
            device_id: "SIM-1".into(),
            device_name: "iPhone 17".into(),
            device_kind: "simulator".into(),
            requested_by: Some("Claude Code".into()),
            prompt: Some("Check the booking screen.".into()),
            outcome: ReviewOutcome::Submitted,
            context: ReviewContextOptions::default(),
            screens: vec![ReviewScreenDraft {
                title: Some("Booking".into()),
                bundle_id: Some("com.example.Lakeside".into()),
                size: Size::new(402.0, 874.0),
                scale: 2.0,
                png_bytes: png(402, 874, [22, 23, 27]),
                elements: vec![],
            }],
            notes: vec![ReviewNoteDraft {
                number: 1,
                screen_index: 1,
                kind: NoteKind::Change,
                text: "Put price on button".into(),
                shapes: vec![AnnotationShape::Rect {
                    frame: Rect::new(20.0, 740.0, 362.0, 52.0),
                    color: "#ff3b30".into(),
                }],
                elements: vec![ElementAnchor {
                    reference: Some("@e9".into()),
                    role: "Button".into(),
                    label: Some("Reserve".into()),
                    value: None,
                    identifier: Some("reserve".into()),
                    enabled: true,
                    frame: Rect::new(20.0, 740.0, 362.0, 52.0),
                }],
                linked_notes: vec![],
                network: vec![],
            }],
            network_summary: None,
            logs_summary: None,
        };

        let saved = store.save_review(draft).unwrap();
        assert_eq!(saved.id, "r1");
        assert_eq!(saved.notes.len(), 1);
        assert_eq!(
            saved.screens[0].marked_image_file.as_deref(),
            Some("screen-1-marked.png")
        );
        assert_eq!(saved.notes[0].crop_file.as_deref(), Some("note-1.png"));
        assert!(store.review_dir("r1").join("screen-1.png").exists());
        assert!(store.review_dir("r1").join("screen-1-marked.png").exists());
        assert!(store.review_dir("r1").join("note-1.png").exists());

        let md = format_markdown(&saved, &store.review_dir("r1"));
        assert!(md.contains("Review r1 · iPhone 17 (simulator)"));
        assert!(md.contains("① change"));
        assert!(md.contains("@e9 Button \"Reserve\""));
        assert!(md.contains("crop: note-1.png"));

        let prompt = format_copy_prompt(&saved, &store.review_dir("r1"));
        assert!(prompt.contains("screen-1-marked.png"));
        assert!(prompt.contains("note-1.png"));

        let list = store.list(Some("SIM-1"), true, 20);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].open_notes, 1);

        let after_png = png(402, 874, [26, 99, 255]);
        let (updated, resolved) = store
            .resolve_note(
                "r1",
                1,
                "Added price to Reserve button".into(),
                false,
                Some("Claude Code".into()),
                Some(&after_png),
            )
            .unwrap();
        assert_eq!(resolved.status, NoteStatus::Resolved);
        assert_eq!(
            resolved
                .resolution
                .as_ref()
                .unwrap()
                .after_crop_file
                .as_deref(),
            Some("note-1-after.png")
        );
        assert!(store.review_dir("r1").join("note-1-after.png").exists());
        assert_eq!(updated.open_note_count(), 0);
        assert_eq!(updated.resolved_note_count(), 1);

        // User reopens with follow-up comment.
        let reopened = store
            .set_note_status(
                "r1",
                1,
                NoteStatus::Open,
                Some("Also bold the price".into()),
            )
            .unwrap();
        assert_eq!(reopened.notes[0].status, NoteStatus::Open);
        assert!(reopened.notes[0].text.contains("Also bold the price"));

        // User accepts.
        let accepted = store
            .set_note_status("r1", 1, NoteStatus::Accepted, None)
            .unwrap();
        assert_eq!(accepted.accepted_note_count(), 1);

        // Latest resolves properly.
        assert_eq!(store.get("latest", Some("SIM-1")).unwrap().id, "r1");

        // Rejects path traversal ids.
        assert!(!is_valid_review_id("../evil"));
        assert!(store.get("../evil", None).is_none());

        store.delete("r1").unwrap();
        assert!(store.list(None, false, 20).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updates_existing_review_in_place_and_populates_summary_preview() {
        let root = scratch("update");
        let store = ReviewStore::new(root.clone());

        let screen = |bytes: Vec<u8>| ReviewScreenDraft {
            title: Some("Booking".into()),
            bundle_id: Some("com.example.Lakeside".into()),
            size: Size::new(402.0, 874.0),
            scale: 2.0,
            png_bytes: bytes,
            elements: vec![],
        };
        let note = |number: u32, text: &str| ReviewNoteDraft {
            number,
            screen_index: 1,
            kind: NoteKind::Change,
            text: text.into(),
            shapes: vec![AnnotationShape::Rect {
                frame: Rect::new(20.0, 740.0, 362.0, 52.0),
                color: "#ff3b30".into(),
            }],
            elements: vec![],
            linked_notes: vec![],
            network: vec![],
        };

        let initial = store
            .save_review(ReviewDraft {
                device_id: "SIM-1".into(),
                device_name: "iPhone 17".into(),
                device_kind: "simulator".into(),
                requested_by: Some("Claude Code".into()),
                prompt: Some("Check booking".into()),
                outcome: ReviewOutcome::Submitted,
                context: ReviewContextOptions::default(),
                screens: vec![screen(png(402, 874, [22, 23, 27]))],
                notes: vec![note(1, "Keep this note"), note(2, "Old second note")],
                network_summary: None,
                logs_summary: None,
            })
            .unwrap();
        assert_eq!(initial.id, "r1");

        let summaries = store.list(Some("SIM-1"), false, 20);
        assert_eq!(summaries.len(), 1);
        assert_eq!(
            summaries[0].first_screen_file.as_deref(),
            Some("screen-1-marked.png")
        );
        assert_eq!(summaries[0].preview_text.as_deref(), Some("Keep this note"));

        // Resolve note #1 before editing the review.
        store
            .resolve_note(
                "r1",
                1,
                "Fixed #1".into(),
                false,
                Some("Agent".into()),
                None,
            )
            .unwrap();

        // Update r1 in-place: keep note #1 unchanged, change note #2, omit raw PNG bytes so disk
        // screen-1.png is reused.
        let edited = store
            .update_review(
                "r1",
                ReviewDraft {
                    device_id: "SIM-1".into(),
                    device_name: "iPhone 17".into(),
                    device_kind: "simulator".into(),
                    requested_by: None,
                    prompt: None,
                    outcome: ReviewOutcome::Submitted,
                    context: ReviewContextOptions::default(),
                    screens: vec![screen(Vec::new())],
                    notes: vec![note(1, "Keep this note"), note(2, "Updated second note")],
                    network_summary: None,
                    logs_summary: None,
                },
            )
            .unwrap();

        assert_eq!(edited.id, "r1");
        assert_eq!(edited.created_at, initial.created_at);
        assert_eq!(edited.requested_by.as_deref(), Some("Claude Code"));
        assert_eq!(edited.prompt.as_deref(), Some("Check booking"));
        assert_eq!(edited.notes.len(), 2);
        // Unchanged note #1 keeps its Resolved status & resolution; modified note #2 stays Open.
        assert_eq!(edited.notes[0].status, NoteStatus::Resolved);
        assert_eq!(
            edited.notes[0]
                .resolution
                .as_ref()
                .map(|r| r.summary.as_str()),
            Some("Fixed #1")
        );
        assert_eq!(edited.notes[1].status, NoteStatus::Open);
        assert_eq!(edited.notes[1].text, "Updated second note");
        assert!(store.review_dir("r1").join("screen-1.png").exists());
        assert!(store.review_dir("r1").join("screen-1-marked.png").exists());
        assert!(store.review_dir("r1").join("note-2.png").exists());
        // Still only one review in the store (no duplicate r2).
        assert_eq!(store.list(Some("SIM-1"), false, 20).len(), 1);

        // Removing note #2 deletes stale note-2.png.
        let trimmed = store
            .update_review(
                "r1",
                ReviewDraft {
                    device_id: "SIM-1".into(),
                    device_name: "iPhone 17".into(),
                    device_kind: "simulator".into(),
                    requested_by: None,
                    prompt: None,
                    outcome: ReviewOutcome::Submitted,
                    context: ReviewContextOptions::default(),
                    screens: vec![screen(Vec::new())],
                    notes: vec![note(1, "Keep this note")],
                    network_summary: None,
                    logs_summary: None,
                },
            )
            .unwrap();
        assert_eq!(trimmed.notes.len(), 1);
        assert!(!store.review_dir("r1").join("note-2.png").exists());

        // Non-existent review fails cleanly.
        assert!(
            store
                .update_review(
                    "r99",
                    ReviewDraft {
                        device_id: "SIM-1".into(),
                        device_name: "iPhone 17".into(),
                        device_kind: "simulator".into(),
                        requested_by: None,
                        prompt: None,
                        outcome: ReviewOutcome::Submitted,
                        context: ReviewContextOptions::default(),
                        screens: vec![],
                        notes: vec![],
                        network_summary: None,
                        logs_summary: None,
                    },
                )
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
