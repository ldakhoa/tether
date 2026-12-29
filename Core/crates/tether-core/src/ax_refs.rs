//! Accessibility refs belong to one device and to whoever read them (see [`RefOwner`]), and are
//! never recycled by the host.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use serde::Serialize;
use serde_json::json;

use crate::model::{Point, Rect, UiElement};
use crate::review::store::StagedScreen;
use crate::review::{ElementAnchor, ReviewStore};
use crate::ui::{checked_state, format, is_interactive, role_key};

mod page;

pub(crate) use page::{Page, new_titles, page_change};

/// Each reader keeps its own refs, diff baseline and tap hints for the device. A review
/// submitted with elements gives its recipient a separate snapshot of the shared screen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RefOwner {
    /// The local agents: every MCP and command-line connection to this host, as one holder.
    Agents,
    /// A session pinned to a device by a lease (a fleet hub's agent), by its client's id.
    Lease(String),
    /// A person's own calls: a paired browser's, and a flow step it replays.
    Person,
}

/// Every device's refs, by owner.
#[derive(Default)]
pub(crate) struct RefStore(Mutex<Devices>);

// Also bound the cache when a device disappears outside the host, without a delete call.
const MAX_DEVICES: usize = 64;

#[derive(Default)]
struct Devices {
    entries: HashMap<String, DeviceRefs>,
    // A single watermark covers every removed ID. If any comes back, none of its old
    // refs can ever name a new element. No per-device tombstones are needed.
    retired: u64,
    clock: u64,
}

impl Devices {
    fn device(&mut self, id: &str) -> &mut DeviceRefs {
        if self.entries.len() >= MAX_DEVICES
            && !self.entries.contains_key(id)
            && let Some(victim) = self.eviction_victim()
        {
            self.remove(&victim);
        }
        self.clock += 1;
        let device = self
            .entries
            .entry(id.to_owned())
            .or_insert_with(|| DeviceRefs {
                issued: self.retired,
                ..DeviceRefs::default()
            });
        device.last_use = self.clock;
        device
    }

    /// The device to forget when the cache is full: the least recently used one nobody is
    /// relying on. If every device is in use, the least recently used of them, so the bound holds.
    fn eviction_victim(&self) -> Option<String> {
        let oldest = |entries: &mut dyn Iterator<Item = (&String, &DeviceRefs)>| {
            entries
                .min_by_key(|(_, device)| device.last_use)
                .map(|(id, _)| id.clone())
        };
        oldest(&mut self.entries.iter().filter(|(_, device)| !device.in_use()))
            .or_else(|| oldest(&mut self.entries.iter()))
    }

    fn remove(&mut self, id: &str) {
        if let Some(device) = self.entries.remove(id) {
            self.retired = self.retired.max(device.last_issued());
        }
    }

    // An expired call may still return numbered rows, but must never recreate a removed
    // entry, or allow a number in that reply to be issued again.
    fn detached<T>(&mut self, id: &str, read: impl FnOnce(&mut RefState) -> T) -> (T, RefState) {
        let device = self.entries.get_mut(id);
        let mut state = RefState {
            issued: device
                .as_deref()
                .map_or(self.retired, DeviceRefs::last_issued),
            ..RefState::default()
        };
        let result = read(&mut state);
        if let Some(device) = device {
            device.issued = state.issued;
        } else {
            self.retired = state.issued;
        }
        (result, state)
    }
}

#[derive(Default)]
struct DeviceRefs {
    last_use: u64,
    /// The shared review store may outlive both this device and its agent server.
    mac_draft: Option<crate::review::store::StagedScreen>,
    /// A device reset invalidates even drafts that have not been submitted yet.
    lifetime: Arc<()>,
    /// The highest ref number reserved for a draft or issued by an owner whose state is gone.
    issued: u64,
    owners: HashMap<RefOwner, RefState>,
}

impl DeviceRefs {
    /// Whether dropping this device would take something from someone who still holds it: a
    /// draft open in the Mac app, a call in flight (it keeps a weak reference to the lifetime of
    /// its refs) or an agent that holds the device under a lease.
    fn in_use(&self) -> bool {
        self.mac_draft.as_ref().is_some_and(StagedScreen::is_live)
            || Arc::weak_count(&self.lifetime) > 0
            || self.owners.iter().any(|(owner, state)| {
                matches!(owner, RefOwner::Lease(_)) || Arc::weak_count(&state.lifetime) > 0
            })
    }

    fn last_issued(&self) -> u64 {
        self.owners
            .values()
            .map(|state| state.issued)
            .fold(self.issued, u64::max)
    }

    /// The owner's state, empty if it has not read the device yet. Its numbering carries on from
    /// the last ref any owner was issued on the device, so a ref never comes to name an element
    /// other than the one it was issued for, and another owner's ref is stale to this one.
    fn state(&mut self, owner: &RefOwner) -> &mut RefState {
        let issued = self.last_issued();
        let state = self.owners.entry(owner.clone()).or_default();
        state.issued = issued;
        state
    }

    fn remove(&mut self, owner: &RefOwner) {
        if let Some(state) = self.owners.remove(owner) {
            self.issued = self.issued.max(state.issued);
        }
    }
}

tokio::task_local! {
    // The lifetime of one owner's refs when a call began, including every step of a run.
    // Forgetting, retiring or removing that state ends the lifetime for all calls in flight.
    static CALL_REFS: Weak<()>;
}

// Check under the store lock, so a refusal cannot slip between the check and the write.
fn expired() -> bool {
    CALL_REFS
        .try_with(|refs| refs.strong_count() == 0)
        .unwrap_or(false)
}

impl RefStore {
    pub(crate) async fn during_call<F: Future>(
        &self,
        device_id: &str,
        owner: &RefOwner,
        call: F,
    ) -> F::Output {
        CALL_REFS.scope(self.lifetime(device_id, owner), call).await
    }

    fn lifetime(&self, device_id: &str, owner: &RefOwner) -> Weak<()> {
        let mut devices = self.devices();
        Arc::downgrade(&devices.device(device_id).state(owner).lifetime)
    }

    fn devices(&self) -> MutexGuard<'_, Devices> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reserve unique numbers for a frozen review without changing any owner's live view.
    /// The snapshot becomes usable only if the review is saved with these elements.
    pub(crate) fn review(
        self: &Arc<Self>,
        device_id: &str,
        owner: &RefOwner,
        tree: UiElement,
    ) -> (ReviewSnapshot, Snapshot) {
        let mut devices = self.devices();
        let lifetime = if expired() {
            Weak::new()
        } else {
            Arc::downgrade(&devices.device(device_id).lifetime)
        };
        let (snapshot, state) = devices.detached(device_id, |state| {
            state.snapshot(tree, SnapshotFilter::default())
        });
        let review = ReviewSnapshot {
            store: Arc::downgrade(self),
            device_id: device_id.to_owned(),
            owner: owner.clone(),
            lifetime,
            state,
        };
        (review, snapshot)
    }

    /// Retires every owner's refs on the device: its screen changed under all of them.
    pub(crate) fn retire(&self, device_id: &str) {
        self.devices().remove(device_id);
    }

    /// Forgets everything `owner` read from the device, because the device's holder refused
    /// it: a person may have the device now, and what the owner's calls read from it since may
    /// be theirs. Nothing of it stays to be handed back later as a diff's baseline (what a diff
    /// lists as removed), a ref or a tap hint. Other owners keep what they read.
    pub(crate) fn forget(&self, device_id: &str, owner: &RefOwner) {
        if let Some(state) = self
            .devices()
            .entries
            .get_mut(device_id)
            .and_then(|device| device.owners.get_mut(owner))
        {
            state.forget();
        }
    }

    /// Forgets everything `owner` read from any device, and the owner with it: its lease ended.
    pub(crate) fn forget_everywhere(&self, owner: &RefOwner) {
        for device in self.devices().entries.values_mut() {
            device.remove(owner);
        }
    }
}

/// A frozen screen held by the reviewer. Its numbers are reserved, so another screen
/// cannot be mistaken for it, even if the person starts a new draft on the same device.
pub(crate) struct ReviewSnapshot {
    store: Weak<RefStore>,
    device_id: String,
    owner: RefOwner,
    lifetime: Weak<()>,
    state: RefState,
}

impl ReviewSnapshot {
    /// Register under the same lock as retirement, so a late freeze cannot put the
    /// draft back. The lock order is always refs, then drafts, never across disk I/O.
    pub(crate) fn stage(self, reviews: &Arc<ReviewStore>, elements: &[ElementAnchor]) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        let mut devices = store.devices();
        if self.lifetime.strong_count() == 0 {
            return;
        }
        let id = self.device_id.clone();
        let device = devices.device(&id);
        device.mac_draft = reviews.stage_screen(id, self, elements);
    }

    pub(crate) fn begin_submission(&self) -> Weak<()> {
        let Some(store) = self.store.upgrade() else {
            return Weak::new();
        };
        let mut devices = store.devices();
        if self.lifetime.strong_count() == 0 {
            return Weak::new();
        }
        Arc::downgrade(&devices.device(&self.device_id).state(&self.owner).lifetime)
    }

    pub(crate) fn publish_submission(self, submission: Weak<()>) {
        CALL_REFS.sync_scope(submission, || self.publish());
    }

    pub(crate) fn publish(self) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        let mut devices = store.devices();
        // A refusal, a device reset or the end of a lease wins over an in-flight save.
        if expired() || self.lifetime.strong_count() == 0 {
            return;
        }
        let state = devices.device(&self.device_id).state(&self.owner);
        *state = RefState {
            lifetime: state.lifetime.clone(),
            issued: state.issued,
            ..self.state
        };
    }
}

