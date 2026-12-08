use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::Instant;

use serde::Serialize;

use super::retention::Archiver;
use super::{CAPTURE_QUEUE, FLUSH_INTERVAL, Frame, Timeline};

type Control = Box<dyn FnOnce(&mut Timeline, io::Result<()>) + Send>;

enum TimelineJob<S> {
    Capture(Arc<S>, u64),
    Control(Control),
    Reset(S, mpsc::Sender<io::Result<Frame>>),
}

/// The bounded queue preserves every simulation tick in order, including during a slow flush.
pub(crate) struct TimelineWorker<S> {
    jobs: SyncSender<TimelineJob<S>>,
    pub(super) commits: Receiver<io::Result<Frame>>,
}

impl<S: Serialize + Send + Sync + 'static> TimelineWorker<S> {
    pub(crate) fn start(mut timeline: Timeline) -> io::Result<Self> {
        let (sender, jobs) = mpsc::sync_channel::<TimelineJob<S>>(CAPTURE_QUEUE);
        let (committed, commits) = mpsc::channel();
        std::thread::Builder::new()
            .name("sycho-timeline".into())
            .spawn(move || {
                let mut deadline = None::<Instant>;
                let mut capture_failed = false;
                let mut archiver = Archiver::default();
                loop {
                    let job = if let Some(at) = deadline {
                        let remaining = at.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            Err(RecvTimeoutError::Timeout)
                        } else {
                            jobs.recv_timeout(remaining)
                        }
                    } else {
                        jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    };
                    match job {
                        Ok(TimelineJob::Capture(state, at_ms)) => {
                            if capture_failed {
                                continue;
                            }
                            if let Err(err) = timeline.stage(state.as_ref(), at_ms) {
                                let _ = committed.send(Err(err));
                                capture_failed = true;
                                continue;
                            }
                            deadline.get_or_insert_with(|| Instant::now() + FLUSH_INTERVAL);
                        }
                        Ok(TimelineJob::Control(operation)) => {
                            let flushed = timeline.flush();
                            timeline.adopt_ready_seek_index();
                            operation(&mut timeline, flushed);
                            deadline = None;
                        }
                        Ok(TimelineJob::Reset(state, reply)) => {
                            let result = timeline.reset(&state);
                            if result.is_ok() {
                                deadline = None;
                                capture_failed = false;
                            }
                            let _ = reply.send(result);
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            deadline = None;
                            match timeline.flush() {
                                Ok(()) => {
                                    timeline.adopt_ready_seek_index();
                                    if let Err(err) = archiver.after_flush(&mut timeline) {
                                        eprintln!("could not compact timeline: {err}");
                                    }
                                    if let Some(frame) = timeline.position() {
                                        let _ = committed.send(Ok(frame));
                                    }
                                }
                                Err(err) => {
                                    let _ = committed.send(Err(err));
                                    // Keep the pending batch and accept explicit checkpoint retries.
                                    capture_failed = true;
                                }
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            if let Err(err) = timeline.flush() {
                                eprintln!("could not flush timeline: {err}");
                            }
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            jobs: sender,
            commits,
        })
    }

    pub(crate) fn capture(&self, state: Arc<S>, at_ms: u64) -> io::Result<()> {
        self.send(TimelineJob::Capture(state, at_ms))
    }

    pub(crate) fn commits(&self) -> impl Iterator<Item = io::Result<Frame>> + '_ {
        self.commits.try_iter()
    }

    pub(crate) fn request<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Timeline) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let (reply, result) = mpsc::channel();
        self.send(TimelineJob::Control(Box::new(move |timeline, flushed| {
            let _ = reply.send(flushed.and_then(|()| operation(timeline)));
        })))?;
        result
            .recv()
            .map_err(|_| io::Error::other("timeline writer stopped"))?
    }

    pub(crate) fn reset(&self, snapshot: S) -> io::Result<Frame> {
        let (reply, result) = mpsc::channel();
        self.send(TimelineJob::Reset(snapshot, reply))?;
        result
            .recv()
            .map_err(|_| io::Error::other("timeline writer stopped"))?
    }

    fn send(&self, job: TimelineJob<S>) -> io::Result<()> {
        self.jobs
            .send(job)
            .map_err(|_| io::Error::other("timeline writer stopped"))
    }
}
