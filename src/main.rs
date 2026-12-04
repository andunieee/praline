use freya::prelude::{LaunchConfig, WindowConfig, launch};

fn main() {
    env_logger::init();
    praline::install_crypto_provider();
    launch(
        LaunchConfig::new().with_window(
            WindowConfig::new(praline::app)
                .with_title(praline::NAME)
                .with_size(420., 820.),
        ),
    )
}
