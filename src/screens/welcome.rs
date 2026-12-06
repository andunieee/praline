use std::path::PathBuf;

use freya::prelude::*;

use crate::{
    back::{BackLayers, OnBack, is_back, leave},
    engine::{Engine, RestoreReport, write_recovery_phrase},
    fmt,
    ui::*,
};

/// How far the wallet is from open: a wallet not made yet is made, or restored from its phrase,
/// first.
#[derive(Clone, Copy, PartialEq)]
pub enum Opening {
    /// Not made yet: made new or restored.
    Welcome,
    /// Just made: its phrase is shown once.
    ShowPhrase,
    /// Restored from its phrase: its mints are looked for.
    Restoring,
    Open,
}

/// The screens before the wallet opens, centered, with no tabs.
fn frame(content: impl Into<Element>) -> Element {
    let insets = crate::insets::use_insets();
    #[cfg(target_os = "android")]
    crate::android::use_text_input();
    let pan = crate::insets::use_keyboard_pan(insets);
    let layers = use_consume::<BackLayers>();
    rect()
        .expanded()
        .theme_background()
        .theme_color()
        .padding((insets.top, insets.right, insets.bottom, insets.left))
        .offset_y(-pan)
        .on_global_key_down(move |e: Event<KeyboardEventData>| {
            if is_back(&e) && !layers.close_top() {
                leave();
            }
        })
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(
                    rect()
                        .width(Size::fill())
                        .padding((32., 16.))
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .child(
                            rect()
                                .width(Size::fill())
                                .max_width(Size::px(480.))
                                .spacing(16.)
                                .child(content),
                        ),
                ),
        )
        .into_element()
}

fn title(text: &'static str) -> Label {
    label()
        .font_size(26.)
        .font_weight(FontWeight::BOLD)
        .text(text)
}

fn hint(text: &'static str) -> Label {
    label().color(palette().text_secondary).text(text)
}

/// Made new, or restored from a recovery phrase.
#[derive(PartialEq)]
pub struct WelcomeScreen {
    pub dir: PathBuf,
    pub engine: State<Option<Result<Engine, String>>>,
    pub opening: State<Opening>,
}

impl Component for WelcomeScreen {
    fn render(&self) -> impl IntoElement {
        let mut restoring = use_state(|| false);
        let phrase = use_state(String::new);
        let mut error = use_state(|| None::<String>);

        let open = {
            let (dir, mut engine, mut opening) = (self.dir.clone(), self.engine, self.opening);
            move |restore: Option<String>| {
                if let Some(phrase) = &restore
                    && let Err(e) = write_recovery_phrase(&dir, phrase)
                {
                    error.set(Some(e));
                    return;
                }
                opening.set(if restore.is_some() {
                    Opening::Restoring
                } else {
                    Opening::ShowPhrase
                });
                engine.set(Some(Engine::start(&dir)));
            }
        };

        let content = if restoring() {
            rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title("Restore a wallet"))
                .child(hint(
                    "Type its 12 words, separated by spaces. The mints it used and the money at each come back with them.",
                ))
                .child(
                    Input::new(phrase)
                        .width(Size::fill())
                        .placeholder("word word word …")
                        .on_submit({
                            let mut open = open.clone();
                            move |_: String| open(Some(phrase.read().clone()))
                        }),
                )
                .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
                .child(
                    wide_button("Restore")
                        .filled()
                        .enabled(!phrase.read().trim().is_empty())
                        .on_press({
                            let mut open = open.clone();
                            move |_| open(Some(phrase.read().clone()))
                        }),
                )
                .child(wide_button("Back").outline().on_press(move |_| {
                    restoring.set(false);
                    error.set(None);
                }))
                .child(OnBack::new(move || {
                    let (mut restoring, mut error) = (restoring, error);
                    restoring.set(false);
                    error.set(None);
                }))
        } else {
            rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title(crate::NAME))
                .child(hint("A wallet for ecash, kept by mints you choose."))
                .child(wide_button("New wallet").filled().on_press({
                    let mut open = open.clone();
                    move |_| open(None)
                }))
                .child(
                    wide_button("Restore from recovery phrase")
                        .outline()
                        .on_press(move |_| restoring.set(true)),
                )
        };
        frame(content)
    }
}

