use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route, engine::deposit_row, screens::use_selected_mint, state::SelectedTx, ui::*,
};

const PRESETS: &[u64] = &[1_000, 5_000, 21_000, 100_000];

#[derive(Clone, PartialEq)]
enum Stage {
    Amount,
    Failed(String),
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
        let selected_tx = use_consume::<SelectedTx>().0;
        let amount = use_state(|| 0u64);
        let mut stage = use_state(|| Stage::Amount);
        let mut busy = use_state(|| false);

        // The invoice shows on the deposit's own screen, which follows it until it is paid.
        let create = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                if amount() == 0 || busy() {
                    return;
                }
                busy.set(true);
                let (engine, url, sats) = (engine.clone(), url.clone(), amount());
                let mut selected_tx = selected_tx;
                spawn(async move {
                    let started = engine.start_deposit(&url, sats).await;
                    busy.set(false);
                    match started {
                        Ok(deposit) => {
                            bump(refresh);
                            selected_tx.set(Some(deposit_row(&deposit.quote_id)));
                            let _ = RouterContext::get().replace(Route::Transaction);
                        }
                        Err(e) => stage.set(Stage::Failed(e)),
                    }
                });
            }
        };

        let body: Element = match stage.read().clone() {
            Stage::Amount => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(AmountKeypad {
                    amount,
                    presets: PRESETS,
                    variable: false,
                    fiat: None,
                })
                .child(
                    wide_button("Create invoice")
                        .filled()
                        .enabled(amount() > 0 && !busy())
                        .on_press(create),
                )
                .into_element(),
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Amount)),
                )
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
