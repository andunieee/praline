#[cfg(target_os = "android")]
mod android;
mod app;
mod engine;
mod fmt;
mod insets;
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
    use freya_winit::renderer::NativeEvent;
    use winit::{event_loop::EventLoop, platform::android::EventLoopBuilderExtAndroid};

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    crate::install_crypto_provider();

    let event_loop = EventLoop::<NativeEvent>::with_user_event()
        .with_android_app(droid_app.clone())
        .build()
        .expect("Failed to build event loop");

    crate::android::install_proxy(event_loop.create_proxy());

    launch(
        LaunchConfig::new()
            .with_plugin(AndroidPlugin::new(droid_app))
            .with_window(WindowConfig::new(app))
            .with_event_loop(event_loop),
    )
}
