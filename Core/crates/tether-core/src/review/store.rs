//! Persistent on-disk store for visual reviews and broker for live `request_review` calls.
//!
//! Each review lives in `<root>/<id>/` (`review.json`, `screen-<n>.png`, `screen-<n>-marked.png`,
//! `note-<n>.png`, and `note-<n>-after.png`). Like [`crate::build_history::BuildHistory`], one
//! [`ReviewStore`] is shared per root folder across the MCP server and the app's UI.
//! Replacements can use a unique suffix. Read the filenames from the saved review.

use std::collections::{HashMap, HashSet};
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
    /// A reply is being saved. The lock is not held meanwhile, and no second reply may start.
    answering: bool,
}

/// Selection may suspend before the caller knows which ID an alias names.
/// Remember retirements only while that lookup and its hold are in flight.
pub(crate) struct ReviewSelection<'a> {
    store: &'a ReviewStore,
    id: uuid::Uuid,
}

impl ReviewSelection<'_> {
    pub(crate) fn register(
        self,
        request: &ReviewRequest,
    ) -> Option<oneshot::Receiver<ReviewHostOutcome>> {
        let mut selecting = lock(&self.store.selecting);
        let retired = selecting.remove(&self.id)?;
        if retired.contains(&request.device_id) {
            return None;
        }
        // Keep selection locked until the request is visible to withdrawal.
        Some(self.store.register_pending(request))
    }
}

impl Drop for ReviewSelection<'_> {
    fn drop(&mut self) {
        lock(&self.store.selecting).remove(&self.id);
    }
}

struct MacDraft {
    /// Taken while the save is in progress. A failed write can be retried if the
    /// person has neither replaced nor discarded these anchors in the meantime.
    snapshot: Option<ReviewSnapshot>,
    elements: Vec<ElementAnchor>,
    generation: Arc<()>,
}

/// Dropping a device or its host ends only its own registration in the shared store.
pub(crate) struct StagedScreen {
    store: Weak<ReviewStore>,
    device_id: String,
    generation: Weak<()>,
}

impl StagedScreen {
    /// Whether the person still has this draft open: it is neither submitted, discarded nor
    /// replaced.
    pub(crate) fn is_live(&self) -> bool {
        self.store.upgrade().is_some_and(|store| {
            lock(&store.mac_drafts)
                .get(&self.device_id)
                .is_some_and(|draft| self.generation.ptr_eq(&Arc::downgrade(&draft.generation)))
        })
    }
}

impl Drop for StagedScreen {
    fn drop(&mut self) {
        if let Some(store) = self.store.upgrade() {
            let mut drafts = lock(&store.mac_drafts);
            if let Some(draft) = drafts.get(&self.device_id)
                && self.generation.ptr_eq(&Arc::downgrade(&draft.generation))
            {
                drafts.remove(&self.device_id);
            }
        }
    }
}

/// Manages saved reviews on disk and coordinates pending `request_review` calls.
pub struct ReviewStore {
    root: PathBuf,
    io_lock: Mutex<()>,
    selecting: Mutex<HashMap<uuid::Uuid, HashSet<String>>>,
    pending: Mutex<HashMap<String, PendingEntry>>,
    events: broadcast::Sender<ReviewEvent>,
    /// Only the most recently frozen screen on each device can still be live at submission.
    mac_drafts: Mutex<HashMap<String, MacDraft>>,
}

/// Marks a pending request as open for an answer again when dropped while armed, which is what
/// happens when the save that was answering it panics.
struct ReopenOnDrop<'a> {
    pending: &'a Mutex<HashMap<String, PendingEntry>>,
    request_id: &'a str,
    armed: bool,
}

