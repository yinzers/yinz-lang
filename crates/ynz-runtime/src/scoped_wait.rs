use crate::sync::{Arc, Condvar, Mutex};

pub(crate) struct ChildFinishGate {
    finished: Mutex<bool>,
    finished_signal: Condvar,
}

impl ChildFinishGate {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(ChildFinishGate {
            finished: Mutex::new(false),
            finished_signal: Condvar::new(),
        })
    }

    fn mark_finished(&self) {
        let mut finished = self
            .finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *finished = true;
        self.finished_signal.notify_all();
    }

    pub(crate) fn wait_until_finished(&self) {
        let mut finished = self
            .finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*finished {
            finished = self
                .finished_signal
                .wait(finished)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    #[cfg(loom)]
    pub(crate) fn wait_without_starving_the_runtime(&self) {
        self.wait_until_finished();
    }

    #[cfg(not(loom))]
    pub(crate) fn wait_without_starving_the_runtime(&self) {
        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| self.wait_until_finished());
            }
            _ => self.wait_until_finished(),
        }
    }
}

pub(crate) struct FinishSignal(pub(crate) Arc<ChildFinishGate>);

impl Drop for FinishSignal {
    fn drop(&mut self) {
        self.0.mark_finished();
    }
}
