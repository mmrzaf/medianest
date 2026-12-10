//! Running blocking work away from the interface.

use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use iced::futures::channel::oneshot;

/// Runs `work` on its own thread. `None` if the thread could not start or
/// the work panicked.
pub fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    let (sender, receiver) = oneshot::channel();
    let started = std::thread::Builder::new()
        .name("medianest-work".into())
        .spawn(move || {
            // The interface may have stopped waiting; the result is then moot.
            let _ = sender.send(work());
        });
    if let Err(error) = &started {
        tracing::error!(%error, "could not start a worker thread");
    }
    async move { receiver.await.ok() }
}

/// A channel a subscription listens to, told apart from others by its id.
#[derive(Debug)]
pub struct Feed<T> {
    id: u64,
    pub receiver: async_channel::Receiver<T>,
}

impl<T> Feed<T> {
    #[must_use]
    pub fn new(receiver: async_channel::Receiver<T>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            receiver,
        }
    }
}

impl<T> Clone for Feed<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            receiver: self.receiver.clone(),
        }
    }
}

/// Everything waiting on `receiver` each time something arrives, so a burst
/// of results is taken in, and drawn, once.
pub fn batches<T: Send + 'static>(
    receiver: async_channel::Receiver<T>,
) -> impl iced::futures::Stream<Item = Vec<T>> {
    iced::futures::stream::unfold(receiver, |receiver| async move {
        let first = receiver.recv().await.ok()?;
        let mut batch = vec![first];
        while let Ok(more) = receiver.try_recv() {
            batch.push(more);
        }
        Some((batch, receiver))
    })
}

impl<T> Hash for Feed<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}
