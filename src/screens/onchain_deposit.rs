use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route, engine::deposit_row, screens::use_selected_mint, state::SelectedTx, ui::*,
};

#[derive(Clone, PartialEq)]
enum Stage {
    Start,
    Failed(String),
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
        let selected_tx = use_consume::<SelectedTx>().0;
        let mut stage = use_state(|| Stage::Start);
        let mut busy = use_state(|| false);

        // The address shows on the deposit's own screen, which follows the bitcoin sent to it
        // until it is ecash.
        let create = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                if busy() {
                    return;
                }
                busy.set(true);
                let (engine, url) = (engine.clone(), url.clone());
                let mut selected_tx = selected_tx;
                spawn(async move {
                    let started = engine.start_onchain_deposit(&url).await;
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
                .into_element(),
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Start)),
                )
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
