//! The three functions that the app sees.

use std::sync::{Arc, Mutex, PoisonError};

use napi_derive_ohos::napi;
use napi_ohos::{
    Error, Result, Status,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use crate::Core;

static CORE: Mutex<Option<Arc<Core>>> = Mutex::new(None);

fn wrong(e: anyhow::Error) -> Error {
    Error::new(Status::GenericFailure, format!("{e:#}"))
}

/// There is one at a time. `on` is called in the thread that calls this.
#[napi]
pub fn start(config: String, on: ThreadsafeFunction<String, (), String, Status, false>) -> Result<()> {
    stop();
    let core = crate::start(&config, move |said| {
        on.call(said, ThreadsafeFunctionCallMode::NonBlocking);
    });
    *CORE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(core.map_err(wrong)?));
    Ok(())
}

#[napi]
pub fn ask(what: String) -> Result<String> {
    let core = CORE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let core = core.ok_or_else(|| Error::new(Status::GenericFailure, "it has not started".to_owned()))?;
    crate::ask(&core, &what).map_err(wrong)
}

#[napi]
pub fn stop() {
    let core = CORE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(c) = core {
        c.end();
    }
}
