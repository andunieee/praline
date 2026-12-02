use freya::prelude::*;

use crate::{
    engine::{DepositLookup, DepositStatus, DepositView, TxKind, TxStatus},
    fmt,
    state::SelectedTx,
    ui::*,
};

/// A deposit not received yet, by its quote: what to pay, and where the payment is. Once the
/// ecash is in the wallet, the screen shows the transaction that took it instead.
#[derive(PartialEq)]
pub struct PendingDeposit {
    pub quote_id: String,
}

impl Component for PendingDeposit {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut selected = use_consume::<SelectedTx>().0;
        let deposit = use_live(
            {
                let quote = self.quote_id.clone();
                move || {
                    let (engine, quote) = (engine.clone(), quote.clone());
                    async move { engine.deposit(&quote).await }
                }
            },
            |d| matches!(d, DepositLookup::Open(v) if v.status != DepositStatus::Expired),
        );
        use_side_effect(move || {
            let received = match &*deposit.read() {
                Some(Ok(DepositLookup::Received(id))) => Some(id.clone()),
                _ => None,
            };
            if let Some(id) = received {
                selected.set(Some(id));
            }
        });

        let body: Element = match &*deposit.read() {
            Some(Ok(DepositLookup::Open(view))) => details(view).into_element(),
            Some(Err(error)) => notice(error.clone(), NEGATIVE).into_element(),
            _ => loading().into_element(),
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

fn details(deposit: &DepositView) -> Rect {
    let colors = palette();
    let (kind, what) = match deposit.onchain {
        true => ("Onchain deposit", "Address"),
        false => ("Lightning deposit", "Invoice"),
    };
    let (status, headline) = match (deposit.status, deposit.onchain) {
        (DepositStatus::Unpaid, false) => ("Waiting", "Waiting for the invoice to be paid.".into()),
        (DepositStatus::Unpaid, true) => ("Waiting", "Waiting for bitcoin to be sent here.".into()),
        (DepositStatus::OnChain { confirmations, .. }, _) => (
            if confirmations == 0 {
                "In the mempool"
            } else {
                "Confirming"
            },
            match (confirmations, deposit.confirmations_needed) {
                (0, _) => "Seen in the mempool: waiting for it to confirm.".to_owned(),
                (n, Some(needed)) if n < needed => {
                    format!("{n} of {needed} confirmations: the mint makes the ecash at {needed}.")
                }
                (n, _) => format!(
                    "{n} confirmation{}: waiting for the mint to see it.",
                    if n == 1 { "" } else { "s" }
                ),
            },
        ),
        (DepositStatus::Expired, false) => ("Expired", "The invoice expired unpaid.".into()),
        (DepositStatus::Expired, true) => (
            "Expired",
            "The address expired before any bitcoin was seen.".into(),
        ),
    };
    let expired = deposit.status == DepositStatus::Expired;
    let amount = match deposit.status {
        DepositStatus::OnChain { sats, .. } => Some(sats),
        _ => deposit.amount_sat,
    };

    let mut rows = vec![
        kv_row("Status", status),
        kv_row("Mint", deposit.mint_name.clone()),
        kv_row("Asked for", fmt::relative_and_when(deposit.created_at)),
    ];
    if deposit.expiry != 0 {
        rows.push(kv_row(
            if expired { "Expired" } else { "Expires" },
            fmt::relative_and_when(deposit.expiry),
        ));
    }
    if let Some(needed) = deposit.confirmations_needed {
        rows.push(kv_row("Confirmations needed", needed.to_string()));
    }
    // While nothing was paid, the request is in the QR code above, with a button to copy it.
    if deposit.status != DepositStatus::Unpaid {
        rows.push(field(what, deposit.request.clone()));
    }

    rect()
        .width(Size::fill())
        .spacing(18.)
        .child(
            rect()
                .width(Size::fill())
                .spacing(6.)
                .center()
                .child(
                    rect()
                        .horizontal()
                        .spacing(8.)
                        .cross_align(Alignment::center())
                        .child(
                            label()
                                .font_size(13.)
                                .font_weight(FontWeight::BOLD)
                                .color(POSITIVE)
                                .text(kind),
                        )
                        .maybe_child(match expired {
                            true => Some(pill("Expired", NEGATIVE)),
                            false => tx_status_pill(TxStatus::Pending),
                        }),
                )
                .maybe_child(amount.filter(|sats| *sats > 0).map(|sats| {
                    label()
                        .font_size(36.)
                        .font_weight(FontWeight::BOLD)
                        .color(if expired {
                            colors.text_secondary
                        } else {
                            POSITIVE
                        })
                        .text(fmt::signed_sats(sats, TxKind::Deposit.incoming()))
                }))
                .child(
                    label()
                        .font_size(15.)
                        .text_align(TextAlign::Center)
                        .text(headline),
                ),
        )
        .maybe_child(deposit.error.clone().map(|e| notice(e, NEGATIVE)))
        .maybe_child((deposit.status == DepositStatus::Unpaid).then(|| QrCard {
            data: deposit.request.clone(),
        }))
        .child(card(rows))
}
