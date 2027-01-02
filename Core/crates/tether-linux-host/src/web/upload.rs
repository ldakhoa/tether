//! A single bounded, contiguous upload to one named slot. Never use a supplied path.
use super::video::Recipient;
use std::{io::Write, path::Path};
pub struct Upload {
    pub recipient: Recipient,
    name: String,
    total: u32,
    received: u32,
    file: tempfile::NamedTempFile,
}
impl Upload {
    pub fn append(
        slot: &mut Option<Self>,
        folder: &Path,
        recipient: &Recipient,
        name: String,
        total: u32,
        offset: u32,
        data: Vec<u8>,
    ) -> Result<Option<Self>, ()> {
        let previous = slot.take();
        if !name.ends_with(".apk")
            || name.len() > 255
            || name.contains(['/', char::from(92)])
            || total == 0
            || total > 512 * 1024 * 1024
            || data.is_empty()
            || data.len() > 256 * 1024
        {
            return Err(());
        }
        let mut upload = match previous {
            Some(u)
                if &u.recipient == recipient
                    && u.name == name
                    && u.total == total
                    && u.received == offset =>
            {
                u
            }
            None if offset == 0 => Self {
                recipient: recipient.clone(),
                name,
                total,
                received: 0,
                file: tempfile::Builder::new()
                    .suffix(".apk")
                    .tempfile_in(folder)
                    .map_err(|_| ())?,
            },
            _ => return Err(()),
        };
        upload.received += data.len() as u32;
        if upload.received > total {
            return Err(());
        }
        upload.file.write_all(&data).map_err(|_| ())?;
        if upload.received == total {
            return Ok(Some(upload));
        }
        *slot = Some(upload);
        Ok(None)
    }
    pub fn path(&self) -> &Path {
        self.file.path()
    }
}

#[cfg(test)]
mod tests {
    use super::super::video::Screen;
    use super::*;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn a_resize_keeps_only_the_original_running_emulators_upload() {
        let folder = tempfile::tempdir().unwrap();
        let mut slot = None;
        let mut chunk = |screen: &Screen, live: &str, offset| {
            Upload::append(
                &mut slot,
                folder.path(),
                screen.authorized(live).ok_or(())?,
                "fixture.apk".into(),
                3,
                offset,
                vec![offset as u8],
            )
        };
        let screen =
            |registration: &str, stop| Screen::new("slot".into(), registration.into(), stop);
        let stop = CancellationToken::new();
        let mut first = screen("one", stop.child_token());
        assert!(chunk(&first, "one", 0).is_err());
        first.started();
        assert!(chunk(&first, "one", 0).unwrap().is_none());
        let mut pending = screen("one", stop.child_token());
        assert!(pending.resize_from(&first));
        assert!(chunk(&pending, "one", 1).unwrap().is_none());
        let mut resized = screen("one", stop.child_token());
        assert!(resized.resize_from(&pending));
        let full = chunk(&resized, "one", 2).unwrap().unwrap();
        assert_eq!(std::fs::read(full.path()).unwrap(), [0, 1, 2]);
        assert!(chunk(&resized, "one", 2).is_err());
        assert!(chunk(&resized, "two", 0).is_err());
        assert!(chunk(&resized, "one", 0).unwrap().is_none());
        let mut replacement = screen("two", stop.child_token());
        assert!(!replacement.resize_from(&resized));
        assert!(replacement.authorized("two").is_none());
        replacement.started();
        assert!(chunk(&replacement, "two", 1).is_err());
        assert!(chunk(&resized, "one", 1).is_err());
        stop.cancel();
        assert!(chunk(&resized, "one", 0).is_err());
        assert!(!screen("one", CancellationToken::new()).resize_from(&resized));
        drop(full);
        assert_eq!(folder.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn chunks_cannot_change_target_or_skip_bytes() {
        let folder = tempfile::tempdir().unwrap();
        let mut slot = None;
        let mut chunk = |id: &str, name: &str, offset: u32| {
            Upload::append(
                &mut slot,
                folder.path(),
                &Recipient {
                    id: id.into(),
                    registration: "initial".into(),
                },
                name.to_owned(),
                2,
                offset,
                vec![1],
            )
        };
        assert!(chunk("a", "../a.apk", 0).is_err());
        assert!(chunk("a", "a.apk", 0).unwrap().is_none());
        assert!(chunk("b", "a.apk", 1).is_err());
        assert!(chunk("a", "a.apk", 1).is_err());
        assert!(chunk("a", "a.apk", 0).unwrap().is_none());
        let full = chunk("a", "a.apk", 1).unwrap().unwrap();
        assert!(tether_device_agent::android_package_id(full.path()).is_err());
        drop(full);
        assert_eq!(folder.path().read_dir().unwrap().count(), 0);
    }
}