/// `owner`'s refs on every device, while the store is locked.
pub(crate) struct Refs<'a> {
    devices: MutexGuard<'a, Devices>,
    owner: &'a RefOwner,
}

impl Refs<'_> {
    /// The owner's state on the device, unless this call has lost access to it.
    pub(crate) fn get(&mut self, device_id: &str) -> Option<&RefState> {
        self.get_mut(device_id).map(|state| &*state)
    }

    /// [`Refs::get`], to change.
    pub(crate) fn get_mut(&mut self, device_id: &str) -> Option<&mut RefState> {
        if expired() {
            return None;
        }
        Some(self.devices.entries.get_mut(device_id)?.state(self.owner))
    }

    /// A quick call can still finish after another connection was refused. Give its reply
    /// fresh numbers, but leave no screen, live refs or tap hints for the next call.
    fn publish<T>(&mut self, device_id: &str, read: impl FnOnce(&mut RefState) -> T) -> T {
        if expired() {
            return self.devices.detached(device_id, read).0;
        }
        read(self.devices.device(device_id).state(self.owner))
    }

    pub(crate) fn snapshot(
        &mut self,
        device_id: &str,
        tree: UiElement,
        filter: SnapshotFilter,
    ) -> Snapshot {
        self.publish(device_id, |state| state.snapshot(tree, filter))
    }

    pub(crate) fn diff(&mut self, device_id: &str, tree: UiElement) -> UiDiff {
        self.publish(device_id, |state| state.diff(tree))
    }
}

pub(crate) fn lock<'a>(store: &'a RefStore, owner: &'a RefOwner) -> Refs<'a> {
    Refs {
        devices: store.devices(),
        owner,
    }
}

pub fn is_element_ref(text: &str) -> bool {
    text.strip_prefix("@e")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Exact spelling issued to a reader. Keep the more permissive token recognizer
/// separate so a malformed ref cannot quietly become a text selector.
pub(crate) fn ref_number(reference: &str) -> Option<u64> {
    reference
        .strip_prefix("@e")
        .and_then(|digits| digits.parse::<u64>().ok())
        .filter(|&id| id > 0 && ref_name(id) == reference)
}

fn ref_name(id: u64) -> String {
    format!("@e{id}")
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SnapshotFilter {
    pub include_offscreen: bool,
    pub interactive_only: bool,
}

#[derive(Serialize)]
pub(crate) struct Snapshot {
    pub(crate) screen: ScreenSize,
    pub(crate) elements: Vec<RefElement>,
    #[serde(rename = "pinchRef")]
    pub(crate) pinch_ref: bool,
    #[serde(rename = "checkedTap")]
    pub(crate) checked_tap: bool,
    #[serde(rename = "scrollSearch")]
    pub(crate) scroll_search: bool,
}

#[derive(Serialize)]
pub(crate) struct ScreenSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl Snapshot {
    pub fn text(&self) -> String {
        let _span = crate::trace::span("serialization");
        let mut lines = vec![format!(
            "Screen {}×{} points, origin top-left.",
            format::number(self.screen.width),
            format::number(self.screen.height)
        )];
        lines.extend(self.elements.iter().map(RefElement::text));
        lines.join("\n")
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct RefElement {
    #[serde(skip)]
    id: u64,
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) identifier: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) selected: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) focused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) secure: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) checked: Option<bool>,
    #[serde(serialize_with = "serialize_frame")]
    pub(crate) frame: Rect,
    #[serde(rename = "visibleFrame", skip_serializing_if = "Option::is_none")]
    pub(crate) visible_frame: Option<tether_reach::Frame>,
    #[serde(serialize_with = "serialize_point")]
    pub(crate) center: Point,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) offscreen: bool,
}

impl RefElement {
    fn new(id: u64, node: &Node<'_>) -> Self {
        let element = node.element;
        let visible = intersection(node.clip, element.frame);
        let clipped = element.frame.width - visible.width > 1e-6
            || element.frame.height - visible.height > 1e-6;
        let has = |name: &str| element.traits.iter().any(|item| item == name);
        let focused = has("focused");
        let secure = if node.role == "securetextfield" || has("secure") {
            Some(true)
        } else if focused && node.role == "textfield" && has("nonSecure") {
            Some(false)
        } else {
            None
        };
        Self {
            id,
            reference: ref_name(id),
            role: element.role.clone(),
            label: element.label.clone(),
            value: element.value.clone(),
            identifier: element.identifier.clone(),
            enabled: element.is_enabled,
            selected: has("selected"),
            focused,
            secure,
            checked: checked_state(element, &node.role),
            frame: element.frame,
            visible_frame: (!node.offscreen && clipped).then_some(tether_reach::Frame {
                x: visible.x,
                y: visible.y,
                width: visible.width,
                height: visible.height,
            }),
            center: element.center(),
            offscreen: node.offscreen,
        }
    }

    fn text(&self) -> String {
        self.described(true)
    }

    /// The element in words. With `placed`, as a snapshot lists it: under its ref and with its
    /// frame. Without, only what it says, for a screen nothing can act on any more.
    fn described(&self, placed: bool) -> String {
        let mut parts = Vec::new();
        if placed {
            parts.push(self.reference.clone());
        }
        parts.push(self.role.clone());
        if let Some(label) = &self.label {
            parts.push(format::q(label));
        }
        if let Some(value) = &self.value {
            parts.push(format!("value={}", format::q(value)));
        }
        if let Some(identifier) = &self.identifier {
            parts.push(format!("id={}", format::q(identifier)));
        }
        if placed {
            parts.push(format::frame(self.frame));
        }
        if !self.enabled {
            parts.push("disabled".into());
        }
        if self.selected {
            parts.push("selected".into());
        }
        if let Some(checked) = self.checked {
            parts.push(format!("checked={checked}"));
        }
        if self.offscreen {
            parts.push("offscreen".into());
        }
        // What only an element that can still be acted on has a use for.
        if placed {
            if self.focused {
                parts.push("focused".into());
            }
            if let Some(secure) = self.secure {
                parts.push(format!("secure={secure}"));
            }
            if let Some(visible) = self.visible_frame {
                let visible = Rect::new(visible.x, visible.y, visible.width, visible.height);
                parts.push(format!("visible={}", format::frame(visible)));
            }
        }
        parts.join(" ")
    }
}

/// What `tree` showed, an element with a label or a value per line as a snapshot lists it, but
/// without refs or frames: the text of a page the device has since left.
pub(crate) fn page_text(tree: &UiElement) -> String {
    Nodes::new(tree)
        .items
        .iter()
        .filter(|node| !node.offscreen)
        .map(|node| RefElement::new(0, node))
        .filter(|element| element.label.is_some() || element.value.is_some())
        .map(|element| element.described(false))
        .collect::<Vec<_>>()
        .join("\n")
}

fn serialize_frame<S: serde::Serializer>(frame: &Rect, serializer: S) -> Result<S::Ok, S::Error> {
    json!({"x": frame.x, "y": frame.y, "width": frame.width, "height": frame.height})
        .serialize(serializer)
}

fn serialize_point<S: serde::Serializer>(point: &Point, serializer: S) -> Result<S::Ok, S::Error> {
    json!({"x": point.x, "y": point.y}).serialize(serializer)
}

#[derive(Default, Serialize)]
pub(crate) struct UiDiff {
    added: Vec<RefElement>,
    removed: Vec<RefElement>,
    changed: Vec<ChangedElement>,
}

#[derive(Serialize)]
struct ChangedElement {
    #[serde(rename = "ref")]
    reference: String,
    before: RefElement,
    after: RefElement,
}

impl UiDiff {
    fn between(before: &[RefElement], after: &[RefElement]) -> Self {
        let earlier: HashMap<_, _> = before.iter().map(|element| (element.id, element)).collect();
        let present: HashSet<_> = after.iter().map(|element| element.id).collect();
        let mut diff = Self::default();
        for now in after {
            match earlier.get(&now.id) {
                None => diff.added.push(now.clone()),
                Some(was)
                    if was.label != now.label
                        || was.value != now.value
                        || was.selected != now.selected
                        || was.checked != now.checked
                        || was.enabled != now.enabled =>
                {
                    diff.changed.push(ChangedElement {
                        reference: now.reference.clone(),
                        before: (*was).clone(),
                        after: now.clone(),
                    });
                }
                _ => {}
            }
        }
        diff.removed
            .extend(before.iter().filter(|e| !present.contains(&e.id)).cloned());
        diff
    }

