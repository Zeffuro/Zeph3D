#![forbid(unsafe_code)]

#[cfg(feature = "scopes")]
#[doc(hidden)]
pub use tracing;

#[cfg(feature = "tracy")]
use tracing_tracy::client::Client;

#[cfg(feature = "scopes")]
#[macro_export]
macro_rules! scope {
    ($name:literal) => {
        let _zeph_span = $crate::tracing::info_span!(target: "zeph3d", $name).entered();
    };
}

#[cfg(not(feature = "scopes"))]
#[macro_export]
macro_rules! scope {
    ($name:literal) => {};
}

#[cfg(feature = "tracy")]
pub fn start(wait: Option<std::time::Duration>) -> anyhow::Result<()> {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    use anyhow::{Context, ensure};
    use tracing_subscriber::{Layer, filter::filter_fn, layer::SubscriberExt};

    let layer = tracing_tracy::TracyLayer::default()
        .with_filter(filter_fn(|metadata| metadata.target() == "zeph3d"));
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer))
        .context("install Tracy profiling subscriber")?;
    if let Some(timeout) = wait {
        let start = Instant::now();
        while !Client::is_connected() {
            ensure!(
                start.elapsed() < timeout,
                "timed out waiting for a local Tracy collector"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

#[inline]
pub fn frame_mark(_gpu_ns: Option<f64>) {
    #[cfg(feature = "tracy")]
    if let Some(client) = Client::running() {
        if let Some(gpu_ns) = _gpu_ns {
            client.plot(
                tracing_tracy::client::plot_name!("GPU frame passes (ms)"),
                gpu_ns / 1e6,
            );
        }
        client.frame_mark();
    }
}
