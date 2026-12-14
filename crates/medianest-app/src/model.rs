//! Getting the recognition model: downloaded once into a staging folder,
//! then checked and installed by the library, which copies it for every
//! library on this computer.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use medianest_service::Library;
use medianest_service::vision::{MODEL_FILES, MODEL_REPOSITORY, MODEL_REVISION, ModelFile};
use sha2::{Digest, Sha256};

/// About how much the model weighs, to say before anyone agrees.
pub const SIZE: &str = "800 MB";

/// Bytes read from the network at a time.
const CHUNK: usize = 256 * 1024;

/// How far a download is, or how it ended.
#[derive(Clone, Debug)]
pub enum Step {
    /// Bytes received, and the bytes known to be coming.
    Received(u64, u64),
    /// Everything is here and the library is checking it.
    Checking,
    /// The installed model's name, or why there is none.
    Finished(Result<String, String>),
}

/// A download under way. Dropping it stops the download.
#[derive(Debug)]
pub struct Download {
    stop: Arc<AtomicBool>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts downloading and installing the model on a thread of its own.
/// Its steps arrive on the receiver; a stopped download ends without a
/// last step.
pub fn download(library: Library) -> (Download, async_channel::Receiver<Step>) {
    let stop = Arc::new(AtomicBool::new(false));
    let (sender, receiver) = async_channel::unbounded();
    let flag = Arc::clone(&stop);
    let spawned = std::thread::Builder::new()
        .name("model-download".to_owned())
        .spawn(move || {
            let folder = staging_folder();
            let fetched = fetch_all(&folder, &flag, &|step| {
                // Progress is only shown; a full channel loses nothing that matters.
                let _ = sender.try_send(step);
            });
            let finished = match fetched {
                Ok(()) if flag.load(Ordering::Relaxed) => None,
                Ok(()) => {
                    let _ = sender.try_send(Step::Checking);
                    Some(
                        library
                            .install_model(&folder)
                            .map_err(|error| error.to_string()),
                    )
                }
                Err(error) => Some(Err(error)),
            };
            if let Err(error) = std::fs::remove_dir_all(&folder)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, folder = %folder.display(), "could not remove the downloaded model");
            }
            if let Some(finished) = finished {
                // The channel has room; it is closed only when nobody waits.
                let _ = sender.try_send(Step::Finished(finished));
            }
        });
    if let Err(error) = spawned {
        let (sender, failed) = async_channel::bounded(1);
        let _ = sender.try_send(Step::Finished(Err(error.to_string())));
        return (Download { stop }, failed);
    }
    (Download { stop }, receiver)
}

/// Where the model is downloaded to before it is checked. The folder is
/// named like the model, which names its install.
fn staging_folder() -> PathBuf {
    let name = MODEL_REPOSITORY
        .rsplit('/')
        .next()
        .unwrap_or(MODEL_REPOSITORY);
    medianest_service::media::folders::cache()
        .join("downloads")
        .join(name)
}

fn fetch_all(folder: &Path, stop: &AtomicBool, report: &dyn Fn(Step)) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    // No limit on the whole download, which can take long on a slow line;
    // a server that stops answering is still noticed.
    let agent = ureq::Agent::config_builder()
        .user_agent(crate::net::USER_AGENT)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .new_agent();
    let mut received = 0;
    let expected: u64 = MODEL_FILES.iter().map(|file| file.bytes).sum();
    for file in MODEL_FILES {
        if !fetch_file(&agent, folder, file, stop, &mut received, expected, report)? {
            return Ok(());
        }
    }
    Ok(())
}

/// Downloads one pinned file. It is kept only if it has exactly the size and
/// SHA-256 it is pinned to; anything else is deleted. Returns false if the
/// download was stopped.
fn fetch_file(
    agent: &ureq::Agent,
    folder: &Path,
    file: ModelFile,
    stop: &AtomicBool,
    received: &mut u64,
    expected: u64,
    report: &dyn Fn(Step),
) -> Result<bool, String> {
    let url = format!(
        "https://huggingface.co/{MODEL_REPOSITORY}/resolve/{MODEL_REVISION}/{}",
        file.name
    );
    let mut response = agent.get(&url).call().map_err(|error| error.to_string())?;
    let target = folder.join(file.name);
    let mut output = std::fs::File::create(&target).map_err(|error| error.to_string())?;
    let mut input = response.body_mut().as_reader();
    let mut buffer = vec![0; CHUNK];
    let mut hasher = Sha256::new();
    let mut size = 0_u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let read = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > file.bytes {
            return Err(format!("{} is larger than expected", file.name));
        }
        hasher.update(&buffer[..read]);
        output
            .write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
        *received += read as u64;
        report(Step::Received(*received, expected));
    }
    let hash = hasher.finalize();
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    if size != file.bytes || hex != file.sha256 {
        return Err(format!(
            "{} is not the file MediaNest expects; the download was discarded",
            file.name
        ));
    }
    output.sync_all().map_err(|error| error.to_string())?;
    Ok(true)
}
