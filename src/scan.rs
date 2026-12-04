//! The QR scanner as the screens show it: a viewfinder that shows the camera.
//! Scanning works on Android only (see [`crate::scanner`]); elsewhere the viewfinder is only drawn.

use freya::{animation::*, prelude::*};

use crate::ui::*;

/// The side of the viewfinder a screen shows.
pub const VIEWFINDER: f32 = 220.;

/// A square of `size` with the camera in it, and the scanner's corners and line over it. The
/// camera runs for as long as it is on screen.
#[derive(PartialEq)]
pub struct Viewfinder {
    pub size: f32,
}

impl Component for Viewfinder {
    fn render(&self) -> impl IntoElement {
        let scan_line = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0., 1.)
                .time(1600)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });
        let progress = scan_line.get().value();
        let inner = self.size - 48.;

        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(28.)
            .overflow(Overflow::Clip)
            .background(palette().surface_tertiary)
            .center()
            .child(feed().into_element())
            .child(corner(true, true))
            .child(corner(true, false))
            .child(corner(false, true))
            .child(corner(false, false))
            .child(
                rect()
                    .position(
                        Position::new_absolute()
                            .top(24. + progress * inner)
                            .left(24.),
                    )
                    .width(Size::px(inner))
                    .height(Size::px(2.))
                    .background(ACCENT)
                    .shadow(Shadow::new().blur(12.).color(ACCENT)),
            )
    }
}

#[cfg(target_os = "android")]
fn feed() -> CameraFeed {
    CameraFeed
}

#[cfg(not(target_os = "android"))]
fn feed() -> Rect {
    rect().center().child(icon(
        freya::icons::lucide::qr_code(),
        64.,
        Color::from_af32rgb(0.15, 255, 255, 255),
    ))
}

/// The camera, filling the viewfinder. It runs for as long as this is on screen.
#[cfg(target_os = "android")]
#[derive(PartialEq)]
struct CameraFeed;

#[cfg(target_os = "android")]
impl Component for CameraFeed {
    fn render(&self) -> impl IntoElement {
        use crate::scanner::{self, Preview};

        let preview = use_hook(|| Preview {
            frame: State::create(None),
            error: State::create(None),
            progress: State::create(None),
        });
        use_hook(move || scanner::start(preview));
        use_drop(move || scanner::stop_for(preview));

        let fill = rect()
            .position(Position::new_absolute().top(0.).left(0.))
            .width(Size::fill())
            .height(Size::fill());

        if let Some(error) = preview.error.read().clone() {
            return fill
                .center()
                .padding(28.)
                .child(
                    label()
                        .font_size(13.)
                        .color(palette().text_secondary)
                        .text_align(TextAlign::Center)
                        .text(error),
                )
                .into_element();
        }
        let progress = preview
            .progress
            .read()
            .filter(|&(_, total)| total > 0)
            .map(|(known, total)| parts_read(known, total));
        match preview.frame.read().clone() {
            Some(frame) => fill
                .child(
                    image(frame)
                        .width(Size::fill())
                        .height(Size::fill())
                        .aspect_ratio(AspectRatio::Max)
                        .image_cover(ImageCover::Center)
                        .sampling_mode(SamplingMode::Bilinear),
                )
                .maybe_child(progress)
                .into_element(),
            None => fill.center().child(loading()).into_element(),
        }
    }
}

/// How much of an animated code was read, along the bottom of the viewfinder.
#[cfg(target_os = "android")]
fn parts_read(known: usize, total: usize) -> Rect {
    let done = known.min(total) as f32 / total as f32;
    rect()
        .position(Position::new_absolute().bottom(0.).left(0.))
        .width(Size::fill())
        .padding((8., 24., 14., 24.))
        .spacing(6.)
        .background(Color::BLACK.with_a(140))
        .cross_align(Alignment::center())
        .child(
            label()
                .font_size(12.)
                .color(Color::WHITE)
                .text(format!("Animated code · {known}/{total}")),
        )
        .child(
            rect()
                .width(Size::fill())
                .height(Size::px(4.))
                .corner_radius(2.)
                .background(Color::WHITE.with_a(60))
                .child(
                    rect()
                        .width(Size::percent(done * 100.))
                        .height(Size::fill())
                        .corner_radius(2.)
                        .background(ACCENT),
                ),
        )
}

fn corner(top: bool, left: bool) -> Rect {
    const LEN: f32 = 34.;
    const THICK: f32 = 4.;
    const INSET: f32 = 18.;

    let position = Position::new_absolute();
    let position = if top {
        position.top(INSET)
    } else {
        position.bottom(INSET)
    };
    let position = if left {
        position.left(INSET)
    } else {
        position.right(INSET)
    };

    let bar = |x: f32, y: f32, w: f32, h: f32| {
        rect()
            .position(Position::new_absolute().left(x).top(y))
            .width(Size::px(w))
            .height(Size::px(h))
            .corner_radius(2.)
            .background(ACCENT)
    };

    rect()
        .position(position)
        .width(Size::px(LEN))
        .height(Size::px(LEN))
        .child(bar(0., if top { 0. } else { LEN - THICK }, LEN, THICK))
        .child(bar(if left { 0. } else { LEN - THICK }, 0., THICK, LEN))
}
