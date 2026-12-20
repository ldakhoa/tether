use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use super::{
    Content, Tool, ToolFailure, ToolHost, ToolOutput,
    args::{Args, expand_tilde},
};
use crate::device_holds::{DeviceHolds, LeftRunning};
use crate::model::DeviceDescriptor;

#[derive(Debug, Clone, PartialEq)]
pub struct BufferCall {
    pub tool: Tool,
    pub arguments: Map<String, Value>,
}

pub struct BufferResult {
    pub json: String,
    pub jpeg: Option<Vec<u8>>,
}

#[async_trait]
pub trait RollingBufferHost: Send + Sync {
    async fn buffer(&self, device_id: &str, call: &BufferCall) -> Result<BufferResult, String>;
}

impl BufferCall {
    pub fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        let mut arguments = Map::new();
        let ages = &[("from_ms", 0., f64::MAX), ("to_ms", 0., f64::MAX)];
        let numbers: &[(&str, f64, f64)] = match tool {
            Tool::BufferStart => &[("seconds", 1., 60.), ("jpeg_quality", 0.1, 0.95)],
            Tool::BufferList | Tool::BufferDump => ages,
            Tool::BufferFrame => &[("at_ms", 0., f64::MAX)],
            _ => &[],
        };
        for &(key, min, max) in numbers {
            if let Some(value) = args.number(key)? {
                if !(min..=max).contains(&value) {
                    return Err(args.invalid(key, &format!("a number between {min} and {max}")));
                }
                arguments.insert(key.to_owned(), json!(value));
            }
        }
        let integers: &[(&str, i64, i64)] = match tool {
            Tool::BufferStart => &[
                ("fps", 1, 10),
                ("max_long_edge", 64, 1280),
                ("max_bytes", 1_048_576, 67_108_864),
            ],
            Tool::BufferFrame => &[("index", 0, i64::MAX)],
            _ => &[],
        };
        for &(key, min, max) in integers {
            if let Some(value) = args.int(key, min, max)? {
                arguments.insert(key.to_owned(), json!(value));
            }
        }
        if tool == Tool::BufferList
            && let Some(value) = args.bool("changed_only")?
        {
            arguments.insert("changed_only".into(), json!(value));
        }
        let path_key = match tool {
            Tool::BufferFrame => Some("output"),
            Tool::BufferDump => Some("directory"),
            _ => None,
        };
        if let Some(key) = path_key
            && let Some(path) = args.non_empty(key)?
        {
            let path = PathBuf::from(expand_tilde(&path, home));
            if !path.is_absolute() {
                return Err(args.invalid(key, "an absolute path"));
            }
            arguments.insert(key.into(), json!(path));
        }
        if arguments.contains_key("index") && arguments.contains_key("at_ms") {
            return Err(ToolFailure::Invalid(
                "buffer_frame accepts one of index or at_ms.".into(),
            ));
        }
        if let (Some(from), Some(to)) = (arguments.get("from_ms"), arguments.get("to_ms"))
            && from.as_f64() < to.as_f64()
        {
            return Err(ToolFailure::Invalid(
                "from_ms must be at least to_ms (milliseconds ago).".into(),
            ));
        }
        Ok(Self { tool, arguments })
    }
}

/// Runs one buffer call on `device`. `holds`, for an agent's call, is told about a buffer the
/// call starts or stops, so the end of the agents' session stops a buffer they left running.
pub(super) async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &BufferCall,
    holds: Option<&Arc<dyn DeviceHolds>>,
) -> Result<ToolOutput, ToolFailure> {
    let service = host
        .rolling_buffer
        .as_ref()
        .ok_or_else(|| ToolFailure::Failed("Rolling frame buffers are unavailable.".into()))?;
    let result = match holds {
        Some(holds) if call.tool == Tool::BufferStart => {
            let (starter, id, start) = (service.clone(), device.id.clone(), call.clone());
            let (stopper, stopping) = (service.clone(), device.id.clone());
            let buffer = async move {
                let started = starter.buffer(&id, &start).await;
                let left = started.is_ok().then_some(LeftRunning::RollingBuffer);
                (started, left)
            };
            let stop = move || async move {
                let stop = BufferCall {
                    tool: Tool::BufferStop,
                    arguments: Map::new(),
                };
                stopper.buffer(&stopping, &stop).await.is_ok()
            };
            let (started, runs_on) =
                super::left_running::start(holds, &device.id, buffer, stop).await?;
            let started = started.map_err(ToolFailure::Failed)?;
            if !runs_on {
                let stopped =
                    super::left_running::stopped_at_once("The rolling frame buffer", &device.name);
                return Ok(ToolOutput::text(format!(
                    "{stopped} Its frames were dropped."
                )));
            }
            started
        }
        _ => service
            .buffer(&device.id, call)
            .await
            .map_err(ToolFailure::Failed)?,
    };
    if let Some(holds) = holds
        && call.tool == Tool::BufferStop
    {
        holds
            .stopped_running(&device.id, LeftRunning::RollingBuffer)
            .await;
    }
    let mut output = ToolOutput::text(result.json);
    if let Some(data) = result.jpeg {
        output.content.push(Content::Image {
            data,
            mime_type: "image/jpeg",
        });
    }
    Ok(output)
}
