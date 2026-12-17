//! When to read the screen again, and when what was read can be acted on.
//!
//! A display that reports its frames says when something happened. Nothing on it has moved while
//! it stayed still, and reading it halfway through an animation gives a screen that is about to
//! be replaced. So a wait follows the frames. It keeps a steady rhythm for a display that reports
//! none, and for changes that draw nothing: an accessibility tree can catch up with the picture
//! after the last frame, and a web page can start answering later still.

use std::time::Duration;

use tokio::time::Instant;

use crate::device::{DeviceSession, pause};
use crate::model::DeviceResult;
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

/// One read of the screen, from just before it.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// The display's change token, when it has one.
    pub(super) frame: Option<u64>,
    began: Instant,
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
