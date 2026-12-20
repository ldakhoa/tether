//! When to read the screen again, and when what was read can be acted on.
//!
//! A display that reports its frames says when something happened. Nothing on it has moved while
//! it stayed still, and reading it halfway through an animation gives a screen that is about to
//! be replaced. So a wait follows the frames. It keeps a steady rhythm for a display that reports
//! none, and for changes that draw nothing: an accessibility tree can catch up with the picture
//! after the last frame, and a web page can start answering later still.

use std::time::Duration;

use tokio::time::Instant;

use super::ToolFailure;
use super::session::unless_cancelled;
use crate::device::{DeviceSession, pause};
use crate::model::{DeviceResult, UiElement};
use crate::trace;

/// Longest pause between two reads of a screen that does not change.
pub(super) const RHYTHM: Duration = Duration::from_millis(250);
/// How often the display is asked whether it drew. This reads a counter, not the screen.
const STEP: Duration = Duration::from_millis(10);
/// A screen that changed is read once it has been still for this long...
const QUIET: Duration = Duration::from_millis(60);
/// ...or after this long when it keeps moving.
const RESTLESS: Duration = Duration::from_millis(150);
/// An element on a display that has been still this long is at rest.
pub(super) const REST: Duration = Duration::from_millis(200);
/// Something that slides or fades draws again well within this.
pub(super) const SETTLED: Duration = Duration::from_millis(80);
/// How long a result waits for a page to stop sliding.
const SLIDE: Duration = Duration::from_millis(1000);

/// One read of the screen, from just before it.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// The display's change token, when it has one.
    pub(super) frame: Option<u64>,
    pub(super) began: Instant,
}

impl Look {
    pub(super) fn begin(session: &dyn DeviceSession) -> Self {
        Self {
            frame: session.display_change_token(),
            began: Instant::now(),
        }
    }

    /// Waits until another read can show something new, at most until `deadline`.
    ///
    /// Frames drawn while this read ran count: it may have missed what they show.
    pub(super) async fn next(
        self,
        session: &dyn DeviceSession,
        deadline: Instant,
    ) -> DeviceResult<()> {
        let _waiting = trace::span("waiting");
        let now = Instant::now();
        let end = deadline.min(now + RHYTHM);
        let Some(mut frame) = self.frame else {
            return pause(end.saturating_duration_since(now)).await;
        };
        // Reading takes time of the app too. Leave it some when every read is slow.
        let earliest = now + (now - self.began) / 4;
        let mut first = None;
        let mut last = now;
        loop {
            let now = Instant::now();
            if let Some(current) = session.display_change_token()
                && current != frame
            {
                frame = current;
                last = now;
                first.get_or_insert(now);
            }
            let ready = first.is_some_and(|first| now - last >= QUIET || now - first >= RESTLESS);
            if now >= end || (ready && now >= earliest) {
                return Ok(());
            }
            pause(STEP.min(end - now)).await?;
        }
    }

    /// Whether [`Look::rests`] can say yes by `end`, counted from the start of this read.
    pub(super) fn can_rest_by(&self, end: Duration, session: &dyn DeviceSession) -> bool {
        let read = self.began.elapsed();
        session.display_still_for().is_some_and(|still| {
            still >= read && REST.saturating_sub(still) + read <= end.max(read)
        })
    }

    /// Waits until the display has been still for [`REST`], and says whether this read still shows
    /// it. Nothing read from such a display can have moved. False as soon as the display draws,
    /// or when it cannot tell.
    pub(super) async fn rests(self, session: &dyn DeviceSession) -> DeviceResult<bool> {
        loop {
            let Some(still) = session.display_still_for() else {
                return Ok(false);
            };
            if still < self.began.elapsed() {
                return Ok(false);
            }
            if still >= REST {
                return Ok(true);
            }
            trace::during("waiting", pause(STEP.max(REST - still))).await?;
        }
    }
}

/// The screen at rest, given `tree`, the session's last read of it.
///
/// A condition can hold while its page is still sliding in, and the frames read then are wrong a
/// moment later. So a tree that the display drew over is read again once the display rests.
/// Something that never rests, such as a spinner, does not hold this up: two reads that agree
/// count as well, and so does the last one when the time is over.
pub(super) async fn at_rest(
    session: &dyn DeviceSession,
    tree: UiElement,
) -> Result<UiElement, ToolFailure> {
    at_rest_within(session, tree, None).await
}

/// [`at_rest`], waiting at most `limit` (by default [`SLIDE`]) for the screen to come to rest.
pub(super) async fn at_rest_within(
    session: &dyn DeviceSession,
    mut tree: UiElement,
    limit: Option<Duration>,
) -> Result<UiElement, ToolFailure> {
    let deadline = Instant::now() + limit.unwrap_or(SLIDE);
    loop {
        // Did anything move since the read began?
        loop {
            let (Some(still), Some(age)) = (session.display_still_for(), session.ui_tree_age())
            else {
                return Ok(tree);
            };
            if still < age {
                break;
            }
            if still >= SETTLED {
                return Ok(tree);
            }
            trace::during("waiting", pause(STEP)).await?;
        }
        let end = deadline.min(Instant::now() + RESTLESS);
        while Instant::now() < end && session.display_still_for().is_some_and(|s| s < QUIET) {
            trace::during("waiting", pause(STEP)).await?;
        }
        if Instant::now() >= deadline {
            return Ok(tree);
        }
        let next = unless_cancelled(session.ui_tree()).await??;
        if next == tree {
            return Ok(tree);
        }
        tree = next;
    }
}
