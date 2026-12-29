use std::{collections::HashSet, time::Duration};

use freya::{icons::lucide, prelude::*};

use crate::{
    engine::{Amount, ReceiveLink, sats_at, store::CassisStatus},
    fmt, keypad,
    screens::GatewayReceive,
    ui::*,
};

#[derive(Clone, PartialEq)]
enum Stage {
    Asking,
    /// The link, and the amount it asks for: `None` if the payer chooses it.
    Waiting(ReceiveLink, Option<Amount>),
    Done(u64),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Gateway,
    Wallet,
}

/// Cassis in, opened from the scan screen: a `cop://` link to the user's page at their gateway,
/// when they have one and it is online, or to the wallet's own payment portal.
#[derive(PartialEq)]
pub struct ReceiveScreen;

impl Component for ReceiveScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let account = use_hook({
            let engine = engine.clone();
            move || engine.gateway_account()
        });
        let mut tries = use_state(|| 0u32);
        let mut picked = use_state(|| None::<Tab>);
        let registered = account.is_some();
        let check = use_future(move || {
            let _ = tries();
            let engine = engine.clone();
            async move {
                match registered {
                    true => engine.check_gateway().await,
                    false => Err(String::new()),
                }
            }
        });
        let online = match &*check.state().read() {
            FutureState::Fulfilled(result) => Some(result.clone()),
            _ => None,
        };
        let offline = matches!(online, Some(Err(_)));
        let tab = picked().unwrap_or(match registered && !offline {
            true => Tab::Gateway,
            false => Tab::Wallet,
        });

        let segment = |this: Tab, text: &'static str| {
            ButtonSegment::new()
                .cursor(CursorIcon::Pointer)
                .selected(tab == this)
                .on_press(move |_| picked.set(Some(this)))
                .child(text)
        };
        let body: Element = match (tab, account, online) {
            (Tab::Wallet, ..) | (_, None, _) => PortalReceive.into_element(),
            (Tab::Gateway, Some(_), None) => loading().into_element(),
            (Tab::Gateway, Some(account), Some(Ok(fiat))) => {
                GatewayReceive { account, fiat }.into_element()
            }
            (Tab::Gateway, Some(_), Some(Err(error))) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| tries.set(tries() + 1)),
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
                    .spacing(16.)
                    .maybe_child(registered.then(|| {
                        rect().width(Size::fill()).center().child(
                            SegmentedButton::new()
                                .child(segment(Tab::Gateway, "Gateway"))
                                .child(segment(Tab::Wallet, "This wallet")),
                        )
                    }))
                    .maybe_child((offline && picked().is_none() && registered).then(|| {
                        notice(
                            "Your gateway cannot be reached: this link works only while the wallet is open.",
                            NEGATIVE,
                        )
                    }))
                    .child(body),
            )
    }
}

/// A link to the wallet's own payment portal, which gives whoever pays the user an invoice at one
/// of the mints while the wallet is open.
#[derive(PartialEq)]
struct PortalReceive;

impl Component for PortalReceive {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let amount = use_state(|| 0u64);
        // An amount of fiat instead, turned into sats when the payer asks for the invoice. With
        // none, the payer's keypad starts in the currency.
        let currency = engine.currency();
        let in_fiat = use_state(|| false);
        let fiat_text = use_state(String::new);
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
        // The price, to say what the fiat amount is in sats now.
        let price = use_future({
            let engine = engine.clone();
            move || {
                let (engine, wanted) = (engine.clone(), in_fiat());
                async move {
                    match wanted {
                        true => Some(engine.price(currency).await),
                        false => None,
                    }
                }
            }
        });
        let asked = match in_fiat() {
            true => Some(keypad::fiat(&fiat_text.read(), currency))
                .filter(|value| *value > 0.)
                .map(|value| Amount::Fiat(value, currency)),
            false => Some(amount()).filter(|sats| *sats > 0).map(Amount::Sats),
        };
        let hint = match (asked, &*price.state().read()) {
            (Some(Amount::Fiat(value, _)), FutureState::Fulfilled(Some(Ok(price)))) => {
                Some(match sats_at(value, *price) {
                    Some(sats) => format!("≈ {}", fmt::sats(sats)),
                    None => "Less than 1 sat".to_owned(),
                })
            }
            (Some(Amount::Fiat(..)), FutureState::Fulfilled(Some(Err(e)))) => {
                Some(format!("Exchange rate unavailable: {e}"))
            }
            (Some(Amount::Fiat(..)), _) => Some("Fetching exchange rate…".to_owned()),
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
                if busy() || chosen.is_empty() {
                    return;
                }
                let chosen = chosen.clone();
                busy.set(true);
                let engine = engine.clone();
                let note = memo.read().trim().to_owned();
                let note = (!note.is_empty()).then_some(note);
                spawn(async move {
                    match engine
                        .receive_link(&chosen, asked, currency, in_fiat(), note)
                        .await
                    {
                        Ok(link) => {
                            let request = link.request.clone();
                            stage.set(Stage::Waiting(link, asked));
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
                        fiat: Some(FiatAmount {
                            currency,
                            text: fiat_text,
                            on: in_fiat,
                        }),
                    })
                    .maybe_child(hint.map(|hint| {
                        label()
                            .width(Size::fill())
                            .text_align(TextAlign::Center)
                            .font_size(12.)
                            .color(palette().text_secondary)
                            .text(hint)
                    }))
                    .child(
                        Input::new(memo)
                            .width(Size::fill())
                            .placeholder("Description (optional)"),
                    )
                    .maybe(list.len() > 1, |el| {
                        let mints: Vec<(String, String)> =
                            list.iter().map(|m| (m.url.clone(), m.title())).collect();
                        el.child(mint_toggles(&mints, excluded))
                    })
                    .child(
                        wide_button(if busy() {
                            "Creating…"
                        } else {
                            "Create link"
                        })
                        .filled()
                        .enabled(!chosen.is_empty() && !busy())
                        .on_press(create),
                    )
                    .into_element(),
                (Stage::Waiting(link, asked), _) => {
                    rect()
                        .width(Size::fill())
                        .spacing(16.)
                        .cross_align(Alignment::center())
                        .child(label().font_size(28.).font_weight(FontWeight::BOLD).text(
                            match asked {
                                Some(Amount::Sats(sats)) => fmt::sats(sats),
                                Some(Amount::Fiat(value, currency)) => fmt::fiat(value, currency),
                                None => "Any amount".to_owned(),
                            },
                        ))
                        .child(QrCard { data: link.uri })
                        .child(
                            wide_button("Cancel")
                                .flat()
                                .on_press(move |_| stage.set(Stage::Asking)),
                        )
                        .into_element()
                }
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

        body
    }
}
