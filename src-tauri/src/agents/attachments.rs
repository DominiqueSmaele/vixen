//! Images the user attaches to a message: saved as files in Vixen's data folder, sent to the
//! model with the message, and shown in the conversation.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde::Deserialize;

use super::AgentManager;
use crate::engine::{Attachment, Message};

/// The most images one message can carry, and how large each may be (the models' own limit).
const MAX_IMAGES: usize = 6;
const MAX_BYTES: usize = 5 * 1024 * 1024;

/// An image as the composer sends it.
#[derive(Debug, Clone, Deserialize)]
pub struct Upload {
    pub media_type: String,
    /// The image, base64.
    pub data: String,
}

impl AgentManager {
    pub(super) fn attachments_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("attachments").join(id)
    }

    /// Save the images of one of the agent's messages; their paths go in its transcript.
    pub(super) fn store_images(&self, id: &str, uploads: &[Upload]) -> Result<Vec<PathBuf>, String> {
        if uploads.len() > MAX_IMAGES {
            return Err(format!("A message can carry up to {MAX_IMAGES} images. Send the rest with the next one."));
        }
        let dir = self.attachments_dir(id);
        let mut saved = Vec::new();
        for upload in uploads {
            let Some((_, extension)) = Attachment::TYPES.iter().find(|(media_type, _)| *media_type == upload.media_type) else {
                return Err("Only PNG, JPEG, GIF and WebP images can be attached.".into());
            };
            let bytes = base64::engine::general_purpose::STANDARD.decode(upload.data.trim()).map_err(|_| "Vixen couldn't read that image. Paste or drop it again.".to_string())?;
            if bytes.len() > MAX_BYTES {
                return Err("That image is larger than 5 MB. Attach a smaller one, or crop it.".into());
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("Vixen couldn't save the image: {e}"))?;
            let path = dir.join(format!("{}.{extension}", super::new_id()));
            std::fs::write(&path, bytes).map_err(|e| format!("Vixen couldn't save the image: {e}"))?;
            saved.push(path);
        }
        Ok(saved)
    }

    /// Save a screenshot an agent took, so its conversation can show it and send it to the model.
    pub fn store_screenshot(&self, id: &str, jpeg: &[u8]) -> Result<Attachment, String> {
        let dir = self.attachments_dir(id);
        std::fs::create_dir_all(&dir).map_err(|e| format!("Vixen couldn't save the screenshot: {e}"))?;
        let path = dir.join(format!("screenshot-{}.jpg", super::new_id()));
        std::fs::write(&path, jpeg).map_err(|e| format!("Vixen couldn't save the screenshot: {e}"))?;
        Ok(Attachment { media_type: "image/jpeg".into(), path })
    }

    pub(super) fn forget_images(&self, id: &str) {
        let _ = std::fs::remove_dir_all(self.attachments_dir(id));
    }

    /// An attached image as a data URL, for the conversation to show. Only Vixen's own attachments.
    pub fn attachment_data(&self, path: &str) -> Result<String, String> {
        let root = self.data_dir.join("attachments");
        let path = Path::new(path);
        let inside = path.canonicalize().ok().zip(root.canonicalize().ok()).is_some_and(|(path, root)| path.starts_with(root));
        let attachment = Attachment::from_path(path).filter(|_| inside).ok_or("That isn't an image attached in Vixen.")?;
        let data = attachment.base64().ok_or("That image is gone.")?;
        Ok(format!("data:{};base64,{data}", attachment.media_type))
    }
}

/// A user message as the agent gets it: its text, with the images saved at `images`.
pub fn message(text: String, images: &[PathBuf]) -> Message {
    Message { text, images: images.iter().filter_map(|path| Attachment::from_path(path)).collect() }
}
