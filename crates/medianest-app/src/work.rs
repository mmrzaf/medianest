//! Running blocking work away from the interface.

use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, mpsc};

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

type Job = Box<dyn FnOnce() + Send>;

/// Runs `work` after every earlier [`serial`] job has finished, on one
/// thread. Opening and closing libraries go through here: a library is held
/// by a lock until it is closed, so reopening it must not overtake closing it.
pub fn serial<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = Option<T>> {
    static QUEUE: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("medianest-serial".into())
            .spawn(move || receiver.into_iter().for_each(|job| job()))
            .inspect_err(|error| tracing::error!(%error, "could not start the library worker"))
            .ok()
            .map(|_| sender)
    });
    let (sender, receiver) = oneshot::channel();
    if let Some(queue) = queue {
        let job: Job = Box::new(move || {
            // A panic in one job must not take the worker, and every later
            // open and close, with it: the caller learns of it as `None`.
            if let Ok(done) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
                let _ = sender.send(done);
            }
        });
        if queue.send(job).is_err() {
            tracing::error!("the library worker stopped");
        }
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use iced::futures::executor::block_on;

    use super::*;

    #[test]
    fn serial_jobs_run_one_after_another_in_order_and_survive_a_panic() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let waits: Vec<_> = (0..20)
            .map(|n| {
                let order = Arc::clone(&order);
                serial(move || {
                    // A slow early job must not be overtaken by a later one.
                    if n == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                    }
                    assert!(n != 7, "a job that fails");
                    order.lock().expect("lock").push(n);
                    n
                })
            })
            .collect();
        let results: Vec<_> = waits.into_iter().map(block_on).collect();
        assert_eq!(results[7], None, "the panic is reported, not propagated");
        let expected: Vec<_> = (0..20).filter(|n| *n != 7).collect();
        assert_eq!(*order.lock().expect("lock"), expected);
        assert_eq!(block_on(serial(|| 5)), Some(5), "the worker is still alive");
    }
}
