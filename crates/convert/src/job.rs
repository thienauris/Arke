//! Runs a conversion or an action on a background thread, for a UI to follow.

use super::actions::{self, Action, ActionSettings};
use super::extensions::{self, ExtensionCommand};
use super::{Plan, Report, Tools, execute};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// What a [`Job`] sends.
#[derive(Clone, Debug)]
pub enum Event {
    /// `done` of `total` files are finished; `source` is the latest one.
    Progress {
        /// Files finished, failed ones included.
        done: usize,
        /// Files in the job.
        total: usize,
        /// The file that just finished.
        source: PathBuf,
    },
    /// The last event.
    Finished(Report),
}

/// A running job. Dropping it does not stop the work: call [`Job::cancel`].
#[derive(Debug)]
pub struct Job {
    cancel: Arc<AtomicBool>,
    events: flume::Receiver<Event>,
}

impl Job {
    /// Kills a running engine and skips the files not started; `Finished` still arrives.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Progress, then one `Finished`. Use `recv_async` from a UI task.
    pub fn events(&self) -> &flume::Receiver<Event> {
        &self.events
    }

    /// Blocks until the job ends. `None` if the worker died.
    pub fn wait(&self) -> Option<Report> {
        self.events.iter().find_map(|event| match event {
            Event::Finished(report) => Some(report),
            Event::Progress { .. } => None,
        })
    }
}

fn start(
    work: impl FnOnce(&Arc<AtomicBool>, &flume::Sender<Event>) -> Report + Send + 'static,
) -> std::io::Result<Job> {
    let cancel = Arc::new(AtomicBool::new(false));
    let (sender, events) = flume::unbounded();
    let flag = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("arke-convert".into())
        .spawn(move || {
            let report = work(&flag, &sender);
            // Nobody listening any more is fine: the files are written either way.
            let _ = sender.send(Event::Finished(report));
        })?;
    Ok(Job { cancel, events })
}

fn report_progress(sender: &flume::Sender<Event>, done: usize, total: usize, source: PathBuf) {
    // As above: a dropped receiver does not matter.
    let _ = sender.send(Event::Progress {
        done,
        total,
        source,
    });
}

/// [`execute`] on a background thread.
pub fn spawn(plan: Plan) -> std::io::Result<Job> {
    start(move |cancel, sender| {
        execute(&plan, cancel, |done, total, source| {
            report_progress(sender, done, total, source.to_path_buf());
        })
    })
}

/// [`extensions::run`] on a background thread.
pub fn spawn_command(
    command: ExtensionCommand,
    paths: Vec<PathBuf>,
    answers: HashMap<String, String>,
) -> std::io::Result<Job> {
    start(move |cancel, sender| {
        extensions::run(&command, &paths, &answers, cancel, |done, total, source| {
            report_progress(sender, done, total, source.to_path_buf());
        })
    })
}

/// [`actions::execute`] on a background thread.
pub fn spawn_action(
    action: Action,
    paths: Vec<PathBuf>,
    settings: ActionSettings,
    tools: Tools,
) -> std::io::Result<Job> {
    start(move |cancel, sender| {
        actions::execute(
            action,
            &paths,
            &settings,
            &tools,
            cancel,
            |done, total, source| report_progress(sender, done, total, source.to_path_buf()),
        )
    })
}
