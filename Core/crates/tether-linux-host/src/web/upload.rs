//! A single bounded, contiguous upload to one named slot. Never use a supplied path.
use std::{io::Write, path::Path};
pub struct Upload {
    pub id: String,
    name: String,
    total: u32,
    received: u32,
    file: tempfile::NamedTempFile,
}
impl Upload {
    pub fn append(
        slot: &mut Option<Self>,
        folder: &Path,
        id: &str,
        name: String,
        total: u32,
        offset: u32,
        data: Vec<u8>,
    ) -> Result<Option<Self>, ()> {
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
        let mut upload = match slot.take() {
            Some(u) if u.id == id && u.name == name && u.total == total && u.received == offset => {
                u
            }
            None if offset == 0 => Self {
                id: id.into(),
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
    use super::*;
    #[test]
    fn chunks_cannot_change_target_or_skip_bytes() {
        let folder = tempfile::tempdir().unwrap();
        let mut slot = None;
        let mut chunk = |id: &str, name: &str, offset: u32| {
            Upload::append(
                &mut slot,
                folder.path(),
                id,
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
