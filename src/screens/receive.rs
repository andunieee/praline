use std::{collections::HashSet, time::Duration};

use freya::{icons::lucide, prelude::*};

use crate::{
    engine::{ReceiveLink, store::CassisStatus},
    fmt,
    ui::*,
};

#[derive(Clone, PartialEq)]
enum Stage {
    Asking,
    /// The link, and the amount it asks for: `None` if the payer chooses it.
    Waiting(ReceiveLink, Option<u64>),
    Done(u64),
    Failed(String),
}

/// Cassis in, opened from the scan screen: a `cop://` link to the wallet's own payment portal, which gives whoever pays the
/// user an invoice at one of the mints.
///
/// TODO: a second way to receive, a gateway invoice, when a gateway and a preimage server are set
/// in the settings; see [`crate::engine`]'s portal.
#[derive(PartialEq)]
pub struct ReceiveScreen;

impl Component for ReceiveScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let amount = use_state(|| 0u64);
        let memo = use_state(String::new);
        // The mints left out of the link: none, until some are pressed.
        let excluded = use_state(HashSet::<String>::new);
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
        let list = match &*mints.state().read() {
            FutureState::Fulfilled(Ok(list)) => Some(list.clone()),
            _ => None,
        };
        let chosen: Vec<String> = list
            .iter()
            .flatten()
            .map(|mint| mint.url.clone())
            .filter(|url| !excluded.read().contains(url))
            .collect();

        let create = {
            let (engine, chosen) = (engine.clone(), chosen.clone());
            move |_| {
                let sats = (amount() > 0).then(|| amount());
                if busy() || chosen.is_empty() {
                    return;
                }
                let chosen = chosen.clone();
                busy.set(true);
                let engine = engine.clone();
                let note = memo.read().trim().to_owned();
                let note = (!note.is_empty()).then_some(note);
                spawn(async move {
                    match engine.receive_link(&chosen, sats, note).await {
                        Ok(link) => {
                            let request = link.request.clone();
                            stage.set(Stage::Waiting(link, sats));
                            busy.set(false);
                            // Each payer who opens the link gets an invoice of their own: the first
                            // one paid is what was received. A payment is recorded when the payer
                            // commits to it, and done once the wallet has claimed it.
                            loop {
                                async_io::Timer::after(Duration::from_secs(2)).await;
                                if !matches!(*stage.read(), Stage::Waiting(..)) {
                                    return;
                                }
                                let paid =
                                    engine.link_invoices(&request).into_iter().find(|invoice| {
                                        engine.payment_status(&invoice.payment_hash)
                                            == Some(CassisStatus::Done)
                                    });
                                if let Some(invoice) = paid {
                                    bump(refresh);
                                    stage.set(Stage::Done(invoice.amount_sat));
                                    return;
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

        let body: Element =
            match (stage.read().clone(), list) {
                (Stage::Asking, None) => loading().into_element(),
                (Stage::Asking, Some(list)) if list.is_empty() => {
                    empty_state("Add a mint on Cassis to receive payments.").into_element()
                }
                (Stage::Asking, Some(list)) => rect()
                    .width(Size::fill())
                    .spacing(16.)
                    .child(AmountKeypad {
                        amount,
                        presets: &[],
                        variable: true,
                    })
                    .child(
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("What it is for (optional)"),
                    )
                    .maybe(list.len() > 1, |el| {
                        let mints: Vec<(String, String)> =
                            list.iter().map(|m| (m.url.clone(), m.title())).collect();
                        el.child(mint_toggles(&mints, excluded))
                    })
                    .child(
                        wide_button(if busy() {
                            "Making the link…"
                        } else {
                            "Create link"
                        })
                        .filled()
                        .enabled(!chosen.is_empty() && !busy())
                        .on_press(create),
                    )
                    .into_element(),
                (Stage::Waiting(link, sats), _) => rect()
                    .width(Size::fill())
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .font_size(28.)
                            .font_weight(FontWeight::BOLD)
                            .text(sats.map_or("Any amount".to_owned(), fmt::sats)),
                    )
                    .child(QrCard { data: link.uri })
                    .child(label().font_size(13.).color(palette().text_secondary).text(
                        "Keep the app open until you are paid: the link is answered from here.",
                    ))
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
            .child(page_header("Request payment", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
    }
}
