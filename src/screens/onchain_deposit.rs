use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    engine::{DepositState, Engine, OnchainDeposit},
    fmt,
    screens::use_selected_mint,
    ui::*,
};

#[derive(Clone, PartialEq)]
enum Stage {
    Start,
    Waiting(OnchainDeposit),
    Done(u64),
    Failed(String),
}

/// Show `deposit` and wait for bitcoin to arrive at it, for as long as the screen is open.
fn watch(
    engine: Engine,
    url: String,
    deposit: OnchainDeposit,
    mut stage: State<Stage>,
    refresh: State<u64>,
) {
    let quote = deposit.quote_id.clone();
    stage.set(Stage::Waiting(deposit));
    spawn(async move {
        match wait_for_deposit(&engine, &url, &quote).await {
            Ok(DepositState::Received(received)) => {
                bump(refresh);
                stage.set(Stage::Done(received));
            }
            Ok(_) => stage.set(Stage::Failed(
                "The address expired before any bitcoin was confirmed.".into(),
            )),
            Err(e) => stage.set(Stage::Failed(e)),
        }
    });
}

/// Bitcoin in: the mint gives an address, bitcoin confirmed there becomes ecash.
#[derive(PartialEq)]
pub struct OnchainDepositScreen;

impl Component for OnchainDepositScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return page_header("Onchain deposit", true).into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();
        let stage = use_state(|| Stage::Start);
        let mut busy = use_state(|| false);
        // Asked about again on opening, in case bitcoin arrived since.
        let pending = use_future({
            let (engine, url) = (engine.clone(), url.clone());
            move || {
                let _ = refresh();
                let (engine, url) = (engine.clone(), url.clone());
                async move { engine.pending_onchain_deposits(&url).await }
            }
        });

        let create = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                if busy() {
                    return;
                }
                busy.set(true);
                let (engine, url) = (engine.clone(), url.clone());
                spawn(async move {
                    match engine.start_onchain_deposit(&url).await {
                        Ok(deposit) => watch(engine, url, deposit, stage, refresh),
                        Err(e) => {
                            let mut stage = stage;
                            stage.set(Stage::Failed(e));
                        }
                    }
                    busy.set(false);
                });
            }
        };

        let pending_list = match &*pending.state().read() {
            FutureState::Fulfilled(Ok(deposits)) if !deposits.is_empty() => Some(section(
                "Pending",
                rect()
                    .width(Size::fill())
                    .children(deposits.iter().enumerate().map(|(i, d)| {
                        let (engine, url, deposit) = (engine.clone(), url.clone(), d.clone());
                        let expires = match d.expiry {
                            0 => "does not expire".to_owned(),
                            expiry => format!("expires {}", fmt::relative(expiry)),
                        };
                        rect()
                            .key(d.quote_id.clone())
                            .width(Size::fill())
                            .maybe(i > 0, |el| el.child(divider()))
                            .child(
                                kv_row(fmt::short(&d.address), expires)
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |_| {
                                        watch(
                                            engine.clone(),
                                            url.clone(),
                                            deposit.clone(),
                                            stage,
                                            refresh,
                                        )
                                    }),
                            )
                            .into_element()
                    })),
            )),
            _ => None,
        };

        let body: Element = match stage.read().clone() {
            Stage::Start => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(
                    wide_button(if busy() {
                        "Asking the mint…"
                    } else {
                        "Get an address"
                    })
                    .filled()
                    .enabled(!busy())
                    .on_press(create),
                )
                .maybe_child(pending_list)
                .into_element(),
            Stage::Waiting(deposit) => rect()
                .width(Size::fill())
                .spacing(16.)
                .cross_align(Alignment::center())
                .child(QrCard {
                    data: deposit.address.clone(),
                })
                .into_element(),
            Stage::Done(received) => rect()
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
                .child(wide_button("Done").filled().on_press(|_| {
                    RouterContext::get().go_back();
                }))
                .into_element(),
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(wide_button("Try again").outline().on_press(move |_| {
                    let mut stage = stage;
                    stage.set(Stage::Start);
                }))
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Onchain deposit", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}
