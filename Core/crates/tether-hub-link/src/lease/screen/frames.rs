//! Whole messages on the byte stream of a circuit: one byte for the kind, the length, the bytes.
//! The hub makes one WebSocket message of each and looks at nothing but the kind.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{MAX_PICTURE, MAX_TEXT};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(Vec<u8>),
    Picture(Vec<u8>),
    /// From the hub: the client answered a ping lately.
    Alive,
    /// The last text; the Mac sends nothing after it.
    Last(Vec<u8>),
}

const TEXT: u8 = 1;
const PICTURE: u8 = 2;
const ALIVE: u8 = 3;
const LAST: u8 = 4;

pub async fn send(stream: &mut (impl AsyncWrite + Unpin), frame: &Frame) -> io::Result<()> {
    let (kind, bytes): (u8, &[u8]) = match frame {
        Frame::Text(bytes) => (TEXT, bytes),
        Frame::Picture(bytes) => (PICTURE, bytes),
        Frame::Alive => (ALIVE, &[]),
        Frame::Last(bytes) => (LAST, bytes),
    };
    let length = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    // One write for the head, so that a short message is not three.
    let mut head = [0; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&length.to_be_bytes());
    if bytes.len() <= 1024 {
        stream.write_all(&[&head[..], bytes].concat()).await?;
    } else {
        stream.write_all(&head).await?;
        stream.write_all(bytes).await?;
    }
    stream.flush().await
}

/// The next message, or an error for one that is longer than its kind may be, before any of it is
/// read. `text` is the longest text; without `pictures` none is taken.
pub async fn receive(
    stream: &mut (impl AsyncRead + Unpin),
    text: usize,
    pictures: bool,
) -> io::Result<Frame> {
    let kind = stream.read_u8().await?;
    let length = stream.read_u32().await? as usize;
    let limit = match kind {
        TEXT | LAST => text.min(MAX_TEXT),
        PICTURE if pictures => MAX_PICTURE,
        ALIVE => 0,
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    if length > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).await?;
    Ok(match kind {
        TEXT => Frame::Text(bytes),
        PICTURE => Frame::Picture(bytes),
        LAST => Frame::Last(bytes),
        _ => Frame::Alive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messages_come_back_whole_and_a_long_one_is_refused_by_its_length() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        for frame in [
            Frame::Text(b"{}".to_vec()),
            Frame::Picture(vec![7; 100_000]),
            Frame::Alive,
            Frame::Last(b"bye".to_vec()),
        ] {
            send(&mut a, &frame).await.unwrap();
            assert_eq!(receive(&mut b, 16, true).await.unwrap(), frame);
        }
        // Only the head was sent: nothing waits for the bytes it promises.
        a.write_all(&[TEXT, 0xff, 0xff, 0xff, 0xff]).await.unwrap();
        assert!(receive(&mut b, 16, true).await.is_err());
        let (mut a, mut b) = tokio::io::duplex(64);
        send(&mut a, &Frame::Picture(vec![1])).await.unwrap();
        assert!(receive(&mut b, 16, false).await.is_err());
    }
}
