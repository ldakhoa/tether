use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use tether_hub_link::agent::{
    Reply, Request, VIDEO_BYTES, VIDEO_CHUNK, VIDEO_READ, VIDEO_START, VIDEO_STOP,
};
use tokio::io::AsyncWriteExt;

use super::{Connection, LOST, State, failure};
use crate::flow::video::decode_chunk;

const SAVE_FAILED: &str = "Cannot save the video locally. The device connection was closed. Check temporary storage before reconnecting.";

#[derive(Default)]
pub(super) struct Budget {
    bytes: u64,
    files: usize,
}

impl Budget {
    fn available(&self) -> bool {
        self.files < 100 && self.bytes <= 4 * VIDEO_BYTES
    }
}

pub(super) async fn record(
    state: &mut State,
    id: &str,
    name: &str,
) -> Result<CallToolResult, &'static str> {
    let Some(current) = state.current.as_ref().filter(|device| device.id == id) else {
        return Err("Call connect_device for this sessionId first.");
    };
    let start = name == "start_recording";
    if start == current.recording {
        return Err(if start {
            "A video is already recording."
        } else {
            "No video is recording."
        });
    }
    if start && state.attached() {
        return Err("Finish flow capture first. Do not record private inputs.");
    }
    if start && !state.videos.available() {
        return Err(
            "Recording limit reached. Review saved clips before restarting the MCP server.",
        );
    }
    let mut connection = state.current.take().ok_or(LOST)?;
    let request = Request {
        tool: if start { VIDEO_START } else { VIDEO_STOP }.into(),
        arguments: Default::default(),
    };
    let result = match connection.request(&request).await? {
        Reply::Done { text } if start && text == "video-started" => {
            connection.recording = true;
            json!({"recording":true,"audio":false,"maxBytes":VIDEO_BYTES})
        }
        Reply::Done { text } if start && text == "video-no-keyframe" => {
            state.current = Some(connection);
            return Ok(failure(
                "No screen frame yet. Check that the device is booted and try again.",
            ));
        }
        Reply::Failed { .. } if start => {
            state.current = Some(connection);
            return Ok(failure(
                "Cannot start recording. Check the device, hold and Mac recording support.",
            ));
        }
        Reply::FlowVideo { bytes, limited } if !start && (8..=VIDEO_BYTES).contains(&bytes) => {
            let path = download(&mut connection, bytes).await?;
            connection.recording = false;
            state.videos.files += 1;
            state.videos.bytes += bytes;
            json!({"recording":false,"path":path,"bytes":bytes,"limited":limited,"mimeType":"video/mp4"})
        }
        _ => return Err(LOST),
    };
    state.current = Some(connection);
    Ok(CallToolResult::success(vec![ContentBlock::text(
        result.to_string(),
    )]))
}

async fn download(connection: &mut Connection, bytes: u64) -> Result<String, &'static str> {
    let temporary = tempfile::Builder::new()
        .prefix("tether-recording-")
        .suffix(".mp4")
        .tempfile()
        .map_err(|_| SAVE_FAILED)?;
    let (file, path) = temporary.into_parts();
    let mut output = tokio::fs::File::from_std(file);
    for seq in 0..bytes.div_ceil(VIDEO_CHUNK) {
        let request = Request {
            tool: VIDEO_READ.into(),
            arguments: [("seq".into(), json!(seq))].into_iter().collect(),
        };
        let Reply::VideoChunk { data } = connection.request(&request).await? else {
            return Err(LOST);
        };
        let chunk = decode_chunk(&data, bytes, seq).ok_or(LOST)?;
        output.write_all(&chunk).await.map_err(|_| SAVE_FAILED)?;
    }
    output.flush().await.map_err(|_| SAVE_FAILED)?;
    let name = path.to_str().ok_or(SAVE_FAILED)?.to_owned();
    path.keep().map_err(|_| SAVE_FAILED)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_a_full_clip_before_starting_and_bound_small_files() {
        let mut budget = Budget {
            files: 99,
            bytes: 4 * VIDEO_BYTES,
        };
        assert!(budget.available());
        budget.bytes += 1;
        assert!(!budget.available());
        budget.bytes = 800;
        budget.files = 100;
        assert!(!budget.available());
    }
}