    pub fn text(&self) -> String {
        let _span = crate::trace::span("serialization");
        let mut lines = vec![format!(
            "+{} added, -{} removed, ~{} changed.",
            self.added.len(),
            self.removed.len(),
            self.changed.len()
        )];
        lines.extend(self.added.iter().map(|e| format!("+ {}", e.text())));
        lines.extend(self.removed.iter().map(|e| format!("- {}", e.text())));
        lines.extend(self.changed.iter().map(|e| format!("~ {}", e.after.text())));
        lines.join("\n")
    }
}

#[derive(Default)]
pub(crate) struct RefState {
    lifetime: Arc<()>,
    // Resolution advances the live view and retires refs, even when it refuses the tap.
    // Only a returned snapshot or diff advances the diff baseline.
    live: Option<UiElement>,
    ids: Vec<Option<u64>>,
    last: Option<Vec<RefElement>>,
    filter: SnapshotFilter,
    issued: u64,
    /// Whether `live` is the tree `last` was made from.
    published: bool,
    /// Refs retired because the screen changed while their element had look-alikes it could no
    /// longer be told apart from. They get their own explanation.
    look_alikes: HashSet<u64>,
}

impl RefState {
    /// Return a location, never old content. The caller has to check it against
    /// the frontmost live element. Web content can belong to another process.
    pub(crate) fn tap_hint(&self, query: &crate::ui::ElementQuery) -> Option<(Point, String)> {
        let tree = self.live.as_ref()?;
        let matches = crate::ui::matches(query, tree);
        let [only] = matches.as_slice() else {
            return None;
        };
        if !crate::ui::exact_target(query, only)
            || !only.children.is_empty()
            || !matches!(
                role_key(&only.role).as_str(),
                "button" | "switch" | "statictext" | "togglebutton"
            )
            || !tree.frame.contains(only.center())
            || crate::ui::contains_web_content(tree)
        {
            return None;
        }
        Some((only.center(), only.role.clone()))
    }

    /// The screen the latest snapshot showed, as its tree and in the text form of
    /// `describe_ui` with refs: right after a snapshot, the screen the agent was given. `None`
    /// before any snapshot, or once a ref lookup has moved the live view past it.
    pub(crate) fn latest_screen(&self) -> Option<(&UiElement, String)> {
        if !self.published {
            return None;
        }
        let (tree, elements) = (self.live.as_ref()?, self.last.as_ref()?);
        let mut lines = vec![format!(
            "Screen {}×{} points, origin top-left.",
            format::number(tree.frame.width),
            format::number(tree.frame.height)
        )];
        lines.extend(elements.iter().map(RefElement::text));
        Some((tree, lines.join("\n")))
    }

    /// Forgets every screen read so far. Refs keep their numbering, so one issued before never
    /// names an element read after.
    fn forget(&mut self) {
        *self = Self {
            filter: self.filter,
            issued: self.issued,
            ..Self::default()
        };
    }

    pub fn snapshot(&mut self, tree: UiElement, filter: SnapshotFilter) -> Snapshot {
        self.filter = filter;
        let snapshot = self.publish(tree);
        self.last = Some(snapshot.elements.clone());
        snapshot
    }

    pub fn track(&mut self, tree: &UiElement) {
        if self.last.is_some() && self.live.as_ref() != Some(tree) {
            self.observe(tree, &Nodes::new(tree));
            self.live = Some(tree.clone());
            self.published = false;
        }
    }

    pub fn diff(&mut self, tree: UiElement) -> UiDiff {
        let snapshot = self.publish(tree);
        let diff = UiDiff::between(self.last.as_deref().unwrap_or_default(), &snapshot.elements);
        self.last = Some(snapshot.elements);
        diff
    }

    fn publish(&mut self, tree: UiElement) -> Snapshot {
        let nodes = Nodes::new(&tree);
        self.observe(&tree, &nodes);
        let mut elements = Vec::new();
        for (node, id) in nodes.items.iter().zip(&mut self.ids) {
            if (node.offscreen && !self.filter.include_offscreen)
                || (self.filter.interactive_only && !is_interactive(node.element))
            {
                continue;
            }
            let id = *id.get_or_insert_with(|| {
                self.issued += 1;
                self.issued
            });
            elements.push(RefElement::new(id, node));
        }
        let screen = nodes.screen;
        self.live = Some(tree);
        self.published = true;
        Snapshot {
            pinch_ref: true,
            checked_tap: true,
            scroll_search: true,
            screen: ScreenSize {
                width: screen.width,
                height: screen.height,
            },
            elements,
        }
    }

    pub fn check(&self, reference: &str) -> Result<u64, RefError> {
        if self.last.is_none() {
            // Refs were issued on the device, but none of them to this owner since it last
            // read: they were another owner's, or forgotten when its holder refused it.
            return Err(if self.issued == 0 {
                RefError::NoSnapshot
            } else {
                RefError::Forgotten
            });
        }
        let id = ref_number(reference)
            .filter(|&id| id <= self.issued)
            .ok_or(RefError::Unknown)?;
        if !self.ids.contains(&Some(id)) {
            return Err(self.retired(id));
        }
        Ok(id)
    }

    pub fn resolve<'a>(
        &mut self,
        id: u64,
        tree: &'a UiElement,
    ) -> Result<LiveTarget<'a>, RefError> {
        let nodes = Nodes::new(tree);
        self.observe(tree, &nodes);
        let target = self
            .ids
            .iter()
            .position(|current| *current == Some(id))
            .map(|index| {
                let node = &nodes.items[index];
                if node.offscreen {
                    return Err(RefError::Offscreen);
                }
                Ok(LiveTarget {
                    element: node.element,
                    clip: node.clip,
                    previous: self
                        .last
                        .as_ref()
                        .and_then(|rows| rows.iter().find(|row| row.id == id))
                        .map(|row| row.frame),
                })
            });
        if self.live.as_ref() != Some(tree) {
            self.live = Some(tree.clone());
            self.published = false;
        }
        target.unwrap_or_else(|| Err(self.retired(id)))
    }

    fn retired(&self, id: u64) -> RefError {
        if self.look_alikes.contains(&id) {
            RefError::LookAlike
        } else {
            RefError::Stale
        }
    }

    /// The element a ref names in a tree that may lack other processes' elements. Nothing is
    /// retired: such a tree says nothing about what it lacks.
    pub fn locate<'a>(&self, id: u64, tree: &'a UiElement) -> Option<&'a UiElement> {
        let mut now = Self {
            live: self.live.clone(),
            ids: self.ids.clone(),
            ..Self::default()
        };
        now.resolve(id, tree).ok().map(|target| target.element)
    }

    fn observe(&mut self, tree: &UiElement, after: &Nodes<'_>) {
        let before = self.live.as_ref();
        if before == Some(tree) {
            return;
        }
        let mut ids = vec![None; after.items.len()];
        if let Some(before) = before {
            let earlier = Nodes::new(before);
            let pairs = earlier.pair_with(after);
            if !earlier.replaced_by(after, &pairs) {
                for (old, new) in pairs.into_iter().enumerate() {
                    match (new, self.ids[old]) {
                        (Some(new), id) => ids[new] = id,
                        (None, Some(id)) if earlier.has_look_alike_in(old, after) => {
                            self.look_alikes.insert(id);
                        }
                        _ => {}
                    }
                }
            }
        }
        self.ids = ids;
    }
}

pub(crate) struct LiveTarget<'a> {
    pub element: &'a UiElement,
    pub clip: Rect,
    pub previous: Option<Rect>,
}

pub(crate) fn clipped_elements(tree: &UiElement) -> impl Iterator<Item = (&UiElement, Rect)> {
    Nodes::new(tree)
        .items
        .into_iter()
        .map(|node| (node.element, node.clip))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RefError {
    NoSnapshot,
    /// Refs were issued on the device, but the caller has none: they were another holder's, or
    /// the caller's were forgotten when its holder refused it (see [`RefStore::forget`]).
    Forgotten,
    Unknown,
    Stale,
    /// Stale, and the element has look-alikes on the screen that it can no longer be told
    /// apart from.
    LookAlike,
    Offscreen,
}

impl RefError {
    pub fn message(&self, reference: &str) -> String {
        match self {
            Self::NoSnapshot => "no_snapshot: Call describe_ui with refs enabled first.".into(),
            Self::Forgotten => format!(
                "stale_ref: {reference} was issued before the device changed hands. Call describe_ui with refs enabled to read the screen again."
            ),
            Self::Unknown => format!("unknown_ref: {reference} was never issued on this device."),
            Self::Stale => format!(
                "stale_ref: {reference} no longer identifies the same element. Call describe_ui with refs enabled for the current screen."
            ),
            Self::LookAlike => format!(
                "stale_ref: {reference} was one of several elements that look the same, and the screen changed in a way that no longer tells which one it was. Call describe_ui with refs enabled and use the new ref before the screen changes again; if it keeps changing, tap at x and y from the element's frame."
            ),
            Self::Offscreen => format!(
                "offscreen: {reference} is outside the visible area. Scroll it into view first."
            ),
        }
    }
}

type Name<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

struct Node<'a> {
    element: &'a UiElement,
    clip: Rect,
    role: String,
    label: Option<&'a str>,
    value: Option<&'a str>,
    identifier: Option<&'a str>,
    mutable_value: bool,
    heading: bool,
    scope: usize,
    enclosing_heading: Option<usize>,
    named_parent: Option<usize>,
    offscreen: bool,
    /// Part of the on-screen keyboard.
    in_keyboard: bool,
    /// How many ancestors stand between the element and the root.
    depth: usize,
}

