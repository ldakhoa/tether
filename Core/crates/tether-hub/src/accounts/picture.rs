//! A person's picture: small, re-encoded, and kept beside the account like the workspace logo.
//! It goes when the account does.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::ImageFormat;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Error, Team, logo};
use crate::secrets;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    version: String,
    // Fleet snapshots share this immutable payload.
    png: Arc<str>,
}

impl Picture {
    pub fn from_upload(bytes: &[u8], format: ImageFormat) -> Result<Self, Error> {
        let png = logo::re_encoded(
            bytes,
            format,
            "Use a valid PNG or JPEG picture up to 4096 pixels on each side.",
            "Tether could not prepare this picture.",
        )?;
        Ok(Self {
            version: super::identifier(),
            png: png.into(),
        })
    }

    /// Where members read it. Another picture has another address.
    pub(super) fn path(&self, person: &str) -> String {
        format!("/api/v1/people/{person}/picture/{}", self.version)
    }
}

impl Team {
    /// The picture at `path`, as PNG.
    pub fn person_picture(&self, path: &str) -> Option<Vec<u8>> {
        let picture = (self.people.iter()).find_map(|person| {
            person
                .picture
                .as_ref()
                .filter(|p| p.path(&person.id) == path)
        })?;
        STANDARD.decode(picture.png.as_bytes()).ok()
    }

    /// The picture of each person who has one, by the id comments name.
    pub(crate) fn author_pictures(&self) -> crate::library::Pictures {
        (self.people.iter())
            .filter_map(|person| {
                let picture = person.picture.as_ref()?;
                Some((person.id.clone(), picture.path(&person.id)))
            })
            .collect()
    }

    /// Where the pictures are, for the people who have one: by the id builds and comments name
    /// and by the id device sessions name.
    pub fn person_pictures(&self) -> Value {
        let pictures: Vec<Value> = (self.people.iter())
            .filter_map(|person| {
                let picture = person.picture.as_ref()?;
                Some(json!({
                    "id": person.id, "member_id": secrets::member_id(&person.key),
                    "picture": picture.path(&person.id),
                }))
            })
            .collect();
        json!({"pictures": pictures})
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::super::{Password, Role};
    use super::*;

    #[test]
    fn a_picture_belongs_to_one_person_and_changes_its_address() {
        let mut upload = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(200, 100)
            .write_to(&mut upload, ImageFormat::Png)
            .unwrap();
        let upload = upload.into_inner();
        let first = Picture::from_upload(&upload, ImageFormat::Png).unwrap();
        let second = Picture::from_upload(&upload, ImageFormat::Png).unwrap();
        assert!(Picture::from_upload(&upload, ImageFormat::Jpeg).is_err());
        assert!(Picture::from_upload(&upload[..upload.len() - 1], ImageFormat::Png).is_err());

        let mut team = Team::default();
        for name in ["Test person", "Other person"] {
            let email = format!("{}@example.com", name.replace(' ', "-").to_lowercase());
            (team.add(
                name.into(),
                email,
                Role::Viewer,
                Password::derive("a test password"),
            ))
            .unwrap();
        }
        let id = team.people[0].id.clone();
        let old = first.path(&id);
        team.people[0].picture = Some(first);
        let png = team.person_picture(&old).unwrap();
        let shown = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
        assert_eq!((shown.width(), shown.height()), (96, 48));
        let other = old.replace(&id, &team.people[1].id);
        assert!(
            team.person_picture(&other).is_none(),
            "not at someone else's address"
        );
        assert_eq!(
            team.person_pictures()["pictures"].as_array().unwrap().len(),
            1
        );

        team.people[0].picture = Some(second);
        assert!(team.person_picture(&old).is_none());
        // An account from before pictures has none, and none is written for one without.
        team.people[0].picture = None;
        let stored = serde_json::to_string(&team).unwrap();
        assert!(!stored.contains("picture"), "{stored}");
        let read: Team = serde_json::from_str(&stored).unwrap();
        assert_eq!(read, team);
    }
}
