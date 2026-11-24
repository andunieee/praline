use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    engine::{Deposit, DepositState, Engine},
    fmt,
    screens::use_selected_mint,
    ui::*,
};

const PRESETS: &[u64] = &[1_000, 5_000, 21_000, 100_000];

#[derive(Clone, PartialEq)]
enum Stage {
    Amount,
    Waiting(Deposit),
    Done(u64),
    Failed(String),
}

/// Show `deposit` and wait for it to be paid, for as long as the screen is open.
fn watch(
    engine: Engine,
    url: String,
    deposit: Deposit,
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
                "The invoice expired before it was paid.".into(),
            )),
            Err(e) => stage.set(Stage::Failed(e)),
        }
    });
}

/// Lightning in: the mint makes an invoice, paying it makes ecash.
#[derive(PartialEq)]
pub struct DepositScreen;

impl Component for DepositScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return page_header("Deposit", true).into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();
        let amount = use_state(|| 0u64);
        let stage = use_state(|| Stage::Amount);
        let mut busy = use_state(|| false);
        // Asked about again on opening, in case they were paid since.
        let pending = use_future({
            let (engine, url) = (engine.clone(), url.clone());
            move || {
                let _ = refresh();
                let (engine, url) = (engine.clone(), url.clone());
                async move { engine.pending_deposits(&url).await }
            }
        });

        let create = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                if amount() == 0 || busy() {
                    return;
                }
                busy.set(true);
                let (engine, url, sats) = (engine.clone(), url.clone(), amount());
                spawn(async move {
                    match engine.start_deposit(&url, sats).await {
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
                        rect()
                            .key(d.quote_id.clone())
                            .width(Size::fill())
                            .maybe(i > 0, |el| el.child(divider()))
                            .child(
                                kv_row(
                                    fmt::sats(d.amount_sat),
                                    format!("expires {}", fmt::relative(d.expiry)),
                                )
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
            Stage::Amount => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(AmountKeypad {
                    amount,
                    presets: PRESETS,
                    variable: false,
                })
                .child(
                    wide_button("Create invoice")
                        .filled()
                        .enabled(amount() > 0 && !busy())
                        .on_press(create),
                )
                .maybe_child(pending_list)
                .into_element(),
            Stage::Waiting(deposit) => rect()
                .width(Size::fill())
                .spacing(16.)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .font_size(28.)
                        .font_weight(FontWeight::BOLD)
                        .text(fmt::sats(deposit.amount_sat)),
                )
                .child(QrCard {
                    data: deposit.invoice.clone(),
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
                    stage.set(Stage::Amount);
                }))
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Deposit", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}
