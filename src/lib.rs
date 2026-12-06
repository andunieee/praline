#[cfg(target_os = "android")]
mod android;
mod animated;
mod app;
mod back;
mod engine;
mod fmt;
mod insets;
mod keypad;
mod links;
#[cfg(any(target_os = "android", test))]
mod ndef;
#[cfg(target_os = "android")]
mod nfc;
#[cfg(any(target_os = "android", test))]
mod qr;
mod scan;
#[cfg(target_os = "android")]
mod scanner;
mod screens;
mod skin;
mod state;
mod ui;

pub use app::app;

/// What the app is called: the build for test money says so.
pub const NAME: &str = if engine::TEST_MONEY {
    "Praline Test"
} else {
    "Praline"
};

/// Select rustls' process-wide crypto provider.
///
/// Both `ring` (through iroh and cdk's reqwest) and `aws-lc-rs` (through cassis-wallet) end up in
/// the dependency graph, so rustls cannot pick a provider from its crate features and panics on
/// first use. `ring` is the one iroh requires, so install it explicitly; this is idempotent and
/// cheap to call from every entry point.
pub fn install_crypto_provider() {
    use std::sync::Once;

    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        if rustls::crypto::ring::default_provider()
            .install_default()
            .is_err()
        {
            log::warn!("a rustls crypto provider was already installed");
        }
    });
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(droid_app: winit::platform::android::activity::AndroidApp) {
    use freya::{
        android::AndroidPlugin,
        prelude::{LaunchConfig, WindowConfig, launch},
    };
    use winit::{event_loop::EventLoop, platform::android::EventLoopBuilderExtAndroid};

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    crate::install_crypto_provider();

    // winit builds at most one event loop per process, but Android may destroy and recreate the
    // Activity while the process lives. If that happens there is nothing to run here: return so
    // android-activity finishes the Activity, and `MainActivity.onDestroy` ends the process so the
    // next launch starts with a fresh event loop.
    let event_loop = match EventLoop::builder()
        .with_android_app(droid_app.clone())
        .build()
    {
        Ok(event_loop) => event_loop,
        Err(err) => {
            log::error!("Failed to build event loop: {err}");
            return;
        }
    };

    launch(
        LaunchConfig::new()
            .with_plugin(AndroidPlugin::new(droid_app))
            .with_window(WindowConfig::new(app))
            .with_event_loop(event_loop)
            .with_task(|handle| {
                crate::android::install_handle(handle);
                async {}
            }),
    )
}