/// The phrase of a wallet just made.
#[derive(PartialEq)]
pub struct PhraseScreen {
    pub engine: Engine,
    pub opening: State<Opening>,
}

impl Component for PhraseScreen {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let mut opening = self.opening;
        let phrase = self.engine.recovery_phrase();
        // One selectable text, so the phrase can be copied whole: the numbers are inline elements,
        // which copy as spaces, leaving only the words.
        let words = rect()
            .width(Size::fill())
            .padding((12., 14.))
            .corner_radius(12.)
            .background(colors.surface_secondary)
            .child(phrase.split_whitespace().enumerate().fold(
                SelectableText::new().width(Size::fill()).line_height(1.8),
                |text, (i, word)| {
                    text.child(
                        label()
                            .width(Size::px(26.))
                            .color(colors.text_secondary)
                            .text(format!("{}", i + 1)),
                    )
                    .span(Span::new(word.to_owned()).font_weight(FontWeight::BOLD))
                    .span("    ")
                },
            ));
        frame(
            rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title("Your recovery phrase"))
                .child(hint(
                    "These 12 words bring the wallet back if this device is lost. Write them down and keep them where only you can find them.",
                ))
                .child(words)
                .child(CopyWideButton {
                    label: "Copy",
                    text: phrase.clone(),
                })
                .child(hint("You can see them again in Settings."))
                .child(
                    wide_button("Continue")
                        .filled()
                        .on_press(move |_| opening.set(Opening::Open)),
                ),
        )
    }
}

/// The mints of a wallet restored from its phrase, looked for and restored.
#[derive(PartialEq)]
pub struct RestoreScreen {
    pub engine: Engine,
    pub opening: State<Opening>,
}

impl Component for RestoreScreen {
    fn render(&self) -> impl IntoElement {
        let mut attempt = use_state(|| 0u32);
        let report = use_future({
            let engine = self.engine.clone();
            move || {
                let _ = attempt();
                let engine = engine.clone();
                async move { engine.restore().await }
            }
        });
        let open = {
            let (engine, mut opening) = (self.engine.clone(), self.opening);
            move |_| {
                engine.finish_restore();
                opening.set(Opening::Open);
            }
        };
        let try_again = move |_| attempt.set(attempt() + 1);

        let content = match &*report.state().read() {
            FutureState::Fulfilled(Ok(report)) if report.found => found(report)
                .child(wide_button("Continue").filled().on_press(open)),
            FutureState::Fulfilled(Ok(_)) => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title("No mints found"))
                .child(hint(
                    "This wallet's mints were not found. Add them again and the money at each comes back.",
                ))
                .child(wide_button("Continue").filled().on_press(open))
                .child(wide_button("Try again").outline().on_press(try_again)),
            FutureState::Fulfilled(Err(error)) => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title("Restore a wallet"))
                .child(notice(error.clone(), NEGATIVE))
                .child(wide_button("Try again").filled().on_press(try_again))
                .child(wide_button("Continue").outline().on_press(open)),
            _ => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(title("Restoring"))
                .child(hint(
                    "Looking for this wallet's mints and the money at each. This can take a minute.",
                ))
                .child(loading()),
        };
        frame(content)
    }
}

/// The mints found, with what came back at each.
fn found(report: &RestoreReport) -> Rect {
    let colors = palette();
    let total: u64 = report
        .mints
        .iter()
        .filter_map(|m| m.result.clone().ok())
        .sum();
    rect()
        .width(Size::fill())
        .spacing(16.)
        .child(title("Wallet restored"))
        .child(
            label()
                .font_size(18.)
                .text(format!("{} found", fmt::sats(total))),
        )
        .child(card(
            report
                .mints
                .iter()
                .map(|mint| match &mint.result {
                    Ok(sats) => kv_row(mint.title.clone(), fmt::sats(*sats)),
                    Err(error) => rect()
                        .width(Size::fill())
                        .padding((10., 0.))
                        .spacing(4.)
                        .child(label().text(mint.title.clone()))
                        .child(label().font_size(13.).color(NEGATIVE).text(error.clone())),
                })
                .collect(),
        ))
        .maybe_child(report.mints.iter().any(|m| m.result.is_err()).then(|| {
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .text("A mint that could not be reached is restored when you add it again.")
        }))
}
