use std::time::Duration;

use freya::{
    icons::lucide,
    prelude::*,
};

use crate::{
    engine::{RequestedPayment, store::CassisStatus},
    fmt,
    ui::*,
};

const PRESETS: &[u64] = &[100, 1_000, 5_000, 21_000];

#[derive(Clone, PartialEq)]
enum Stage {
    Asking,
    Waiting(RequestedPayment, u64),
    Done(u64),
    Failed(String),
}

/// Cassis in: an invoice at one of the mints, for whoever pays the user.
#[derive(PartialEq)]
pub struct ReceiveScreen;

impl Component for ReceiveScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let amount = use_state(|| 0u64);
        let memo = use_state(String::new);
        let mut chosen = use_state(|| 0usize);
        let mut stage = use_state(|| Stage::Asking);
        let mut busy = use_state(|| false);

        let mints = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move {
                    let mints = engine.mints().await?;
                    Ok::<_, String>(mints.into_iter().filter(|m| m.cassis).collect::<Vec<_>>())
                }
            }
        });
        let list = match &*mints.state() {
            FutureState::Fulfilled(Ok(list)) => Some(list.clone()),
            _ => None,
        };
        let current = list.as_ref().and_then(|l| l.get(chosen()).cloned());

        let create = {
            let (engine, current) = (engine.clone(), current.clone());
            move |_| {
                let Some(mint) = current.clone() else { return };
                if amount() == 0 || busy() {
                    return;
                }
                busy.set(true);
                let engine = engine.clone();
                let (sats, note) = (amount(), memo.read().trim().to_owned());
                let note = (!note.is_empty()).then_some(note);
                spawn(async move {
                    match engine.request_payment(&mint.url, sats, note).await {
                        Ok(requested) => {
                            let hash = requested.payment_hash.clone();
                            stage.set(Stage::Waiting(requested, sats));
                            busy.set(false);
                            // The payment is recorded when the payer commits to it, and done once
                            // the wallet has claimed it.
                            loop {
                                async_io::Timer::after(Duration::from_secs(2)).await;
                                if !matches!(*stage.read(), Stage::Waiting(..)) {
                                    return;
                                }
                                match engine.payment_status(&hash) {
                                    Some(CassisStatus::Done) => {
                                        bump(refresh);
                                        stage.set(Stage::Done(sats));
                                        return;
                                    }
                                    Some(CassisStatus::Failed) => {
                                        stage.set(Stage::Failed("The payment failed.".into()));
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(e) => {
                            stage.set(Stage::Failed(e));
                            busy.set(false);
                        }
                    }
                });
            }
        };

        let body: Element = match (stage.read().clone(), list) {
            (Stage::Asking, None) => loading().into_element(),
            (Stage::Asking, Some(list)) if list.is_empty() => {
                empty_state("Add a mint on Cassis to receive payments.").into_element()
            }
            (Stage::Asking, Some(list)) => {
                let colors = palette();
                rect()
                    .width(Size::fill())
                    .spacing(16.)
                    .child(AmountKeypad {
                        amount,
                        presets: PRESETS,
                    })
                    .child(
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("What it is for (optional)"),
                    )
                    .maybe(list.len() > 1, |el| {
                        el.child(
                            rect()
                                .width(Size::fill())
                                .spacing(6.)
                                .child(label().font_size(13.).color(colors.text_secondary).text("Receive at"))
                                .children(list.iter().enumerate().map(|(i, mint)| {
                                    rect()
                                        .key(mint.url.clone())
                                        .width(Size::fill())
                                        .padding((10., 12.))
                                        .corner_radius(12.)
                                        .background(if chosen() == i {
                                            ACCENT.with_a(40)
                                        } else {
                                            colors.surface_tertiary
                                        })
                                        .cursor(CursorIcon::Pointer)
                                        .on_press(move |_| chosen.set(i))
                                        .child(label().max_lines(1).text(mint.name.clone()))
                                        .into_element()
                                })),
                        )
                    })
                    .child(
                        wide_button(if busy() { "Making the invoice…" } else { "Create invoice" })
                            .filled()
                            .enabled(amount() > 0 && current.is_some() && !busy())
                            .on_press(create),
                    )
                    .into_element()
            }
            (Stage::Waiting(requested, sats), _) => rect()
                .width(Size::fill())
                .spacing(16.)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .font_size(28.)
                        .font_weight(FontWeight::BOLD)
                        .text(fmt::sats(sats)),
                )
                .child(QrCard {
                    data: requested.invoice,
                })
                .child(
                    label()
                        .color(palette().text_secondary)
                        .text_align(TextAlign::Center)
                        .text("Waiting for the payment. The invoice expires in 15 minutes."),
                )
                .child(
                    wide_button("Cancel")
                        .flat()
                        .on_press(move |_| stage.set(Stage::Asking)),
                )
                .into_element(),
            (Stage::Done(received), _) => rect()
                .width(Size::fill())
                .padding((24., 0.))
                .spacing(14.)
                .center()
                .child(icon_badge(lucide::check(), 72., Color::WHITE, POSITIVE))
                .child(
                    label()
                        .font_size(24.)
                        .font_weight(FontWeight::BOLD)
                        .text(format!("Received {}", fmt::sats(received))),
                )
                .child(
                    wide_button("Done")
                        .filled()
                        .on_press(move |_| stage.set(Stage::Asking)),
                )
                .into_element(),
            (Stage::Failed(error), _) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Asking)),
                )
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Receive", false))
            .child(rect().width(Size::fill()).padding((4., 16., 24., 16.)).child(body))
    }
}
