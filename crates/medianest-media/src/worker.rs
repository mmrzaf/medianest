//! The media worker: a helper process that runs the C libraries MediaNest
//! reads media with (libheif for HEIF and AVIF, GStreamer for video).
//!
//! A malformed file can make a C decoder crash or hang. Run in a helper, that
//! costs one helper process, which is killed and replaced, never MediaNest.
//! Decoders written in safe Rust run in MediaNest itself.
//!
//! The helper is MediaNest's own executable started with [`HELPER_FLAG`]. It
//! reads one request per line as JSON and answers with one JSON line, followed
//! by the raw RGBA pixels of each image the answer announces.

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use image::RgbaImage;
use medianest_core::PathBytes;
use serde::{Deserialize, Serialize};

use crate::decode::{self, Size};
use crate::video::{self, Streams};

/// Command-line flag that turns a MediaNest executable into a media worker.
pub const HELPER_FLAG: &str = "--medianest-media-worker";

/// Helpers kept running between requests.
const IDLE_HELPERS: usize = 4;

/// What the worker is asked to do.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Request {
    /// Decodes a HEIF or AVIF image.
    DecodeHeif { path: PathBytes, size: Size },
    /// Reads a video's length and picture size by opening it with GStreamer.
    VideoStreams { path: PathBytes },
    /// Decodes the frames at these times, upright, at most `max_edge` pixels
    /// on their longer side.
    VideoFrames {
        path: PathBytes,
        times_ms: Vec<u64>,
        max_edge: u32,
    },
}

/// The worker's answer.
#[derive(Debug)]
pub(crate) enum Reply {
    Images(Vec<RgbaImage>),
    Streams(Streams),
}

/// The JSON line of an answer. `Images` is followed by the pixels.
#[derive(Debug, Serialize, Deserialize)]
enum Header {
    Images(Vec<(u32, u32)>),
    Streams(Streams),
    Failed(String),
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("could not start the media worker: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Failed(String),
    #[error("reading the file took too long and was stopped")]
    Timeout,
    #[error("the media worker stopped unexpectedly")]
    Crashed,
}

/// Runs a request here, in this process.
fn execute(request: Request) -> Result<Reply, String> {
    match request {
        Request::DecodeHeif { path, size } => {
            let image = decode::decode_heif(&path.to_path_buf()).map_err(|e| e.to_string())?;
            Ok(Reply::Images(vec![decode::fit(image, size)]))
        }
        Request::VideoStreams { path } => video::streams(&path.to_path_buf()).map(Reply::Streams),
        Request::VideoFrames {
            path,
            times_ms,
            max_edge,
        } => video::frames(&path.to_path_buf(), &times_ms, max_edge).map(Reply::Images),
    }
}

/// Where requests run.
#[derive(Clone, Debug)]
pub enum Isolation {
    /// In helper processes started from an executable.
    Helper(Arc<HelperPool>),
    /// In this process. For tests and tools that accept the risk.
    InProcess,
}

impl Isolation {
    /// Helpers started from the running executable, which must call
    /// [`run_helper_if_requested`] first thing in `main`.
    pub fn helper() -> std::io::Result<Self> {
        Ok(Self::Helper(Arc::new(HelperPool::new(
            std::env::current_exe()?,
        ))))
    }

    pub(crate) fn run(&self, request: Request) -> Result<Reply, WorkerError> {
        match self {
            Self::Helper(pool) => pool.run(&request),
            Self::InProcess => execute(request).map_err(WorkerError::Failed),
        }
    }
}

/// Runs the worker loop when the process was started with [`HELPER_FLAG`],
/// then exits. Call this first thing in `main` of every binary that uses
/// [`Isolation::helper`]. Returns normally otherwise.
pub fn run_helper_if_requested() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == HELPER_FLAG)
    {
        let code = i32::from(helper_loop().is_err());
        std::process::exit(code);
    }
}

fn helper_loop() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut output = BufWriter::new(std::io::stdout().lock());
    for line in stdin.lock().lines() {
        let reply = serde_json::from_str::<Request>(&line?)
            .map_err(|error| format!("malformed request: {error}"))
            .and_then(execute);
        let (header, images) = match reply {
            Ok(Reply::Images(images)) => (
                Header::Images(images.iter().map(RgbaImage::dimensions).collect()),
                images,
            ),
            Ok(Reply::Streams(streams)) => (Header::Streams(streams), Vec::new()),
            Err(message) => (Header::Failed(message), Vec::new()),
        };
        serde_json::to_writer(&mut output, &header)?;
        output.write_all(b"\n")?;
        for image in images {
            output.write_all(image.as_raw())?;
        }
        output.flush()?;
    }
    Ok(())
}