impl Node<'_> {
    fn name(&self) -> Option<Name<'_>> {
        // Unlabelled time wheels are siblings whose only accessible names are
        // the selected rows. Retire the ref when its row or column changes.
        let value = self
            .value
            .filter(|_| !self.mutable_value || self.anonymous_wheel());
        (self.label.is_some() || value.is_some() || self.mutable_value)
            .then_some((&self.role, self.label, value))
    }

    fn anonymous_wheel(&self) -> bool {
        self.role == "pickerwheel" && self.label.is_none() && self.identifier.is_none()
    }

    fn system_clock(&self) -> bool {
        self.role == "statictext"
            && !self.heading
            && self.element.traits.iter().any(|s| s == "systemClock")
    }

    fn is_content(&self) -> bool {
        self.heading
            || (!self.mutable_value
                && matches!(
                    self.role.as_str(),
                    "statictext"
                        | "text"
                        | "cell"
                        | "row"
                        | "tablerow"
                        | "outlinerow"
                        | "card"
                        | "group"
                        | "other"
                        | "genericelement"
                        | "image"
                ))
    }
}

/// The node order is the tree's preorder. Scope 0 is the display. Each scroll container gives
/// its descendants a separate scope and clips their tappable centers to its own viewport.
struct Nodes<'a> {
    items: Vec<Node<'a>>,
    screen: Rect,
    app: (Option<&'a str>, Option<&'a str>),
}

#[derive(Clone, Copy)]
struct Context {
    scope: usize,
    clip: Rect,
    parent: Option<usize>,
    in_navigation: bool,
    in_keyboard: bool,
    depth: usize,
}

fn nonempty(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|text| !text.is_empty())
}

impl<'a> Nodes<'a> {
    fn new(root: &'a UiElement) -> Self {
        let mut nodes = Self {
            items: Vec::new(),
            screen: root.frame,
            app: (nonempty(&root.identifier), nonempty(&root.label)),
        };
        let mut headings = vec![None];
        let context = Context {
            scope: 0,
            clip: root.frame,
            parent: None,
            in_navigation: false,
            in_keyboard: false,
            depth: 0,
        };
        for child in &root.children {
            nodes.visit(child, context, &mut headings);
        }
        nodes
    }

    fn visit(
        &mut self,
        element: &'a UiElement,
        context: Context,
        headings: &mut Vec<Option<usize>>,
    ) {
        let role = role_key(&element.role);
        let traits: Vec<_> = element.traits.iter().map(|t| role_key(t)).collect();
        let has_role = |roles: &[&str]| {
            roles.contains(&role.as_str()) || traits.iter().any(|t| roles.contains(&t.as_str()))
        };
        let mutable_value = has_role(&[
            "textfield",
            "securetextfield",
            "searchfield",
            "searchtextfield",
            "textview",
            "textarea",
            "edittext",
            "switch",
            "toggle",
            "checkbox",
            "checkable",
            "radiobutton",
            "slider",
            "stepper",
            "picker",
            "pickerwheel",
            "adjustable",
        ]);
        let navigation = role == "navigationbar";
        let keyboard = context.in_keyboard || role == "keyboard";
        let heading = navigation
            || has_role(&["heading", "header"])
            || (context.in_navigation && matches!(role.as_str(), "statictext" | "text"));
        let scroll = has_role(SCROLL_ROLES);
        let frame = element.frame;
        let label = nonempty(&element.label);
        let identifier = nonempty(&element.identifier);
        let index = self.items.len();
        self.items.push(Node {
            element,
            clip: context.clip,
            role,
            label,
            value: nonempty(&element.value),
            identifier,
            mutable_value,
            heading,
            scope: context.scope,
            enclosing_heading: headings[context.scope],
            named_parent: context.parent,
            offscreen: !has_area(frame) || !context.clip.contains(element.center()),
            in_keyboard: keyboard,
            depth: context.depth,
        });
        if heading && self.items[index].name().is_some() {
            headings[context.scope] = Some(index);
        }
        let mut next = Context {
            parent: if self.items[index].name().is_some() || identifier.is_some() {
                Some(index)
            } else {
                context.parent
            },
            in_navigation: context.in_navigation || navigation,
            in_keyboard: self.items[index].in_keyboard,
            depth: context.depth + 1,
            ..context
        };
        if scroll {
            next.scope = headings.len();
            headings.push(headings[context.scope]);
            if has_area(frame) {
                next.clip = intersection(context.clip, frame);
            }
        }
        for child in &element.children {
            self.visit(child, next, headings);
        }
    }

    fn has_unique_identity(&self, index: usize) -> bool {
        let node = &self.items[index];
        node.identifier.is_some_and(|id| {
            self.items
                .iter()
                .filter(|n| n.identifier == Some(id))
                .count()
                == 1
        }) || node
            .name()
            .is_some_and(|name| self.items.iter().filter(|n| n.name() == Some(name)).count() == 1)
    }

    /// Whether the element at `index` lacks a unique identity here and `after` still shows an
    /// element that looks the same.
    fn has_look_alike_in(&self, index: usize, after: &Self) -> bool {
        let node = &self.items[index];
        !self.has_unique_identity(index)
            && (node.name().is_some() || node.identifier.is_some())
            && after.items.iter().any(|other| {
                other.role == node.role
                    && other.identifier == node.identifier
                    && other.name() == node.name()
            })
    }

    fn pair_with(&self, after: &Self) -> Vec<Option<usize>> {
        let ids = unique_indices(after.items.iter().map(|node| node.identifier));
        let names = unique_indices(after.items.iter().map(Node::name));
        let earlier_ids = unique_indices(self.items.iter().map(|node| node.identifier));
        let earlier_names = unique_indices(self.items.iter().map(Node::name));
        let mut by_id = vec![false; self.items.len()];
        let mut pairs: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(old, node)| {
                if let Some(id) = node.identifier
                    && earlier_ids.get(id) == Some(&Some(old))
                    && let Some(Some(new)) = ids.get(id)
                {
                    let candidate = &after.items[*new];
                    if candidate.role == node.role
                        && (!node.is_content() || node.name() == candidate.name())
                    {
                        by_id[old] = true;
                        return Some(*new);
                    }
                }
                let name = node.name()?;
                let &Some(new) = names.get(&name)? else {
                    return None;
                };
                (earlier_names.get(&name) == Some(&Some(old))
                    && node.identifier == after.items[new].identifier
                    && (!node.anonymous_wheel()
                        || node.element.frame == after.items[new].element.frame))
                    .then_some(new)
            })
            .collect();

