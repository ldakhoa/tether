//! H.264 pictures from Android's own encoder, through Tether's on-device program
//! (`dev.tether.agent.LiveScreen`, in `Packages/TetherAndroid/Agent`). `screenrecord` would need
//! no program of ours, but its stream does not say where a picture ends, it stops by itself after
//! three minutes, gives no key picture on request and shows a turned device upright.
//!
//! Everything read here comes out of the device, where the lease's own programs run too: a length
//! is checked before anything is kept for it.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Notify;
use tokio::time::{Instant, timeout};

use super::Canvas;
use crate::HostError;
use crate::parse;
use crate::reader::REMOTE_DEX;

/// The largest picture that is taken.
const MAX_PICTURE: usize = 4 * 1024 * 1024;
/// The longest side a shape may have.
const MAX_SIDE: u32 = 4096;
/// How long the program may take to say anything at all.
const START_LIMIT: Duration = Duration::from_secs(8);

fn broken(what: &str) -> HostError {
    HostError::Adb(format!("Tether's Android helper {what}."))
}

pub(super) async fn run(canvas: &Canvas, wish: &Notify) -> Result<(), HostError> {
    let session = &canvas.session;
    session.deploy_helper().await?;
    let command = format!(
        "exec:CLASSPATH={REMOTE_DEX} app_process / dev.tether.agent.LiveScreen 2>/dev/null"
    );
    let stream = session.adb().open(session.serial(), &command).await?;
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::with_capacity(256 * 1024, reader);
    let pictures = async {
        let mut size = None;
        let mut picture = Vec::new();
        let mut kind = timeout(START_LIMIT, reader.read_u8())
            .await
            .map_err(|_| HostError::TimedOut("the first picture".into()))??;
        loop {
            match kind {
                b'S' => {
                    let shape = (reader.read_u32().await?, reader.read_u32().await?);
                    let turns = reader.read_u32().await?;
                    let side = 1..=MAX_SIDE;
                    if !side.contains(&shape.0) || !side.contains(&shape.1) || turns > 3 {
                        return Err(broken("sent a wrong shape"));
                    }
                    size = Some(shape);
                    canvas.turned(parse::orientation(i64::from(turns)));
                }
                b'P' => {
                    let key = reader.read_u8().await? != 0;
                    let length = reader.read_u32().await? as usize;
                    let size = size.ok_or_else(|| broken("sent no shape"))?;
                    if !(1..=MAX_PICTURE).contains(&length) {
                        return Err(broken("sent a picture of a wrong length"));
                    }
                    picture.resize(length, 0);
                    reader.read_exact(&mut picture).await?;
                    canvas.picture(size, key, Instant::now(), &picture);
                }
                b'N' => {
                    canvas.give_up();
                    return Ok(());
                }
                _ => return Err(broken("sent something unknown")),
            }
            kind = reader.read_u8().await?;
        }
    };
    let wishes = async {
        loop {
            wish.notified().await;
            if let Err(error) = writer.write_all(b"K").await {
                return Err(error.into());
            }
        }
    };
    let ended = tokio::select! {
        ended = pictures => ended,
        ended = wishes => ended,
    };
    // Told that its input ended, the program lets go of the encoder and goes.
    drop(writer);
    session.forget_helper();
    canvas.count_failure();
    ended
}