impl Drop for ReopenOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Some(entry) = lock(self.pending).get_mut(self.request_id)
        {
            entry.answering = false;
        }
    }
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
            selecting: Mutex::new(HashMap::new()),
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

    pub(crate) fn begin_selection(&self) -> ReviewSelection<'_> {
        let id = uuid::Uuid::new_v4();
        lock(&self.selecting).insert(id, HashSet::new());
        ReviewSelection { store: self, id }
    }

    /// A replacement with the same ID must never inherit an unanswered request.
    pub(crate) fn withdraw_device(&self, device_id: &str) {
        let mut selecting = lock(&self.selecting);
        for retired in selecting.values_mut() {
            retired.insert(device_id.to_owned());
        }
        let mut pending = lock(&self.pending);
        let before = pending.len();
        pending.retain(|_, entry| {
            if entry.info.device_id != device_id {
                return true;
            }
            if let Some(reply) = entry.responder.take() {
                let _ = reply.send(ReviewHostOutcome::Cancelled);
            }
            false
        });
        if before != pending.len() {
            self.emit(ReviewEvent::PendingChanged);
        }
    }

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
                answering: false,
            },
        );
        self.emit(ReviewEvent::PendingChanged);
        rx
    }

    /// Removes a pending request once it has completed or been cancelled.
    pub fn clear_pending(&self, request_id: &str) -> bool {
        if lock(&self.pending).remove(request_id).is_some() {
            self.emit(ReviewEvent::PendingChanged);
            true
        } else {
            false
        }
    }

    /// Resolves a pending `request_review` call with `outcome` (e.g. from a paired browser).
    /// Returns `true` if a waiting request was answered.
    pub fn answer_pending(&self, request_id: &str, outcome: ReviewHostOutcome) -> bool {
        self.answer_pending_on(request_id, None, || Ok((outcome, ())))
            .is_ok()
    }

    // Recheck the request after any live capture. Only one reply can save a review
    // and publish its refs, and a failed save leaves the request open for a retry.
    // The lock is not held across the save: it writes images, and the requests are listed
    // and registered by other calls meanwhile.
    pub(crate) fn answer_pending_on<T>(
        &self,
        request_id: &str,
        device_id: Option<&str>,
        answer: impl FnOnce() -> Result<(ReviewHostOutcome, T), String>,
    ) -> Result<T, String> {
        {
            let mut pending = lock(&self.pending);
            let entry = pending
                .get_mut(request_id)
                .filter(|entry| device_id.is_none_or(|id| entry.info.device_id == id))
                .ok_or_else(|| "No matching pending review request.".to_owned())?;
            if entry.answering {
                return Err("This review request is already being answered.".to_owned());
            }
            entry.answering = true;
        }
        // A save that panics must not leave the request unanswerable for good.
        let mut reopen = ReopenOnDrop {
            pending: &self.pending,
            request_id,
            armed: true,
        };
        let answered = answer();
        let mut pending = lock(&self.pending);
        let (outcome, result) = match answered {
            Ok(answered) => answered,
            Err(error) => {
                if let Some(entry) = pending.get_mut(request_id) {
                    entry.answering = false;
                }
                reopen.armed = false;
                return Err(error);
            }
        };
        reopen.armed = false;
        // The request may have been withdrawn during the save. The review is saved either way.
        if let Some(mut entry) = pending.remove(request_id)
            && let Some(tx) = entry.responder.take()
        {
            let _ = tx.send(outcome);
        }
        drop(pending);
        self.emit(ReviewEvent::PendingChanged);
        Ok(result)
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
        self: &Arc<Self>,
        device_id: String,
        snapshot: ReviewSnapshot,
        elements: &[ElementAnchor],
    ) -> Option<StagedScreen> {
        if elements.is_empty() {
            self.discard_screen(&device_id);
            return None;
        }
        let generation = Arc::new(());
        let staged = StagedScreen {
            store: Arc::downgrade(self),
            device_id: device_id.clone(),
            generation: Arc::downgrade(&generation),
        };
        lock(&self.mac_drafts).insert(
            device_id,
            MacDraft {
                snapshot: Some(snapshot),
                elements: elements.to_vec(),
                generation,
            },
        );
        Some(staged)
    }

    #[cfg(test)]
    pub(crate) fn staged_screen_count(&self) -> usize {
        lock(&self.mac_drafts).len()
    }

    /// The Mac closed or replaced the draft without submitting its elements.
    pub fn discard_screen(&self, device_id: &str) {
        lock(&self.mac_drafts).remove(device_id);
    }

    /// Share only the screen the person submitted from the Mac. A refusal while the
    /// draft was being edited predates that decision. One during the save wins.
    fn save_from_mac(&self, id: Option<&str>, draft: ReviewDraft) -> Result<Review, String> {
        let device_id = draft.device_id.clone();
        let share = draft.context.include_elements
            && matches!(
                draft.outcome,
                ReviewOutcome::Submitted | ReviewOutcome::Approved
            );
        let pending = draft.screens.last().and_then(|screen| {
            let mut drafts = lock(&self.mac_drafts);
            let entry = drafts.get_mut(&device_id)?;
            // An excluded screen arrives from the Mac with its anchors stripped.
            let excluded = !draft.context.include_elements && screen.elements.is_empty();
            let matches = entry.elements.len() == screen.elements.len()
                && entry
                    .elements
                    .iter()
                    .zip(&screen.elements)
                    .all(|(a, b)| a.reference == b.reference && a.same_element(b));
            if matches || excluded {
                Some((entry.snapshot.take()?, entry.generation.clone()))
            } else {
                None
            }
        });
        let save = || match id {
            Some(id) => self.update_review(id, draft),
            None => self.save_review(draft),
        };
        let Some((snapshot, generation)) = pending else {
            return save();
        };
        let submission = share.then(|| snapshot.begin_submission());
        let result = save();
        let mut drafts = lock(&self.mac_drafts);
        if let Some(entry) = drafts.get_mut(&device_id)
            && Arc::ptr_eq(&entry.generation, &generation)
        {
            if result.is_err() {
                entry.snapshot = Some(snapshot);
            } else {
                drafts.remove(&device_id);
                drop(drafts);
                if let Some(submission) = submission {
                    snapshot.publish_submission(submission);
                }
            }
        }
        result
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
        let device = draft.device_id.clone();
        self.edit_review(id, Some(&device), None, |existing| {
            if existing.revision != draft.expected_revision
                || existing.device_kind != draft.device_kind
                || existing.device_generation != draft.device_generation
            {
                return Err(format!(
                    "Review {id} changed. Open it again before editing it."
                ));
            }
            Ok(draft)
        })
    }

    pub(crate) fn edit_review(
        &self,
        id: &str,
        device_id: Option<&str>,
        edit_token: Option<&str>,
        edit: impl FnOnce(&Review) -> Result<ReviewDraft, String>,
    ) -> Result<Review, String> {
        let _guard = lock(&self.io_lock);
        let existing = self.read_for_edit_locked(id, device_id, edit_token)?;
        let draft = edit(&existing)?;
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

        let mut images = ReviewImages::new(&dir, existing.as_ref());
        let timestamp = now_iso();
        let mut screens = Vec::with_capacity(draft.screens.len());
        let mut raw_pngs: HashMap<u32, (Vec<u8>, crate::model::Size)> = HashMap::new();

        for (idx, screen) in draft.screens.into_iter().enumerate() {
            let screen_index = (idx + 1) as u32;
            let image_file = if !screen.png_bytes.is_empty() {
                let file = images.write(format!("screen-{screen_index}"), &screen.png_bytes)?;
                raw_pngs.insert(screen_index, (screen.png_bytes, screen.size));
                file
            } else if let Some(previous) =
                existing.as_ref().and_then(|review| review.screens.get(idx))
            {
                let name = &previous.image_file;
                if !images.previous.contains(name) {
                    return Err(format!("Invalid image for screen {screen_index}."));
                }
                match std::fs::read(dir.join(name)) {
                    Ok(bytes) => {
                        raw_pngs.insert(screen_index, (bytes, screen.size));
                    }
                    // A failed capture can leave a named screen with no image.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(format!(
                            "Could not read the saved screen {screen_index}: {e}"
                        ));
                    }
                }
                name.clone()
            } else {
                format!("screen-{screen_index}.png")
            };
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

            if let Some((png, screen_size)) = raw_pngs.get(&screen_index) {
                // Removing anchors can shift the minimum-size crop. For an unchanged
                // mark on a private screen keep the exact area already shared.
                let crop = match prev_notes.get(&number) {
                    Some(prev)
                        if !draft.context.include_screenshot
                            && draft.context.include_crops
                            && !draft.context.include_elements
                            && prev.screen_index == screen_index
                            && prev.shapes == built.shapes =>
                    {
                        prev.crop_rect
                    }
                    _ => compute_crop_rect(&built, *screen_size),
                };
                if let Some(crop_rect) = crop {
                    built.crop_rect = Some(crop_rect);
                    if let Ok(crop_png) =
                        render_note_crop(png, *screen_size, &built, crop_rect, true)
                    {
                        built.crop_file = Some(images.write(format!("note-{number}"), &crop_png)?);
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
                screen.marked_image_file =
                    Some(images.write(format!("screen-{}-marked", screen.index), &marked)?);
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

        let mut review = Review {
            id,
            revision: None,
            device_generation: draft.device_generation,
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

        images.commit(&mut review)?;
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
        self.read_with(id, device_id, |review| review)
    }

    // The highest numbered directory can be reused after deletion. Keep the lock while
    // reading image files too, so they belong to the review we checked.
    pub(crate) fn read_with<T>(
        &self,
        id: &str,
        device_id: Option<&str>,
        read: impl FnOnce(Review) -> T,
    ) -> Option<T> {
        let _guard = lock(&self.io_lock);
        let review = if id.eq_ignore_ascii_case("latest") {
            self.load_all_locked(device_id, false).into_iter().next()?
        } else {
            self.read_locked(id, device_id).ok()?
        };
        Some(read(review))
    }

    fn read_locked(&self, id: &str, device_id: Option<&str>) -> Result<Review, String> {
        if !is_valid_review_id(id) {
            return Err(format!("Invalid review id \"{id}\"."));
        }
        read_review_json(&self.root.join(id))
            .ok()
            .filter(|review| device_id.is_none_or(|device| device == review.device_id))
            .ok_or_else(|| format!("Review \"{id}\" was not found."))
    }

    // Keep the version check and the resulting write under the same IO lock.
    fn read_for_edit_locked(
        &self,
        id: &str,
        device_id: Option<&str>,
        edit_token: Option<&str>,
    ) -> Result<Review, String> {
        let review = self.read_locked(id, device_id)?;
        if edit_token.is_some_and(|expected| expected != review.edit_token()) {
            return Err(format!(
                "Review {id} changed. Open it again before editing it."
            ));
        }
        Ok(review)
    }

    /// Read a local editor image while the selected record still owns the directory.
    pub fn editor_image(
        &self,
        id: &str,
        device_id: &str,
        edit_token: &str,
        filename: &str,
    ) -> Option<Vec<u8>> {
        let _guard = lock(&self.io_lock);
        let review = self
            .read_for_edit_locked(id, Some(device_id), Some(edit_token))
            .ok()?;
        if !image_names(&review).any(|name| name == filename) {
            return None;
        }
        std::fs::read(self.review_dir(id).join(filename)).ok()
    }

    /// Lists saved reviews, newest first.
    pub fn list(
        &self,
        device_id: Option<&str>,
        open_only: bool,
        limit: usize,
    ) -> Vec<ReviewSummary> {
        self.list_with(device_id, open_only, limit, |r| r.summary())
    }

    pub(crate) fn list_with(
        &self,
        device_id: Option<&str>,
        open_only: bool,
        limit: usize,
        summary: impl Fn(Review) -> ReviewSummary,
    ) -> Vec<ReviewSummary> {
        let _guard = lock(&self.io_lock);
        self.load_all_locked(device_id, open_only)
            .into_iter()
            .take(if limit == 0 { usize::MAX } else { limit })
            .map(summary)
            .collect()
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
        let review = self
            .get(review_id, None)
            .ok_or_else(|| format!("Review \"{review_id}\" was not found."))?;
        self.resolve_current(
            &review,
            note_number,
            summary,
            needs_user,
            resolved_by,
            after_png,
        )
    }

    pub(crate) fn resolve_current(
        &self,
        expected: &Review,
        note_number: u32,
        summary: String,
        needs_user: bool,
        resolved_by: Option<String>,
        after_png: Option<&[u8]>,
    ) -> Result<(Review, ReviewNote), String> {
        let _guard = lock(&self.io_lock);
        let review_id = expected.id.as_str();
        let dir = self.root.join(review_id);
        let mut review = self.read_locked(review_id, Some(&expected.device_id))?;
        if &review != expected {
            return Err(format!(
                "Review {review_id} changed. Read it again before resolving the note."
            ));
        }
        let note_pos = review
            .notes
            .iter()
            .position(|n| n.number == note_number)
            .ok_or_else(|| format!("Review {review_id} has no note #{note_number}."))?;

        let mut images = ReviewImages::new(&dir, Some(&review));
        let after_crop_file = if review.context.include_crops
            && !needs_user
            && let Some(png) = after_png
        {
            let message = || {
                "Could not save the after-crop. The note is still open. Retry, or save just \
                 the summary (--no-after, or capture_after: false)."
                    .to_owned()
            };
            let note = &review.notes[note_pos];
            let size = review
                .screens
                .iter()
                .find(|s| s.index == note.screen_index)
                .map(|s| s.size)
                .ok_or_else(message)?;
            let crop_rect = note
                .crop_rect
                .or_else(|| compute_crop_rect(note, size))
                .ok_or_else(message)?;
            let after_crop =
                render_note_crop(png, size, note, crop_rect, false).map_err(|_| message())?;
            Some(
                images
                    .write(format!("note-{note_number}-after"), &after_crop)
                    .map_err(|_| message())?,
            )
        } else {
            None
        };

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
        images.commit(&mut review)?;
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
        self.set_note_status_on(review_id, None, None, note_number, status, reopen_comment)
    }

    /// Apply an action to the selected device and version while holding the store lock.
    pub fn set_note_status_on(
        &self,
        review_id: &str,
        device_id: Option<&str>,
        edit_token: Option<&str>,
        note_number: u32,
        status: NoteStatus,
        reopen_comment: Option<String>,
    ) -> Result<Review, String> {
        let _guard = lock(&self.io_lock);
        let dir = self.root.join(review_id);
        let mut review = self.read_for_edit_locked(review_id, device_id, edit_token)?;
        let images = ReviewImages::new(&dir, Some(&review));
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
        images.commit(&mut review)?;
        drop(_guard);

        self.emit(ReviewEvent::NoteUpdated {
            review_id: review_id.to_owned(),
            note: note_number,
        });
        Ok(review)
    }

    /// Deletes a saved review and its image directory.
    pub fn delete(&self, review_id: &str) -> Result<(), String> {
        self.delete_on(review_id, None, None)
    }

    /// Delete only the record matching the supplied selection.
    pub fn delete_on(
        &self,
        review_id: &str,
        device_id: Option<&str>,
        edit_token: Option<&str>,
    ) -> Result<(), String> {
        if !is_valid_review_id(review_id) {
            return Err(format!("Invalid review id \"{review_id}\"."));
        }
        let _guard = lock(&self.io_lock);
        if device_id.is_some() || edit_token.is_some() {
            self.read_for_edit_locked(review_id, device_id, edit_token)?;
        }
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
        expected_revision: Option<String>,
        device_generation: Option<String>,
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
        expected_revision: payload.expected_revision,
        device_generation: payload.device_generation,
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

/// The metadata rename publishes the screen, markup and crops together. Never
/// overwrite a file the previous review still names. A failed save drops only
/// files created by that attempt, so the person can reopen or retry the edit.
struct ReviewImages<'a> {
    dir: &'a Path,
    previous: HashSet<String>,
    created: Vec<PathBuf>,
}

fn image_names(review: &Review) -> impl Iterator<Item = &str> {
    let screens = review
        .screens
        .iter()
        .flat_map(|s| [Some(s.image_file.as_str()), s.marked_image_file.as_deref()]);
    let crops = review.notes.iter().flat_map(|n| {
        [
            n.crop_file.as_deref(),
            n.resolution
                .as_ref()
                .and_then(|r| r.after_crop_file.as_deref()),
        ]
    });
    screens.chain(crops).flatten().filter(|name| {
        (name.starts_with("screen-") || name.starts_with("note-"))
            && name.ends_with(".png")
            && Path::new(name).file_name().and_then(|file| file.to_str()) == Some(*name)
    })
}

impl<'a> ReviewImages<'a> {
    fn new(dir: &'a Path, previous: Option<&Review>) -> Self {
        Self {
            dir,
            previous: previous
                .into_iter()
                .flat_map(image_names)
                .map(str::to_owned)
                .collect(),
            created: Vec::new(),
        }
    }

    fn write(&mut self, stem: String, bytes: &[u8]) -> Result<String, String> {
        use std::io::Write;

        let mut name = format!("{stem}.png");
        let path = self.dir.join(&name);
        if self.previous.contains(&name) || path.is_file() {
            if self.previous.contains(&name) && std::fs::read(&path).is_ok_and(|old| old == bytes) {
                return Ok(name);
            }
            name = format!("{stem}-{}.png", uuid::Uuid::new_v4().simple());
        }
        let path = self.dir.join(&name);
        let message = |e| format!("Could not write {name}: {e}");
        let mut file = std::fs::File::create_new(&path).map_err(message)?;
        self.created.push(path);
        file.write_all(bytes).map_err(message)?;
        Ok(name)
    }

    fn commit(mut self, review: &mut Review) -> Result<(), String> {
        write_review_json(self.dir, review)?;
        self.created.clear();
        let keep: HashSet<_> = image_names(review).collect();
        for name in &self.previous {
            if !keep.contains(name.as_str()) {
                let _ = std::fs::remove_file(self.dir.join(name));
            }
        }
        Ok(())
    }
}

impl Drop for ReviewImages<'_> {
    fn drop(&mut self) {
        for path in &self.created {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn write_review_json(dir: &Path, review: &mut Review) -> Result<(), String> {
    review.revision = Some(uuid::Uuid::new_v4().to_string());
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
        expected_revision: None,
        device_generation: None,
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
            expected_revision: None,
            device_generation: None,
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
                expected_revision: None,
                device_generation: None,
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
                    expected_revision: store.get("r1", None).unwrap().revision,
                    device_generation: None,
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
                    expected_revision: edited.revision.clone(),
                    device_generation: None,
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
                        expected_revision: None,
                        device_generation: None,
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

    #[test]
    fn a_slow_answer_does_not_block_the_list_of_pending_requests() {
        let store = Arc::new(ReviewStore::new(scratch("pending-lock")));
        let _reply = store.register_pending(&ReviewRequest {
            id: "ask".into(),
            client: None,
            device_id: "SIM-1".into(),
            device_name: "iPhone 17".into(),
            message: "Check".into(),
            created_at: std::time::SystemTime::now(),
        });
        let (saving, saving_rx) = std::sync::mpsc::channel();
        let (finish, finish_rx) = std::sync::mpsc::channel::<()>();
        let slow = {
            let store = store.clone();
            std::thread::spawn(move || {
                store.answer_pending_on("ask", Some("SIM-1"), || {
                    saving.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    Ok((ReviewHostOutcome::Approved, 7))
                })
            })
        };
        saving_rx.recv().unwrap();

        // While the save runs, other calls neither wait nor start a second reply.
        let (listed_tx, listed_rx) = std::sync::mpsc::channel();
        let lister = {
            let store = store.clone();
            std::thread::spawn(move || {
                let listed = store.pending(None).len();
                store.register_pending(&ReviewRequest {
                    id: "other".into(),
                    client: None,
                    device_id: "SIM-2".into(),
                    device_name: "iPad".into(),
                    message: "Check".into(),
                    created_at: std::time::SystemTime::now(),
                });
                listed_tx.send(listed).unwrap();
            })
        };
        let listed = listed_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("listing waited for the save");
        assert_eq!(listed, 1);
        lister.join().unwrap();
        assert!(
            store
                .answer_pending_on("ask", None, || Ok((ReviewHostOutcome::Declined, 8)))
                .is_err()
        );

        finish.send(()).unwrap();
        assert_eq!(slow.join().unwrap(), Ok(7));
        assert_eq!(store.pending(None).len(), 1);
    }

    #[test]
    fn a_review_saved_without_a_screenshot_can_still_be_edited() {
        let root = scratch("no-screen");
        let store = ReviewStore::new(root.clone());
        let mut draft = approved_draft(
            "SIM-1".into(),
            "Phone".into(),
            "simulator".into(),
            None,
            None,
        );
        draft.outcome = ReviewOutcome::Submitted;
        draft.screens.push(ReviewScreenDraft {
            title: None,
            bundle_id: None,
            size: Size::new(120.0, 120.0),
            scale: 1.0,
            png_bytes: vec![],
            elements: vec![],
        });
        let saved = store.save_review(draft.clone()).unwrap();
        let image = store
            .review_dir(&saved.id)
            .join(&saved.screens[0].image_file);
        assert!(!image.exists());
        draft.expected_revision.clone_from(&saved.revision);
        draft.prompt = Some("Please check the spacing".into());

        // A read error other than a missing file must leave the original intact.
        std::fs::create_dir(&image).unwrap();
        assert!(store.update_review(&saved.id, draft.clone()).is_err());
        assert_eq!(store.get(&saved.id, None).unwrap(), saved);
        std::fs::remove_dir(&image).unwrap();
        let edited = store.update_review(&saved.id, draft).unwrap();
        assert_eq!(edited.prompt.as_deref(), Some("Please check the spacing"));
        assert_eq!(edited.screens[0].image_file, saved.screens[0].image_file);
        assert_ne!(edited.revision, saved.revision);
        assert_eq!(store.get(&saved.id, None).unwrap(), edited);
        assert!(!image.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_edit_or_resolution_preserves_the_saved_images() {
        let root = scratch("failed-edit");
        let store = ReviewStore::new(root.clone());
        let mut draft = approved_draft(
            "SIM-1".into(),
            "Phone".into(),
            "simulator".into(),
            None,
            None,
        );
        draft.outcome = ReviewOutcome::Submitted;
        draft.screens.push(ReviewScreenDraft {
            title: None,
            bundle_id: None,
            size: Size::new(120.0, 120.0),
            scale: 1.0,
            png_bytes: png(120, 120, [20, 40, 80]),
            elements: vec![],
        });
        draft.notes.push(ReviewNoteDraft {
            number: 1,
            screen_index: 1,
            kind: NoteKind::Change,
            text: "Check margin".into(),
            shapes: vec![AnnotationShape::Rect {
                frame: Rect::new(10.0, 10.0, 40.0, 40.0),
                color: "#ff3b30".into(),
            }],
            elements: vec![],
            linked_notes: vec![],
            network: vec![],
        });
        let saved = store.save_review(draft.clone()).unwrap();
        let dir = store.review_dir(&saved.id);
        let resolve = |color| {
            store.resolve_note(
                &saved.id,
                1,
                "Updated".into(),
                false,
                None,
                Some(&png(120, 120, color)),
            )
        };
        let (original, _) = resolve([15, 35, 75]).unwrap();
        let images = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "png"))
                .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
                .collect::<HashMap<_, _>>()
        };
        let before = images();
        assert_eq!(before.len(), 4);
        // Fail after rendering, immediately before publishing new metadata.
        let obstruction = dir.join("review.json.tmp");
        std::fs::create_dir(&obstruction).unwrap();
        draft.expected_revision.clone_from(&original.revision);
        draft.screens[0].png_bytes = png(120, 120, [150, 75, 20]);
        assert!(store.update_review(&saved.id, draft.clone()).is_err());
        assert!(resolve([120, 80, 30]).is_err());
        assert_eq!(store.get(&saved.id, None).unwrap(), original);
        let after = images();
        let changed: Vec<_> = before
            .keys()
            .filter(|name| before.get(*name) != after.get(*name))
            .collect();
        assert!(changed.is_empty(), "failed save changed {changed:?}");
        assert_eq!(before.len(), after.len());
        std::fs::remove_dir(&obstruction).unwrap();
        let edited = store.update_review(&saved.id, draft.clone()).unwrap();
        let raw = &edited.screens[0].image_file;
        assert!(std::fs::read(dir.join(raw)).unwrap() == draft.screens[0].png_bytes);
        draft.screens[0].png_bytes.clear();
        draft.expected_revision = edited.revision;
        let reused = store.update_review(&saved.id, draft).unwrap();
        assert_eq!(reused.screens[0].image_file, *raw);
        let (resolved, _) = resolve([120, 80, 30]).unwrap();
        assert_eq!(store.get(&saved.id, None).unwrap(), resolved);
        assert_eq!(images().len(), 4);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_competing_answer_distinguishes_a_busy_request_only_on_its_device() {
        let store = ReviewStore::new(scratch("pending-competition"));
        let _reply = store.register_pending(&ReviewRequest {
            id: "ask".into(),
            client: None,
            device_id: "SIM-1".into(),
            device_name: "Test phone".into(),
            message: "Check".into(),
            created_at: std::time::SystemTime::now(),
        });
        let answer =
            |id| store.answer_pending_on("ask", Some(id), || Ok((ReviewHostOutcome::Declined, ())));
        let missing = Err("No matching pending review request.".to_owned());
        let failed: Result<(), String> = store.answer_pending_on("ask", Some("SIM-1"), || {
            assert_eq!(answer("SIM-2"), missing);
            assert_eq!(
                answer("SIM-1"),
                Err("This review request is already being answered.".to_owned())
            );
            Err("disk full".to_owned())
        });
        assert_eq!(failed, Err("disk full".to_owned()));
        assert_eq!(answer("SIM-1"), Ok(()));
        assert_eq!(answer("SIM-1"), missing);
    }

    #[test]
    fn a_failed_save_leaves_the_request_open_for_a_retry() {
        let store = ReviewStore::new(scratch("pending-retry"));
        let _reply = store.register_pending(&ReviewRequest {
            id: "ask".into(),
            client: None,
            device_id: "SIM-1".into(),
            device_name: "iPhone 17".into(),
            message: "Check".into(),
            created_at: std::time::SystemTime::now(),
        });
        let failed: Result<(), String> =
            store.answer_pending_on("ask", None, || Err("disk full".into()));
        assert_eq!(failed, Err("disk full".to_owned()));
        assert_eq!(store.pending(None).len(), 1);
        assert_eq!(
            store.answer_pending_on("ask", None, || Ok((ReviewHostOutcome::Approved, 1))),
            Ok(1)
        );
        assert!(store.pending(None).is_empty());
    }

    #[test]
    fn a_save_that_panics_leaves_the_request_open_for_a_retry() {
        let store = ReviewStore::new(scratch("pending-panic"));
        let _reply = store.register_pending(&ReviewRequest {
            id: "ask".into(),
            client: None,
            device_id: "SIM-1".into(),
            device_name: "iPhone 17".into(),
            message: "Check".into(),
            created_at: std::time::SystemTime::now(),
        });
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<(), String> =
                store.answer_pending_on("ask", None, || panic!("the crop could not be drawn"));
        }));
        assert!(panicked.is_err());
        assert_eq!(store.pending(None).len(), 1);
        assert_eq!(
            store.answer_pending_on("ask", None, || Ok((ReviewHostOutcome::Approved, 1))),
            Ok(1)
        );
        assert!(store.pending(None).is_empty());
    }
}