        // A unique name needs a surviving heading, parent or neighbor. For a neighbor, the
        // pair must still be in the same order and move by the same amount as the element.
        let candidates = pairs.clone();
        let mut previous = HashMap::new();
        let before_neighbors: Vec<_> = self
            .items
            .iter()
            .zip(&candidates)
            .enumerate()
            .map(|(index, (node, pair))| {
                let neighbor = previous.get(&node.scope).copied();
                if pair.is_some() {
                    previous.insert(node.scope, index);
                }
                neighbor
            })
            .collect();
        let mut following = HashMap::new();
        for old in (0..pairs.len()).rev() {
            let Some(new) = candidates[old] else { continue };
            let a = &self.items[old];
            let b = &after.items[new];
            let next = following.insert(a.scope, old);
            if by_id[old] {
                continue;
            }
            let named_parent = self.context(a.named_parent);
            let heading = self.context(a.enclosing_heading);
            let next_heading = after.context(b.enclosing_heading);
            let surviving_neighbor =
                [before_neighbors[old], next]
                    .into_iter()
                    .flatten()
                    .any(|neighbor| {
                        let other_new = candidates[neighbor].expect("paired neighbor");
                        let other = &after.items[other_new];
                        other.scope == b.scope
                            && old.cmp(&neighbor) == new.cmp(&other_new)
                            && near(delta(a, b), delta(&self.items[neighbor], other))
                    });
            if a.scope != b.scope
                || named_parent != after.context(b.named_parent)
                || (heading.is_some() && next_heading.is_some() && heading != next_heading)
                || !(named_parent.is_some()
                    || (heading.is_some() && heading == next_heading)
                    || surviving_neighbor
                    || (self.items.len() == 1 && after.items.len() == 1))
            {
                pairs[old] = None;
            }
        }
        self.pair_runs(after, &mut pairs);
        pairs
    }

    /// Pairs the elements that the rules above cannot, such as an "Edit" button on every card
    /// of a list, by their place among their neighbours. Two consecutive paired elements (or a
    /// paired element and the end of the screen) bound a run. The run pairs element for element
    /// only when both trees hold exactly the same elements between those bounds, at the same
    /// depths, and each element moved by the same amount as the paired element before it. So
    /// a look-alike added or removed in the run, rows reordered across it, or a scroll that
    /// moves the run but not the element before it leave the run unpaired, never paired with a
    /// look-alike. Nothing before the first paired element is paired this way: what follows it
    /// is unbounded on the side that would tell look-alikes apart.
    fn pair_runs(&self, after: &Self, pairs: &mut [Option<usize>]) {
        let taken: HashSet<_> = pairs.iter().flatten().copied().collect();
        let bounds: Vec<_> = (0..pairs.len())
            .filter_map(|old| Some((old, pairs[old]?)))
            .collect();
        for (k, &(start, new_start)) in bounds.iter().enumerate() {
            let (old_end, new_end) = bounds
                .get(k + 1)
                .copied()
                .unwrap_or((self.items.len(), after.items.len()));
            // Bounds that changed order hold nothing in between that can be trusted.
            if new_end <= new_start {
                continue;
            }
            let (old_run, new_run) = (start + 1..old_end, new_start + 1..new_end);
            if old_run.is_empty() || old_run.len() != new_run.len() {
                continue;
            }
            let (a, b) = (&self.items[start], &after.items[new_start]);
            let shift = delta(a, b);
            let depth =
                |node: &Node<'_>, anchor: &Node<'_>| node.depth as isize - anchor.depth as isize;
            let same = old_run.clone().zip(new_run.clone()).all(|(old, new)| {
                let (x, y) = (&self.items[old], &after.items[new]);
                !taken.contains(&new)
                    && x.role == y.role
                    && x.identifier == y.identifier
                    && x.name() == y.name()
                    && depth(x, a) == depth(y, b)
                    && (x.scope == a.scope) == (y.scope == b.scope)
            });
            if !same {
                continue;
            }
            for (old, new) in old_run.zip(new_run) {
                let unique = self.has_unique_identity(old) && after.has_unique_identity(new);
                if !unique && near(delta(&self.items[old], &after.items[new]), shift) {
                    pairs[old] = Some(new);
                }
            }
        }
    }

    fn context(&self, index: Option<usize>) -> Option<(Option<&str>, Option<Name<'_>>)> {
        let node = &self.items[index?];
        Some((node.identifier, node.name()))
    }

    fn replaced_by(&self, after: &Self, pairs: &[Option<usize>]) -> bool {
        if self.app != after.app {
            return true;
        }
        let titles = self.titles();
        let new_titles = after.titles();
        if titles.difference(&new_titles).next().is_some()
            && new_titles.difference(&titles).next().is_some()
        {
            return true;
        }

        let shifts = self.scroll_offsets(after, pairs);
        let survived: HashSet<_> = pairs.iter().flatten().copied().collect();
        self.items.iter().zip(pairs).any(|(old, pair)| {
            if old.offscreen || !old.is_content() || old.name().is_none() || pair.is_some() {
                return false;
            }
            let frame = old.element.frame;
            let shift = shifts.get(&old.scope).copied().unwrap_or_default();
            let position = Point::new(frame.x + shift.x, frame.y + shift.y);
            after.items.iter().enumerate().any(|(i, new)| {
                !survived.contains(&i)
                    && !new.offscreen
                    && new.is_content()
                    && new.name().is_some()
                    && new.name() != old.name()
                    && new.scope == old.scope
                    && new.role == old.role
                    // A new system time retires the clock's own ref, not the
                    // rest of the screen. The leaf still participates in diffs.
                    && !(old.system_clock() && new.system_clock())
                    && (near(
                        position,
                        Point::new(new.element.frame.x, new.element.frame.y),
                    ) || near(shift, center_delta(old, new)))
            })
        })
    }

    fn titles(&self) -> HashSet<Name<'_>> {
        self.items
            .iter()
            .filter(|node| node.heading && node.scope == 0 && !node.offscreen)
            .filter_map(Node::name)
            .collect()
    }

    fn scroll_offsets(&self, after: &Self, pairs: &[Option<usize>]) -> HashMap<usize, Point> {
        let mut votes = HashMap::<_, HashSet<_>>::new();
        for (old, new) in self.items.iter().zip(pairs) {
            let Some(new) = new.map(|index| &after.items[index]) else {
                continue;
            };
            let offset = delta(old, new);
            if old.scope != new.scope
                || old.heading
                || old.name().is_none()
                || old.name() != new.name()
                || near(offset, Point::default())
            {
                continue;
            }
            let frame = old.element.frame;
            votes
                .entry((old.scope, rounded(offset)))
                .or_default()
                .insert(rounded(Point::new(frame.x, frame.y)));
        }
        let mut best = HashMap::<_, (usize, Option<Point>)>::new();
        for ((scope, (x, y)), positions) in votes {
            let count = positions.len();
            if count < 2 {
                continue;
            }
            let (highest, shift) = best.entry(scope).or_default();
            if count > *highest {
                *highest = count;
                *shift = Some(Point::new(x as f64, y as f64));
            } else if count == *highest {
                *shift = None;
            }
        }
        best.into_iter()
            .filter_map(|(scope, (_, shift))| Some((scope, shift?)))
            .collect()
    }
}

fn unique_indices<K: std::hash::Hash + Eq>(
    keys: impl Iterator<Item = Option<K>>,
) -> HashMap<K, Option<usize>> {
    let mut indices = HashMap::new();
    for (i, key) in keys.enumerate() {
        if let Some(key) = key {
            indices
                .entry(key)
                .and_modify(|index| *index = None)
                .or_insert(Some(i));
        }
    }
    indices
}

pub(crate) const SCROLL_ROLES: &[&str] = &[
    "scrollarea",
    "scrollable",
    "scrollview",
    "horizontalscrollview",
    "list",
    "listview",
    "table",
    "collectionview",
    "recyclerview",
    "webarea",
    "webview",
];

fn has_area(frame: Rect) -> bool {
    frame.width > 0.0 && frame.height > 0.0
}

pub(crate) fn intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

fn delta(old: &Node<'_>, new: &Node<'_>) -> Point {
    Point::new(
        new.element.frame.x - old.element.frame.x,
        new.element.frame.y - old.element.frame.y,
    )
}

fn center_delta(old: &Node<'_>, new: &Node<'_>) -> Point {
    let from = old.element.center();
    let to = new.element.center();
    Point::new(to.x - from.x, to.y - from.y)
}

fn near(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= 3.0 && (a.y - b.y).abs() <= 3.0
}

