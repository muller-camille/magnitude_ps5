//! The PS5's workers: a payload starts no process, so each worker role runs on a thread of the
//! service, over a Unix socket pair in place of its standard streams, and is retired by joining
//! that thread. Nothing contains it: it shares the service's memory and its crash, and it stops
//! where it next reads or writes its transport, which its kill shuts down.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;

use anyhow::Context;
use magnitude_engine::worker::protocol::{HostMessage, WorkerMessage};
use magnitude_engine::worker::transport::FramedTransport;

use super::WorkerRole;

/// What a worker is started from: its role. Its share of the machine is the service's own
/// (`seismic::threads::set_share` is the process's), which a thread of it cannot set apart.
#[derive(Clone, Copy, Debug)]
pub struct WorkerCommand {
    pub(super) role: WorkerRole,
}

/// A worker running on a thread of the service, with the API the service drives a worker
/// process by (`std::process::Child`'s): its id, its exit observed, its kill and its wait.
pub struct InProcessWorker {
    id: u32,
    /// Taken once it is joined.
    thread: Option<JoinHandle<i32>>,
    status: Option<ExitStatus>,
    /// The worker's end of its transport, shared with it: shut down, the worker's next read
    /// ends and its next write fails, and it ends.
    transport: UnixStream,
}

/// Worker ids, which a process id names elsewhere: from 1, unique for the service's life.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

impl InProcessWorker {
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Its exit status, once its thread has ended; none while it runs.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        match self.thread.as_ref().map(JoinHandle::is_finished) {
            Some(true) => self.wait().map(Some),
            Some(false) => Ok(None),
            None => Ok(self.status),
        }
    }

    /// Stops it: its transport is shut down, which ends it at its next read or write.
    pub fn kill(&mut self) -> std::io::Result<()> {
        if self.status.is_some() {
            return Ok(());
        }
        match self.transport.shutdown(std::net::Shutdown::Both) {
            // Already shut down by the worker's own end.
            Err(error) if error.kind() == std::io::ErrorKind::NotConnected => Ok(()),
            outcome => outcome,
        }
    }

    /// Waits for its thread to end: its exit status, its code as a process's would carry it.
    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        if let Some(thread) = self.thread.take() {
            // A panic ends the service with it (`seismic::threads::spawn`), so a join is the
            // worker's own end.
            let code = thread
                .join()
                .unwrap_or_else(|_| unreachable!("a seismic thread's panic ends the process"));
            self.status = Some(ExitStatus::from_raw((code & 0xff) << 8));
        }
        Ok(self.status.expect("a joined worker has its status"))
    }
}

/// A worker started on a thread, with the host's ends of its streams.
pub(super) struct Started {
    pub(super) process: InProcessWorker,
    pub(super) stdin: UnixStream,
    pub(super) ipc_read: UnixStream,
    pub(super) stderr: UnixStream,
}

#[cfg(target_vendor = "sie")]
impl From<Started> for super::BlockingChild {
    fn from(started: Started) -> Self {
        let Started { process, stdin, ipc_read, stderr } = started;
        Self { process, stdin, ipc_read, stderr }
    }
}

/// Start `command`'s role on a thread, with the host's ends of its transport and of its
/// diagnostics, which end when it does: its own reports go to the service's standard error.
pub(super) fn start(command: WorkerCommand) -> anyhow::Result<Started> {
    let WorkerCommand { role } = command;
    let (host, worker) = UnixStream::pair().context("failed to pair a worker's transport")?;
    let (diagnostics, worker_diagnostics) =
        UnixStream::pair().context("failed to pair a worker's diagnostics")?;
    let kill = worker.try_clone().context("failed to share a worker's transport")?;
    let ipc_read = host.try_clone().context("failed to share a worker's transport")?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let thread = seismic::threads::spawn(format!("magnitude-{}-{id}", role.subcommand()), move || {
        // Held until the role ends: the host reads its end then.
        let _diagnostics = worker_diagnostics;
        let reader = BufReader::new(worker.try_clone().unwrap_or_else(|error| {
            panic!("invariant violated: a socket of this process is shared: {error}")
        }));
        match role {
            WorkerRole::Inference => crate::residency::worker::serve_inference_worker(
                FramedTransport::<_, _, HostMessage, WorkerMessage>::new(reader, worker),
            ),
        }
    })
    .context("failed to start a worker's thread")?;
    Ok(Started {
        process: InProcessWorker {
            id,
            thread: Some(thread),
            status: None,
            transport: kill,
        },
        stdin: host,
        ipc_read,
        stderr: diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn inference() -> Started {
        start(WorkerCommand { role: WorkerRole::Inference }).expect("a worker starts")
    }

    /// A killed worker ends at its next read as one whose host is lost, its diagnostics with
    /// it, and its end stays observed.
    #[test]
    fn a_killed_worker_ends() {
        let Started { mut process, stdin: _stdin, ipc_read: _ipc_read, mut stderr } = inference();
        process.kill().unwrap();
        let status = process.wait().unwrap();
        assert!(status.success(), "a worker whose host is lost ends as a process would: {status}");
        assert_eq!(process.try_wait().unwrap(), Some(status));
        assert_eq!(stderr.read_to_end(&mut Vec::new()).unwrap(), 0);
        process.kill().unwrap();
    }

    /// A worker whose host dropped its ends ends, and each worker has its own id.
    #[test]
    fn a_worker_whose_host_is_gone_ends() {
        let Started { mut process, stdin, ipc_read, .. } = inference();
        let other = inference();
        assert_ne!(process.id(), other.process.id());
        drop((stdin, ipc_read, other));
        assert!(process.wait().unwrap().success());
    }
}
