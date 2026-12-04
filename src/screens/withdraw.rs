use freya::{clipboard::Clipboard, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::Withdrawal,
    fmt,
    scan::{VIEWFINDER, Viewfinder},
    screens::use_selected_mint,
    state::{PendingInvoice, SelectedTx},
    ui::*,
};

#[derive(Clone, PartialEq)]
enum Stage {
    Invoice,
    Quote(Withdrawal),
    Failed(String),
}

/// Lightning out: ecash melted to pay an invoice.
#[derive(PartialEq)]
pub struct WithdrawScreen;

impl Component for WithdrawScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return page_header("Withdraw", true).into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();
        let mut invoice = use_state(String::new);
        let mut stage = use_state(|| Stage::Invoice);
        let mut busy = use_state(|| false);
        let selected_tx = use_consume::<SelectedTx>().0;

        let mut pending = use_consume::<PendingInvoice>().0;
        use_hook(move || {
            if let Some(waiting) = pending.write().take() {
                invoice.set(waiting);
            }
        });

        #[cfg(target_os = "android")]
        {
            let mut scan = crate::scanner::use_scan_result();
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    invoice.set(lightning_invoice(&contents));
                    // Keep the camera live so another code can replace this one.
                    crate::scanner::resume();
                }
            });
        }

        let quote = {
            let (engine, url) = (engine.clone(), url.clone());
            move |_| {
                let text = invoice
                    .read()
                    .trim()
                    .trim_start_matches("lightning:")
                    .to_owned();
                if text.is_empty() || busy() {
                    return;
                }
                busy.set(true);
                let (engine, url) = (engine.clone(), url.clone());
                spawn(async move {
                    match engine.quote_withdrawal(&url, &text).await {
                        Ok(w) => stage.set(Stage::Quote(w)),
                        Err(e) => stage.set(Stage::Failed(e)),
                    }
                    busy.set(false);
                });
            }
        };

        let colors = palette();
        let body: Element = match stage.read().clone() {
            Stage::Invoice => rect()
                .width(Size::fill())
                .spacing(12.)
                .cross_align(Alignment::center())
                .child(Viewfinder { size: VIEWFINDER })
                .child(
                    Input::new(invoice)
                        .width(Size::fill())
                        .placeholder("Lightning invoice (lnbc…)"),
                )
                .child(
                    button()
                        .width(Size::fill())
                        .outline()
                        .on_press(move |_| {
                            spawn(async move {
                                if let Ok(text) = Clipboard::get_text().await {
                                    invoice.set(text.trim().to_owned());
                                }
                            });
                        })
                        .child("Paste"),
                )
                .child(
                    wide_button(if busy() {
                        "Asking the mint…"
                    } else {
                        "Continue"
                    })
                    .filled()
                    .enabled(!invoice.read().trim().is_empty() && !busy())
                    .on_press(quote),
                )
                .into_element(),
            Stage::Quote(w) => {
                let (engine, url, quote_id) = (engine.clone(), url.clone(), w.quote_id.clone());
                rect()
                    .width(Size::fill())
                    .spacing(14.)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding((4., 14.))
                            .corner_radius(16.)
                            .background(colors.surface_secondary)
                            .child(kv_row("Pays", fmt::sats(w.amount_sat)))
                            .child(divider())
                            .child(kv_row(
                                "Lightning fee, at most",
                                fmt::sats(w.fee_reserve_sat),
                            ))
                            .child(divider())
                            .child(kv_row(
                                "Total, at most",
                                fmt::sats(w.amount_sat + w.fee_reserve_sat),
                            )),
                    )
                    .child(
                        wide_button(if busy() { "Paying…" } else { "Pay invoice" })
                            .filled()
                            .enabled(!busy())
                            .on_press(move |_| {
                                busy.set(true);
                                let (engine, url, quote_id) =
                                    (engine.clone(), url.clone(), quote_id.clone());
                                spawn(async move {
                                    let paid = engine.confirm_withdrawal(&url, &quote_id).await;
                                    busy.set(false);
                                    match paid {
                                        Ok(id) => show_transaction(id, selected_tx, refresh),
                                        Err(e) => stage.set(Stage::Failed(e)),
                                    }
                                });
                            }),
                    )
                    // A payment under way cannot be canceled anymore, so there is nothing to
                    // cancel.
                    .maybe_child((!busy()).then(|| {
                        wide_button("Cancel")
                            .flat()
                            .on_press(move |_| stage.set(Stage::Invoice))
                    }))
                    .into_element()
            }
            Stage::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| stage.set(Stage::Invoice)),
                )
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Withdraw", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}

/// Go from a withdrawal just made to its transaction's screen, which follows it until it is
/// settled.
pub(crate) fn show_transaction(
    id: String,
    mut selected_tx: State<Option<String>>,
    refresh: State<u64>,
) {
    bump(refresh);
    selected_tx.set(Some(id));
    let _ = RouterContext::get().replace(Route::Transaction);
}

/// The invoice of a scanned `lightning:` URI, which QR codes often carry in capitals.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn lightning_invoice(scanned: &str) -> String {
    let text = scanned.trim();
    let text = match text.get(..10) {
        Some(scheme) if scheme.eq_ignore_ascii_case("lightning:") => &text[10..],
        _ => text,
    };
    text.to_lowercase()
}
