//! Threads and tasks.
//!
//! All app state lives on the UI thread, as in a Qt app. Network and D-Bus
//! work runs on a small tokio runtime; UI-thread code awaits it with
//! [`run`], inside tasks started with [`spawn_local`] (which run on Slint's
//! event loop and may hold non-`Send` state).

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;
use std::time::Duration;

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("kexp-io")
        .enable_all()
        .build()
        .expect("tokio runtime")
});

pub fn runtime() -> &'static tokio::runtime::Runtime {
    &RUNTIME
}

/// Run `future` on the I/O runtime and wait for its result from any executor.
pub async fn run<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match RUNTIME.spawn(future).await {
        Ok(output) => output,
        Err(err) => std::panic::resume_unwind(err.into_panic()),
    }
}

pub async fn sleep(duration: Duration) {
    run(async move { tokio::time::sleep(duration).await }).await
}

type LocalFuture = Pin<Box<dyn Future<Output = ()>>>;
type Spawner = Box<dyn Fn(LocalFuture)>;

thread_local! {
    /// Tests replace Slint's event loop with their own local executor.
    static SPAWNER: RefCell<Option<Spawner>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub fn set_local_spawner(spawner: impl Fn(LocalFuture) + 'static) {
    SPAWNER.with(|s| *s.borrow_mut() = Some(Box::new(spawner)));
}

/// Start a task on the UI thread.
pub fn spawn_local(future: impl Future<Output = ()> + 'static) {
    let future: LocalFuture = Box::pin(future);
    let leftover = SPAWNER.with(|s| match &*s.borrow() {
        Some(spawn) => {
            spawn(future);
            None
        }
        None => Some(future),
    });
    if let Some(future) = leftover
        && let Err(err) = slint::spawn_local(future) {
            log::error!("could not start a task: {err}");
        }
}

/// Run `f` on the UI thread, from any thread.
pub fn on_ui_thread(f: impl FnOnce() + Send + 'static) {
    if let Err(err) = slint::invoke_from_event_loop(f) {
        log::debug!("event loop gone: {err}");
    }
}