/// Reads one answer from a helper's output.
fn read_reply(reader: &mut impl BufRead) -> Option<Result<Reply, String>> {
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    match serde_json::from_str::<Header>(&line).ok()? {
        Header::Failed(message) => Some(Err(message)),
        Header::Streams(streams) => Some(Ok(Reply::Streams(streams))),
        Header::Images(sizes) => {
            let mut images = Vec::with_capacity(sizes.len());
            for (width, height) in sizes {
                let length = u64::from(width) * u64::from(height) * 4;
                let mut pixels = Vec::new();
                reader.take(length).read_to_end(&mut pixels).ok()?;
                images.push(RgbaImage::from_raw(width, height, pixels)?);
            }
            Some(Ok(Reply::Images(images)))
        }
    }
}

struct Helper {
    child: Child,
    stdin: ChildStdin,
    replies: Receiver<Result<Reply, String>>,
}

impl Helper {
    fn spawn(executable: &Path) -> std::io::Result<Self> {
        let mut child = Command::new(executable)
            .arg(HELPER_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("the worker has no input"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("the worker has no output"))?;
        let (sender, replies) = channel();
        std::thread::Builder::new()
            .name("media-worker-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                // A reply that cannot be read ends the helper: it is out of step.
                while let Some(reply) = read_reply(&mut reader) {
                    if sender.send(reply).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            child,
            stdin,
            replies,
        })
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            tracing::debug!(%error, "the media worker had already stopped");
        }
        if let Err(error) = self.child.wait() {
            tracing::warn!(%error, "could not collect the media worker");
        }
    }
}

/// A small pool of media worker processes.
pub struct HelperPool {
    executable: PathBuf,
    idle: Mutex<Vec<Helper>>,
    timeout: Duration,
}

impl std::fmt::Debug for HelperPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HelperPool")
            .field("executable", &self.executable)
            .finish_non_exhaustive()
    }
}

impl HelperPool {
    #[must_use]
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable,
            idle: Mutex::new(Vec::new()),
            timeout: Duration::from_secs(60),
        }
    }

    fn run(&self, request: &Request) -> Result<Reply, WorkerError> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let mut helper = match idle {
            Some(helper) => helper,
            None => Helper::spawn(&self.executable)?,
        };
        let mut line = serde_json::to_vec(request).map_err(std::io::Error::other)?;
        line.push(b'\n');
        helper.stdin.write_all(&line)?;
        helper.stdin.flush()?;
        let result = match helper.replies.recv_timeout(self.timeout) {
            Ok(reply) => reply.map_err(WorkerError::Failed),
            Err(RecvTimeoutError::Timeout) => Err(WorkerError::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(WorkerError::Crashed),
        };
        // A helper that answered, even with an error, is in step and reusable.
        if matches!(result, Ok(_) | Err(WorkerError::Failed(_))) {
            let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
            if idle.len() < IDLE_HELPERS {
                idle.push(helper);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_round_trip_through_the_wire_format() {
        let image = RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([
                u8::try_from(x).unwrap_or(0),
                u8::try_from(y).unwrap_or(0),
                7,
                255,
            ])
        });
        let mut wire = Vec::new();
        serde_json::to_writer(&mut wire, &Header::Images(vec![(3, 2)])).expect("header");
        wire.push(b'\n');
        wire.extend_from_slice(image.as_raw());
        serde_json::to_writer(&mut wire, &Header::Failed("broken".into())).expect("header");
        wire.push(b'\n');
        let mut reader = std::io::Cursor::new(wire);
        match read_reply(&mut reader) {
            Some(Ok(Reply::Images(images))) => assert_eq!(images, vec![image]),
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(read_reply(&mut reader), Some(Err(message)) if message == "broken"));
        assert!(read_reply(&mut reader).is_none());
    }

    #[test]
    fn requests_carry_any_path() {
        let path = PathBytes::from_vec(b"/tmp/caf\xe9 \n.heic".to_vec());
        let request = Request::DecodeHeif {
            path: path.clone(),
            size: Size::ShortSide(360),
        };
        let line = serde_json::to_string(&request).expect("encode");
        assert!(!line.contains('\n'));
        match serde_json::from_str(&line).expect("decode") {
            Request::DecodeHeif { path: back, size } => {
                assert_eq!(back, path);
                assert_eq!(size, Size::ShortSide(360));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