fn rounded(point: Point) -> (i64, i64) {
    (point.x.round() as i64, point.y.round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(elements: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 300.0, 500.0)).children(elements)
    }

    fn element(role: &str, label: &str, y: f64) -> UiElement {
        UiElement::new(role, Rect::new(20.0, y, 120.0, 20.0)).label(label)
    }

    fn snapshot(state: &mut RefState, tree: UiElement) -> Snapshot {
        state.snapshot(tree, SnapshotFilter::default())
    }

    fn refs(output: &Snapshot) -> Vec<&str> {
        output
            .elements
            .iter()
            .map(|e| e.reference.as_str())
            .collect()
    }

    fn resolve(state: &mut RefState, name: &str, tree: UiElement) -> Result<Point, RefError> {
        state
            .resolve(state.check(name)?, &tree)
            .map(|target| target.element.center())
    }

    fn test_host() -> Arc<crate::tools::ToolHost> {
        use crate::device::DeviceRegistry;
        use crate::host::{ApprovalDecision, FixedApprovals, NoObserver};
        use crate::testing::FakeBackend;

        let mut host = crate::tools::ToolHost::new(
            DeviceRegistry::new(vec![Arc::new(FakeBackend::new())]),
            Arc::new(FixedApprovals(ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        );
        let root = std::env::temp_dir().join(format!("tether-reviews-{}", uuid::Uuid::new_v4()));
        host.reviews = Arc::new(ReviewStore::new(root));
        Arc::new(host)
    }

    #[tokio::test(start_paused = true)]
    async fn temporary_deletion_drops_every_owners_screen_and_the_mac_draft() {
        use crate::host::AgentClient;
        use crate::tools::ToolSession;

        let host = test_host();
        let refs = &host.ax_refs;
        let tree = screen(vec![element("Button", "Live", 40.)]);
        let local = RefOwner::Agents;
        let kept = lock(refs, &local).snapshot("kept", tree.clone(), Default::default());
        for n in 1..=256 {
            let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
            let args = json!({"name":"TetherTest-Temp", "model":"iPhone 17", "temporary":true});
            session
                .call("create_simulator", args.as_object().unwrap())
                .await
                .unwrap();
            let id = format!("FAKE-CREATED-{n}");
            for owner in [&local, &RefOwner::Person, &RefOwner::Lease("test".into())] {
                lock(refs, owner).snapshot(&id, tree.clone(), Default::default());
            }
            host.snapshot_review_elements(&id, tree.clone());
            assert_eq!(host.reviews.staged_screen_count(), 1);
            if n % 2 == 0 {
                let args = json!({"device":id});
                session
                    .call("delete_simulator", args.as_object().unwrap())
                    .await
                    .unwrap();
                assert!(session.close().await.is_empty());
            } else {
                assert_eq!(session.close().await, [id]);
            }
            assert_eq!(host.reviews.staged_screen_count(), 0);
            assert_eq!(refs.devices().entries.len(), 1);
            assert!(
                lock(refs, &local)
                    .get("kept")
                    .unwrap()
                    .check(&kept.elements[0].reference)
                    .is_ok()
            );
        }
    }

    #[test]
    fn pressure_bounds_unknown_disappearances_and_keeps_a_frequently_read_device() {
        let host = test_host();
        let refs = &host.ax_refs;
        let owner = RefOwner::Agents;
        let tree = screen(vec![element("Button", "Live", 40.)]);
        let read = |id: &str| lock(refs, &owner).snapshot(id, tree.clone(), Default::default());
        let old = read("gone");
        let draft = host.snapshot_review_elements("gone", tree.clone());
        let kept = read("kept");
        for n in 0..(4 * MAX_DEVICES) {
            let id = format!("temporary-{n}");
            read(&id);
            host.snapshot_review_elements(&id, tree.clone());
            host.snapshot_review_elements("kept", tree.clone());
            assert_eq!(refs.devices().entries.len(), (n + 3).min(MAX_DEVICES));
            assert_eq!(host.reviews.staged_screen_count(), (n + 3).min(MAX_DEVICES));
            assert_eq!(
                kept.elements[0].reference,
                read("kept").elements[0].reference
            );
        }
        {
            let devices = refs.devices();
            assert!(!devices.entries.contains_key("gone"));
            let kept = &devices.entries["kept"];
            assert_eq!(kept.owners.len(), 1);
            assert_eq!(kept.owners[&owner].last.as_ref().unwrap().len(), 1);
        }
        let fresh = read("gone");
        let mut guard = lock(refs, &owner);
        let state = guard.get("gone").unwrap();
        for stale in [
            &old.elements[0].reference,
            draft[0].reference.as_ref().unwrap(),
        ] {
            assert_eq!(state.check(stale), Err(RefError::Stale));
        }
        state.check(&fresh.elements[0].reference).unwrap();
    }

    #[tokio::test]
    async fn a_sweep_of_other_devices_keeps_the_ones_still_in_use() {
        let host = test_host();
        let refs = &host.ax_refs;
        let owner = RefOwner::Agents;
        let lease = RefOwner::Lease("hub".into());
        let tree = screen(vec![element("Button", "Live", 40.)]);
        let anchors = host.snapshot_review_elements("drafted", tree.clone());
        lock(refs, &lease).snapshot("leased", tree.clone(), Default::default());
        let sweep = |range: std::ops::Range<usize>| {
            for n in range {
                lock(refs, &owner).snapshot(
                    &format!("sweep-{n}"),
                    tree.clone(),
                    Default::default(),
                );
                assert!(refs.devices().entries.len() <= MAX_DEVICES);
            }
        };
        refs.during_call("busy", &owner, async {
            lock(refs, &owner).snapshot("busy", tree.clone(), Default::default());
            sweep(0..2 * MAX_DEVICES);
            let devices = refs.devices();
            for id in ["drafted", "leased", "busy"] {
                assert!(devices.entries.contains_key(id), "{id} was evicted");
            }
        })
        .await;
        assert_eq!(host.reviews.staged_screen_count(), 1);

        // Submitting the draft still publishes its refs.
        let draft = json!({
            "deviceId":"drafted","deviceName":"Test iPhone","deviceKind":"simulator",
            "context":{"includeElements":true},
            "screens":[{"size":{"width":300,"height":500},"elements":anchors}],
        });
        host.reviews
            .save_review_json(&draft.to_string(), vec![])
            .unwrap();
        assert!(
            lock(refs, &owner)
                .get("drafted")
                .unwrap()
                .latest_screen()
                .is_some()
        );

        // A submitted draft and a finished call are evicted like any other device, and the
        // numbers they issued are never given out again. A lease keeps its device.
        let issued = refs.devices().entries["drafted"].last_issued();
        sweep(2 * MAX_DEVICES..4 * MAX_DEVICES);
        assert!(!refs.devices().entries.contains_key("drafted"));
        assert!(refs.devices().entries.contains_key("leased"));
        let again = lock(refs, &owner).snapshot("drafted", tree, Default::default());
        assert!(again.elements[0].id > issued);
        std::fs::remove_dir_all(host.reviews.root()).unwrap();
    }

    #[tokio::test]
    async fn late_results_cannot_recreate_a_retired_device_or_reissue_refs() {
        let host = test_host();
        let refs = &host.ax_refs;
        let owner = RefOwner::Agents;
        let tree = screen(vec![element("Button", "Live", 40.)]);
        let (frozen, old) = refs.review("phone", &owner, tree.clone());
        refs.during_call("phone", &owner, async {
            refs.retire("phone");
            let submission = frozen.begin_submission();
            frozen.publish_submission(submission);
            let late = lock(refs, &owner).snapshot("phone", tree.clone(), Default::default());
            let (review, screen) = refs.review("phone", &owner, tree.clone());
            review.publish();
            assert!(refs.devices().entries.is_empty());
            assert!(old.elements[0].id < late.elements[0].id);
            assert!(late.elements[0].id < screen.elements[0].id);
        })
        .await;
        let fresh = lock(refs, &owner).snapshot("phone", tree, Default::default());
        assert_eq!(fresh.elements[0].id, 4);
    }

    #[test]
    fn a_review_store_can_outlive_its_host_without_keeping_the_draft() {
        let host = test_host();
        let reviews = host.reviews.clone();
        host.snapshot_review_elements("phone", screen(vec![element("Button", "Draft", 40.)]));
        assert_eq!(reviews.staged_screen_count(), 1);
        drop(host);
        assert_eq!(reviews.staged_screen_count(), 0);
    }

    #[test]
    fn closing_or_excluding_a_mac_draft_frees_the_tree_and_blocks_later_publication() {
        let host = test_host();
        let tree = screen(vec![element("Button", "Draft", 40.)]);
        for excluded in [false, true] {
            let anchors = host.snapshot_review_elements("phone", tree.clone());
            let draft = json!({
                "deviceId":"phone","deviceName":"Test iPhone","deviceKind":"simulator",
                "context":{"includeElements":true},
                "screens":[{"size":{"width":300,"height":500},"elements":anchors}],
            });
            if excluded {
                let mut without = draft.clone();
                without["context"]["includeElements"] = json!(false);
                without["screens"][0]["elements"] = json!([]);
                host.reviews
                    .save_review_json(&without.to_string(), vec![])
                    .unwrap();
            } else {
                host.reviews.discard_screen("phone");
            }
            assert_eq!(host.reviews.staged_screen_count(), 0);
            host.reviews
                .save_review_json(&draft.to_string(), vec![])
                .unwrap();
            let mut refs = lock(&host.ax_refs, &RefOwner::Agents);
            assert!(refs.get("phone").unwrap().latest_screen().is_none());
        }
        std::fs::remove_dir_all(host.reviews.root()).unwrap();
    }

    #[test]
    fn a_review_save_cannot_replace_a_fresh_screen_after_a_refusal() {
        let store = Arc::new(RefStore::default());
        let owner = RefOwner::Agents;
        let before = screen(vec![element("Button", "Before", 40.)]);
        let (review, _) = store.review("phone", &owner, before);
        let submission = review.begin_submission();
        store.forget("phone", &owner);
        let after = screen(vec![element("Button", "After", 40.)]);
        let fresh =
            lock(&store, &owner).snapshot("phone", after.clone(), SnapshotFilter::default());
        review.publish_submission(submission);
        let mut guard = lock(&store, &owner);
        let live = guard.get("phone").unwrap();
        assert_eq!(live.latest_screen().unwrap().0, &after);
        live.check(&fresh.elements[0].reference).unwrap();
    }

    #[test]
    fn refs_follow_tree_order_and_default_to_visible_centers() {
        let tree = screen(vec![
            element("Heading", "Settings", 40.0),
            element("Button", "Change", 100.0)
                .disabled()
                .identifier("change"),
            element("Button", "Details", 490.0),
        ]);
        let mut state = RefState::default();
        let first = snapshot(&mut state, tree.clone());
        assert_eq!(refs(&first), ["@e1", "@e2"]);
        let all = state.snapshot(
            tree.clone(),
            SnapshotFilter {
                include_offscreen: true,
                ..SnapshotFilter::default()
            },
        );
        assert_eq!(refs(&all), ["@e1", "@e2", "@e3"]);
        let json = json!(all);
        let change = &json["elements"][1];
        assert_eq!(change["enabled"], false);
        assert_eq!(change["identifier"], "change");
        assert_eq!(
            change["frame"],
            json!({"x":20.0, "y":100.0, "width":120.0, "height":20.0})
        );
        assert_eq!(change["center"], json!({"x":80.0, "y":110.0}));
        assert_eq!(json["elements"][2]["offscreen"], true);
        assert_eq!(resolve(&mut state, "@e3", tree), Err(RefError::Offscreen));
    }

    #[test]
    fn uniform_scroll_retains_matching_rows_and_uses_the_live_center() {
        let list = |rows: &[(&str, f64)]| {
            screen(vec![
                element("Heading", "Places", 10.0),
                UiElement::new("ScrollArea", Rect::new(0.0, 60.0, 300.0, 360.0)).children(
                    rows.iter()
                        .map(|(label, y)| element("Cell", label, *y))
                        .collect(),
                ),
            ])
        };
        let mut state = RefState::default();
        let before = list(&[("Dock", 80.0), ("Park", 140.0), ("Museum", 200.0)]);
        let initial = snapshot(&mut state, before);
        assert_eq!(refs(&initial), ["@e1", "@e2", "@e3", "@e4", "@e5"]);
        let after = list(&[
            ("Dock", 20.0),
            ("Park", 80.0),
            ("Museum", 140.0),
            ("Library", 200.0),
        ]);
        assert_eq!(
            resolve(&mut state, "@e4", after.clone()),
            Ok(Point::new(80.0, 90.0))
        );
        assert_eq!(
            resolve(&mut state, "@e3", after.clone()),
            Err(RefError::Offscreen)
        );
        let diff = state.diff(after.clone());
        assert_eq!(diff.added.last().unwrap().label.as_deref(), Some("Library"));
        assert_eq!(diff.removed.last().unwrap().reference, "@e3");
        assert!(diff.changed.is_empty());
        let library = &diff.added.last().unwrap().reference;
        assert_eq!(
            resolve(&mut state, library, after),
            Ok(Point::new(80.0, 210.0))
        );
    }

    #[test]
    fn virtualized_rows_in_the_same_viewport_are_not_a_new_screen() {
        let list = |rows: &[(&str, f64)]| {
            screen(
                rows.iter()
                    .map(|(label, y)| element("Cell", label, *y))
                    .collect(),
            )
        };
        let mut state = RefState::default();
        snapshot(
            &mut state,
            list(&[("First", 100.0), ("Second", 150.0), ("Third", 200.0)]),
        );
        let diff = state.diff(list(&[
            ("Second", 100.0),
            ("Third", 150.0),
            ("Fourth", 200.0),
        ]));
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.added[0].reference, "@e4");
        assert_eq!(diff.removed[0].reference, "@e1");
        assert_eq!(state.check("@e2"), Ok(2));
        assert_eq!(state.check("@e3"), Ok(3));
    }

    #[test]
    fn swapping_a_record_retires_even_unchanged_unique_controls() {
        for role in ["Heading", "StaticText", "Cell", "Card"] {
            let record = |name| {
                screen(vec![
                    element(role, name, 45.0).identifier("name"),
                    element("Button", "Edit", 100.0).identifier("edit"),
                    element("Button", "Back", 15.0),
                ])
            };
            let mut state = RefState::default();
            snapshot(&mut state, record("Record A"));
            let after = record("Record B");
            assert_eq!(
                resolve(&mut state, "@e2", after.clone()),
                Err(RefError::Stale)
            );
            assert_eq!(state.check("@e3"), Err(RefError::Stale));
            let diff = state.diff(after);
            assert_eq!(diff.removed.len(), 3);
            assert_eq!(diff.added.len(), 3);
            assert!(diff.changed.is_empty());
            assert_eq!(diff.added[1].reference, "@e5");
            // Returning to an earlier record does not restore its old refs.
            snapshot(&mut state, record("Record A"));
            assert_eq!(state.check("@e2"), Err(RefError::Stale));
        }
    }

    #[test]
    fn a_reused_navigation_bar_with_a_new_title_retires_the_whole_screen() {
        let page = |title, y| {
            screen(vec![
                UiElement::new("NavigationBar", Rect::new(0.0, 0.0, 300.0, 75.0))
                    .children(vec![element("StaticText", title, y)]),
                element("Button", "Share", 100.0).identifier("share"),
            ])
        };
        let mut state = RefState::default();
        snapshot(&mut state, page("List", 30.0));
        assert_eq!(
            resolve(&mut state, "@e3", page("Detail", 45.0)),
            Err(RefError::Stale)
        );
    }

    #[test]
    fn only_verified_system_clock_ticks_leave_other_controls_addressable() {
        let page = |time, system| {
            let clock = element("StaticText", time, 20.0);
            screen(vec![
                if system {
                    clock.traits(&["systemClock"])
                } else {
                    clock
                },
                element("Button", "Change", 95.0).identifier("change"),
            ])
        };
        let mut state = RefState::default();
        snapshot(&mut state, page("9:41", true));
        assert!(resolve(&mut state, "@e2", page("9:42", true)).is_ok());
        assert_eq!(
            resolve(&mut state, "@e1", page("9:42", true)),
            Err(RefError::Stale)
        );
        for (first, second) in [(true, false), (false, true), (false, false)] {
            let mut state = RefState::default();
            snapshot(&mut state, page("9:41", first));
            assert_eq!(
                resolve(&mut state, "@e2", page("9:42", second)),
                Err(RefError::Stale)
            );
        }
    }

    #[test]
    fn a_read_only_record_header_value_change_retires_all_refs() {
        let record = |value| {
            screen(vec![
                element("StaticText", "Name", 45.0)
                    .identifier("name")
                    .value(value),
                element("Button", "Edit", 100.0).identifier("edit"),
            ])
        };
        let mut state = RefState::default();
        snapshot(&mut state, record("Record A"));
        assert_eq!(
            resolve(&mut state, "@e2", record("Record B")),
            Err(RefError::Stale)
        );
    }

    #[test]
    fn value_label_and_enabled_changes_are_reported_without_moving_the_baseline_on_resolve() {
        let settings = |field, toggle, button, enabled| {
            let mut action = element("Button", button, 150.0).identifier("action");
            action.is_enabled = enabled;
            screen(vec![
                element("Heading", "Settings", 20.0),
                UiElement::new("TextField", Rect::new(20.0, 50.0, 120.0, 20.0)).value(field),
                element("Switch", "Sharing", 100.0).value(toggle),
                action,
            ])
        };
        let mut state = RefState::default();
        snapshot(&mut state, settings("Old field", "0", "Save", true));
        let updated = settings("New field", "1", "Saved", false);
        assert_eq!(
            resolve(&mut state, "@e2", updated.clone()),
            Ok(Point::new(80.0, 60.0))
        );
        assert_eq!(
            resolve(&mut state, "@e3", updated.clone()),
            Ok(Point::new(80.0, 110.0))
        );
        let changes = json!(state.diff(updated.clone()));
        assert_eq!(changes["added"], json!([]));
        assert_eq!(changes["removed"], json!([]));
        assert_eq!(changes["changed"][0]["ref"], "@e2");
        assert_eq!(changes["changed"][0]["before"]["value"], "Old field");
        assert_eq!(changes["changed"][0]["after"]["value"], "New field");
        assert_eq!(changes["changed"][1]["after"]["value"], "1");
        assert_eq!(changes["changed"][2]["after"]["label"], "Saved");
        assert_eq!(changes["changed"][2]["after"]["enabled"], false);
        assert!(state.diff(updated).changed.is_empty());
    }

    #[test]
    fn focus_alone_never_means_a_field_is_safe_to_export() {
        for (role, traits, expected) in [
            ("TextField", vec!["focused"], None),
            ("TextField", vec!["nonSecure"], None),
            ("TextField", vec!["focused", "nonSecure"], Some(false)),
            (
                "TextField",
                vec!["focused", "nonSecure", "secure"],
                Some(true),
            ),
            ("SecureTextField", vec!["focused", "nonSecure"], Some(true)),
            ("Button", vec!["focused", "nonSecure"], None),
        ] {
            let mut field = element(role, "Example", 20.0);
            field.traits = traits.iter().map(|name| name.to_string()).collect();
            let rows = json!(snapshot(&mut RefState::default(), screen(vec![field])));
            let item = &rows["elements"][0];
            assert_eq!(item["secure"].as_bool(), expected);
            assert_eq!(item["focused"] == true, traits.contains(&"focused"));
        }
    }

    #[test]
    fn refs_report_toggle_and_selection_changes_without_guessing_from_text() {
        let mut tab = element("Button", "Recent", 20.0).identifier("tab");
        let mut custom = element("Group", "Setting", 60.0).value("0");
        custom.traits.push("checkable".into());
        let mut toggle = element("Button", "Sharing", 100.0).value("1");
        toggle.traits.push("switch".into());
        let tree = |tab, custom| {
            screen(vec![
                tab,
                custom,
                toggle.clone(),
                element("TextField", "Count", 140.0).value("1"),
                element("CheckBox", "All", 180.0).value("mixed"),
                element("Switch", "Other", 220.0),
                element("RadioButton", "One", 260.0).value("false"),
            ])
        };
        let mut state = RefState::default();
        let first = snapshot(&mut state, tree(tab.clone(), custom.clone()));
        let rows = &json!(first)["elements"];
        assert_eq!(rows[0]["selected"], false);
        assert_eq!(rows[1]["checked"], false);
        assert_eq!(rows[2]["checked"], true);
        for index in [0, 3, 4, 5] {
            assert!(rows[index].get("checked").is_none());
        }
        assert_eq!(rows[6]["checked"], false);
        assert!(first.text().contains("checked=false"));
        tab.traits.push("selected".into());
        custom.value = Some("1".into());
        custom.traits.push("checked".into());
        let diff = state.diff(tree(tab, custom));
        assert_eq!(diff.changed.len(), 2);
        assert!(diff.changed[0].after.selected);
        assert_eq!(diff.changed[1].after.checked, Some(true));
        assert!(diff.text().contains("selected"));
    }

    #[test]
    fn missing_unknown_and_look_alike_refs_fail_without_guessing() {
        let lone = screen(vec![element("Button", "Open", 40.0).identifier("open")]);
        let mut state = RefState::default();
        assert_eq!(state.check("@e1"), Err(RefError::NoSnapshot));
        snapshot(&mut state, lone);
        assert_eq!(state.check("@e99"), Err(RefError::Unknown));
        assert_eq!(state.check("@e01"), Err(RefError::Unknown));
        assert_eq!(
            resolve(&mut state, "@e1", screen(vec![])),
            Err(RefError::Stale)
        );

        let ambiguous = screen(vec![
            element("Button", "Open", 40.0).identifier("open"),
            element("Button", "Open", 80.0).identifier("open"),
        ]);
        let fresh = snapshot(&mut state, ambiguous.clone());
        assert_eq!(refs(&fresh), ["@e2", "@e3"]);
        // On the screen they were read from, each ref is its own element.
        assert_eq!(
            resolve(&mut state, "@e3", ambiguous.clone()),
            Ok(Point::new(80.0, 90.0))
        );
        assert_eq!(
            resolve(&mut state, "@e2", ambiguous),
            Ok(Point::new(80.0, 50.0))
        );
        // A third one above them leaves nothing that tells them apart.
        let more = screen(vec![
            element("Button", "Open", 0.0).identifier("open"),
            element("Button", "Open", 40.0).identifier("open"),
            element("Button", "Open", 80.0).identifier("open"),
        ]);
        assert_eq!(
            resolve(&mut state, "@e2", more.clone()),
            Err(RefError::LookAlike)
        );
        assert_eq!(state.check("@e3"), Err(RefError::LookAlike));
        assert!(
            RefError::LookAlike
                .message("@e3")
                .starts_with("stale_ref: @e3 was one of several")
        );
        // Gone without a look-alike left is merely stale.
        snapshot(&mut state, more);
        assert_eq!(
            resolve(&mut state, "@e4", screen(vec![])),
            Err(RefError::Stale)
        );
    }

    /// Cards that each hold the same two buttons under a title of their own, in a list below a
    /// heading. Each card is (title, top).
    fn cards(cards: &[(&str, f64)], extra: Vec<UiElement>) -> UiElement {
        let mut children = vec![element("Heading", "Alarms", 10.0)];
        children.extend(extra);
        children.push(
            UiElement::new("ScrollArea", Rect::new(0.0, 60.0, 300.0, 400.0)).children(
                cards
                    .iter()
                    .map(|(title, y)| {
                        UiElement::new("Group", Rect::new(0.0, *y, 300.0, 90.0)).children(vec![
                            element("StaticText", title, y + 5.0),
                            element("Button", "Edit", y + 35.0),
                            element("Button", "Practice", y + 60.0),
                        ])
                    })
                    .collect(),
            ),
        );
        screen(children)
    }

    /// The ref of every element in `tree` with `label`, in tree order.
    fn refs_labelled(snapshot: &Snapshot, label: &str) -> Vec<String> {
        snapshot
            .elements
            .iter()
            .filter(|e| e.label.as_deref() == Some(label))
            .map(|e| e.reference.clone())
            .collect()
    }

    #[test]
    fn twins_in_cards_with_their_own_titles_survive_changes_elsewhere() {
        let before = cards(&[("Record A", 80.0), ("Record B", 180.0)], vec![]);
        // Something new above the list, the list scrolled by 30 points, a card added before
        // them, and the first card removed: each title still says whose buttons they are.
        let changes = [
            (
                cards(
                    &[("Record A", 80.0), ("Record B", 180.0)],
                    vec![element("Button", "Undo", 35.0)],
                ),
                [Some(125.0), Some(225.0)],
            ),
            (
                cards(&[("Record A", 50.0), ("Record B", 150.0)], vec![]),
                [Some(95.0), Some(195.0)],
            ),
            (
                cards(
                    &[("Record C", 80.0), ("Record A", 180.0), ("Record B", 280.0)],
                    vec![],
                ),
                [Some(225.0), Some(325.0)],
            ),
            (cards(&[("Record B", 80.0)], vec![]), [None, Some(125.0)]),
        ];
        for (after, expected) in changes {
            let mut state = RefState::default();
            let shown = snapshot(&mut state, before.clone());
            let edits = refs_labelled(&shown, "Edit");
            assert_eq!(edits.len(), 2);
            for (edit, y) in edits.iter().zip(expected) {
                let result = resolve(&mut state, edit, after.clone());
                match y {
                    Some(y) => {
                        assert_eq!(result, Ok(Point::new(80.0, y)), "{edit}");
                        assert!(state.check(edit).is_ok());
                    }
                    None => {
                        assert!(result.is_err(), "{edit}");
                        assert!(state.check(edit).is_err());
                    }
                }
            }
        }
    }

    /// Rows that each hold the same button and nothing else that names them. Each row is
    /// (button, top).
    fn rows(rows: &[(&str, f64)], list_top: f64) -> UiElement {
        screen(vec![
            element("Heading", "Alarms", 10.0),
            UiElement::new("ScrollArea", Rect::new(0.0, list_top, 300.0, 400.0)).children(
                rows.iter()
                    .map(|(label, y)| {
                        UiElement::new("Cell", Rect::new(0.0, *y, 300.0, 40.0))
                            .children(vec![element("Button", label, y + 10.0)])
                    })
                    .collect(),
            ),
            element("Button", "Add", 470.0),
        ])
    }

    #[test]
    fn twins_without_context_go_stale_when_their_place_changes() {
        let before = rows(&[("Edit", 80.0), ("Edit", 130.0), ("Share", 180.0)], 60.0);
        let changes = [
            // A row like theirs inserted before them.
            rows(
                &[
                    ("Edit", 80.0),
                    ("Edit", 130.0),
                    ("Edit", 180.0),
                    ("Share", 230.0),
                ],
                60.0,
            ),
            // The other row moved before them.
            rows(&[("Share", 80.0), ("Edit", 130.0), ("Edit", 180.0)], 60.0),
            // A scroll that moves them but not the heading above.
            rows(&[("Edit", 50.0), ("Edit", 100.0), ("Share", 150.0)], 60.0),
        ];
        for (index, after) in changes.into_iter().enumerate() {
            let mut state = RefState::default();
            let shown = snapshot(&mut state, before.clone());
            for edit in refs_labelled(&shown, "Edit") {
                assert_eq!(
                    resolve(&mut state, &edit, after.clone()),
                    Err(RefError::LookAlike),
                    "change {index}, {edit}"
                );
                assert_eq!(state.check(&edit), Err(RefError::LookAlike));
            }
        }

        // Changes that leave their place alone keep them, each its own: a button added after
        // the list, and a look-alike appearing after the unique row that bounds them.
        let mut added = before.clone();
        added.children.push(element("Button", "Help", 440.0));
        let appended = rows(
            &[
                ("Edit", 80.0),
                ("Edit", 130.0),
                ("Share", 180.0),
                ("Edit", 230.0),
            ],
            60.0,
        );
        for after in [added, appended] {
            let mut state = RefState::default();
            let shown = snapshot(&mut state, before.clone());
            for (edit, y) in refs_labelled(&shown, "Edit").iter().zip([100.0, 150.0]) {
                assert_eq!(
                    resolve(&mut state, edit, after.clone()),
                    Ok(Point::new(80.0, y))
                );
            }
        }
    }

    #[test]
    fn anonymous_picker_refs_require_a_unique_row_in_the_same_column() {
        let wheel =
            |x, value| UiElement::new("PickerWheel", Rect::new(x, 60., 50., 180.)).value(value);
        let page = |hour, minute| screen(vec![wheel(30., hour), wheel(90., minute)]);
        for changed in [page("8", "00"), page("00", "7"), page("7", "7")] {
            let mut state = RefState::default();
            snapshot(&mut state, page("7", "00"));
            assert!(resolve(&mut state, "@e1", page("7", "00")).is_ok());
            assert_eq!(resolve(&mut state, "@e1", changed), Err(RefError::Stale));
        }
    }

    #[test]
    fn a_unique_label_must_keep_its_named_context() {
        let page = |group| {
            screen(vec![element("Group", group, 60.0).children(vec![
                element("Button", "Edit", 100.0),
                element("Button", "Remove", 130.0),
            ])])
        };
        let mut state = RefState::default();
        snapshot(&mut state, page("Record A"));
        assert_eq!(
            resolve(&mut state, "@e2", page("Record B")),
            Err(RefError::Stale)
        );
    }
}
