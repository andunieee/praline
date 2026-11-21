//! The QR scanner as the screens show it: a viewfinder that shows the camera while it is live, in
//! a screen or over the whole window. Scanning works on Android only (see [`crate::scanner`]);
//! elsewhere the viewfinder is only drawn.

use freya::{
    animation::*,
    icons::lucide,
    prelude::*,
};

use crate::ui::*;

/// The side of the viewfinder a screen shows.
pub const VIEWFINDER: f32 = 220.;

/// A square of `size` with the camera in it while `live`, and the scanner's corners and line over
/// it. Pressing it flips `toggle`, when there is one.
#[derive(PartialEq)]
pub struct Viewfinder {
    pub size: f32,
    pub live: bool,
    pub toggle: Option<State<bool>>,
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
        let live = self.live && cfg!(target_os = "android");
        let toggle = self.toggle.filter(|_| cfg!(target_os = "android"));

        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(28.)
            .overflow(Overflow::Clip)
            .background(palette().surface_tertiary)
            .center()
            .maybe(toggle.is_some(), |el| el.cursor(CursorIcon::Pointer))
            .on_press(move |_| {
                if let Some(mut toggle) = toggle {
                    let on = toggle();
                    toggle.set(!on);
                }
            })
            .child(if live {
                feed().into_element()
            } else {
                idle(toggle.is_some()).into_element()
            })
            .child(corner(true, true))
            .child(corner(true, false))
            .child(corner(false, true))
            .child(corner(false, false))
            .child(
                rect()
                    .position(Position::new_absolute().top(24. + progress * inner).left(24.))
                    .width(Size::px(inner))
                    .height(Size::px(2.))
                    .background(ACCENT)
                    .shadow(Shadow::new().blur(12.).color(ACCENT)),
            )
    }
}

/// The viewfinder while the camera is off.
fn idle(tappable: bool) -> Rect {
    rect()
        .center()
        .spacing(8.)
        .cross_align(Alignment::center())
        .child(icon(lucide::qr_code(), 64., Color::from_af32rgb(0.15, 255, 255, 255)))
        .maybe(tappable, |el| {
            el.child(
                label()
                    .font_size(13.)
                    .color(palette().text_secondary)
                    .text("Tap to scan"),
            )
        })
}

#[cfg(target_os = "android")]
fn feed() -> CameraFeed {
    CameraFeed
}

#[cfg(not(target_os = "android"))]
fn feed() -> Rect {
    rect()
}

/// The camera, filling the viewfinder. It runs for as long as this is on screen.
#[cfg(target_os = "android")]
#[derive(PartialEq)]
struct CameraFeed;

#[cfg(target_os = "android")]
impl Component for CameraFeed {
    fn render(&self) -> impl IntoElement {
        use crate::scanner::{
            self,
            Preview,
        };

        let preview = use_hook(|| Preview {
            frame: State::create(None),
            error: State::create(None),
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
        match preview.frame.read().clone() {
            Some(frame) => image(frame)
                .position(Position::new_absolute().top(0.).left(0.))
                .width(Size::fill())
                .height(Size::fill())
                .aspect_ratio(AspectRatio::Max)
                .image_cover(ImageCover::Center)
                .sampling_mode(SamplingMode::Bilinear)
                .into_element(),
            None => fill.center().child(loading()).into_element(),
        }
    }
}

/// The scanner over the whole window, while `open`: for screens with no room for a viewfinder.
pub fn scan_sheet(mut open: State<bool>, hint: &'static str) -> Option<Rect> {
    open().then(|| {
        overlay(
            rect()
                .width(Size::px(320.))
                .padding(20.)
                .spacing(16.)
                .corner_radius(24.)
                .background(palette().surface_primary)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .font_size(18.)
                        .font_weight(FontWeight::BOLD)
                        .text("Scan a QR code"),
                )
                .child(Viewfinder {
                    size: 280.,
                    live: true,
                    toggle: None,
                })
                .child(
                    label()
                        .color(palette().text_secondary)
                        .text_align(TextAlign::Center)
                        .text(hint),
                )
                .child(
                    button()
                        .width(Size::fill())
                        .outline()
                        .on_press(move |_| open.set(false))
                        .child("Cancel"),
                ),
        )
    })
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
