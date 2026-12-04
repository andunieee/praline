use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{SentToken, TxDetail, TxKind, TxStatus, deposit_quote},
    fmt,
    screens::{LockedProofs, PendingDeposit, ProofAmounts},
    state::{FlowRequest, PendingFlow, SelectedTx},
    ui::*,
};

/// One transaction, with all the wallet knows of it.
#[derive(PartialEq)]
pub struct TransactionScreen;

impl Component for TransactionScreen {
    fn render(&self) -> impl IntoElement {
        // The detail's hooks live in a component of their own, so none are skipped while nothing
        // is selected.
        match use_consume::<SelectedTx>().0.read().clone() {
            Some(id) => match deposit_quote(&id) {
                Some(quote) => PendingDeposit {
                    quote_id: quote.to_owned(),
                }
                .into_element(),
                None => TransactionDetail { id }.into_element(),
            },
            None => rect()
                .expanded()
                .child(page_header("Transaction", true))
                .into_element(),
        }
    }
}

#[derive(PartialEq)]
struct TransactionDetail {
    id: String,
}

impl Component for TransactionDetail {
    fn render(&self) -> impl IntoElement {
        let id = self.id.clone();
        let engine = use_engine();
        let pending_flow = use_consume::<PendingFlow>().0;

        // Asked about again while under way.
        let detail = use_live(
            {
                let (engine, id) = (engine.clone(), id.clone());
                move || {
                    let (engine, id) = (engine.clone(), id.clone());
                    async move { engine.transaction(&id).await }
                }
            },
            |d| d.view.status == TxStatus::Pending,
        );
        // What the chain shows of a bitcoin withdrawal, until it is well confirmed.
        let broadcast = move || matches!(&*detail.read(), Some(Ok(d)) if broadcast(d));
        let confirmations = use_live(
            {
                let (engine, id) = (engine.clone(), id.clone());
                move || {
                    let (engine, id, asked) = (engine.clone(), id.clone(), broadcast());
                    // None while there is nothing to ask the chain about.
                    async move {
                        match asked {
                            true => engine.confirmations(&id).await.map(Some),
                            false => Ok(None),
                        }
                    }
                }
            },
            |c| c.is_some_and(|c| c.is_none_or(|c| c < 6)),
        );

        let body: Element = match &*detail.read() {
            Some(Ok(detail)) => {
                let confirmations = match &*confirmations.read() {
                    Some(Ok(c)) => *c,
                    _ => None,
                };
                details(detail, confirmations, pending_flow).into_element()
            }
            Some(Err(error)) => notice(error.clone(), NEGATIVE).into_element(),
            None => loading().into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Transaction", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}

/// Whether `detail` is a bitcoin withdrawal the mint broadcast.
fn broadcast(detail: &TxDetail) -> bool {
    detail.onchain && !detail.view.kind.incoming() && detail.payment_proof.is_some()
}

/// `confirmations` are those of a bitcoin withdrawal's transaction, if the chain was asked;
/// `pending_flow` takes the order the payment was made in, to reopen it.
fn details(
    detail: &TxDetail,
    confirmations: Option<Option<u32>>,
    mut pending_flow: State<Option<FlowRequest>>,
) -> Rect {
    let colors = palette();
    let tx = &detail.view;
    let amount_color = match tx.status {
        TxStatus::Failed | TxStatus::LikelyFailed => colors.text_secondary,
        _ if tx.kind.incoming() => POSITIVE,
        _ => colors.text_primary,
    };
    let tint = match tx.status {
        TxStatus::Failed => NEGATIVE,
        TxStatus::LikelyFailed => ACCENT,
        _ if tx.kind.incoming() => POSITIVE,
        _ => OUTGOING,
    };
    let status = match (tx.kind, tx.status) {
        (TxKind::TokenSent, TxStatus::Pending) => "Not claimed yet",
        (TxKind::TokenSent, TxStatus::Done) => "Claimed",
        (TxKind::TokenSent, TxStatus::Failed) => "Taken back",
        (_, TxStatus::Pending) => "Pending",
        (_, TxStatus::LikelyFailed) => "Pending, likely failed",
        (_, TxStatus::Done) => "Done",
        (_, TxStatus::Failed) => "Failed",
    };
    let cassis = matches!(tx.kind, TxKind::CassisSent | TxKind::CassisReceived);

    let mut rows = vec![
        kv_row("Status", status),
        kv_row("Mint", tx.mint_name.clone()),
        kv_row("When", fmt::relative_and_when(tx.at)),
    ];
    if tx.fee_sat > 0 || !tx.kind.incoming() {
        rows.push(kv_row(
            match tx.status {
                TxStatus::Pending => "Fee, at most",
                _ => "Fee",
            },
            fmt::sats(tx.fee_sat),
        ));
    }
    if let Some(confirmations) = confirmations {
        rows.push(kv_row(
            "Confirmations",
            match confirmations {
                None => "Not seen yet".to_owned(),
                Some(0) => "In the mempool".to_owned(),
                Some(n) => n.to_string(),
            },
        ));
    }
    if tx.label.is_some() {
        rows.push(kv_row("Description", tx.description.clone()));
    }
    if let Some(peer) = &tx.peer {
        rows.push(kv_row(
            if tx.kind.incoming() { "From" } else { "To" },
            peer.clone(),
        ));
    }
    if let Some(note) = &tx.note {
        rows.push(kv_row("Note from the payer", note.clone()));
    }
    if let (Some(expires_at), TxStatus::Pending | TxStatus::LikelyFailed) =
        (detail.expires_at, tx.status)
    {
        rows.push(kv_row("Expires", fmt::relative_and_when(expires_at)));
    }
    rows.push(field(
        if cassis { "Payment hash" } else { "Id" },
        tx.id.clone(),
    ));
    if let Some(request) = &detail.payment_request {
        rows.push(field("Paid to", request.clone()));
    }
    if let Some(proof) = &detail.payment_proof {
        rows.push(field("Proof of payment", proof.clone()));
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
                                .color(tint)
                                .text(tx.kind.label()),
                        )
                        .maybe_child(tx_status_pill(tx.status)),
                )
                .child(
                    label()
                        .font_size(36.)
                        .font_weight(FontWeight::BOLD)
                        .color(amount_color)
                        .text(fmt::signed_sats(tx.amount_sat, tx.kind.incoming())),
                )
                .child(
                    label()
                        .font_size(15.)
                        .text_align(TextAlign::Center)
                        .text(tx.title().to_owned()),
                ),
        )
        .child(LabelEditor {
            id: tx.id.clone(),
            label: tx.label.clone(),
        })
        .maybe_child(detail.error.clone().map(|e| notice(e, NEGATIVE)))
        .child(card(rows))
        .maybe_child(detail.sent_token.clone().map(|sent| SentTokenCard {
            id: tx.id.clone(),
            sent,
        }))
        .maybe_child((!detail.cashu.is_empty()).then(|| {
            let mut rows = Vec::new();
            for token in &detail.cashu {
                let what = match (token.kind.incoming(), tx.kind.incoming()) {
                    (false, _) => "Spent in tokens",
                    (true, false) => "Refunded in tokens",
                    (true, true) => "Received in tokens",
                };
                rows.push(kv_row(what, fmt::sats(token.amount_sat)));
                if token.fee_sat > 0 {
                    rows.push(kv_row("Mint fee", fmt::sats(token.fee_sat)));
                }
            }
            rect()
                .width(Size::fill())
                .spacing(8.)
                .child(heading("Cashu"))
                .child(card(rows))
        }))
        .maybe_child((!detail.claimed_proofs.is_empty()).then(|| ProofAmounts {
            title: "Received HTLC proofs",
            amounts: detail.claimed_proofs.clone(),
        }))
        .maybe_child((!detail.pending_htlcs.is_empty()).then(|| LockedProofs {
            proofs: detail.pending_htlcs.clone(),
            link: false,
        }))
        .maybe_child((!detail.route.is_empty()).then(|| {
            rect()
                .width(Size::fill())
                .spacing(8.)
                .child(heading("Route"))
                .child(card(
                    detail
                        .route
                        .iter()
                        .enumerate()
                        .map(|(i, hop)| {
                            let failed = detail.failed_hop == u32::try_from(i).ok();
                            kv_row(
                                format!("{}. {} → {}", i + 1, hop.from, hop.to),
                                if failed {
                                    format!("failed · {}", fmt::short(&hop.node))
                                } else {
                                    fmt::short(&hop.node)
                                },
                            )
                        })
                        .collect(),
                ))
        }))
        .maybe_child(detail.cop_session.clone().map(|session| {
            let uri = freya_cop::CopUri::parse(&session.uri).ok();
            let title = tx
                .peer
                .clone()
                .or_else(|| session.name.clone())
                .or_else(|| uri.as_ref().map(|u| fmt::short(&u.endpoint)))
                .unwrap_or_else(|| fmt::short(&session.uri));
            rect()
                .width(Size::fill())
                .spacing(8.)
                .child(heading("Order"))
                .child(card(vec![
                    kv_row("Name", title),
                    kv_row("Last opened", fmt::relative_and_when(session.last_opened)),
                    field("Address", session.uri.clone()),
                    field("Session", session.id.0.clone()),
                ]))
                .maybe_child(uri.map(|uri| {
                    let id = session.id.0.clone();
                    wide_button("Reopen the order")
                        .outline()
                        .on_press(move |_| {
                            pending_flow.set(Some(FlowRequest {
                                uri: uri.clone(),
                                session: Some(id.clone()),
                            }));
                            let _ = RouterContext::get().push(Route::Order);
                        })
                }))
        }))
}

/// A token sent and not claimed yet: to be given again, or merged back into the wallet.
#[derive(PartialEq)]
struct SentTokenCard {
    id: String,
    sent: SentToken,
}

impl Component for SentTokenCard {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);

        let merge = {
            let id = self.id.clone();
            move |_| {
                if busy() {
                    return;
                }
                busy.set(true);
                error.set(None);
                let (engine, id) = (engine.clone(), id.clone());
                spawn(async move {
                    let outcome = engine.reclaim_token(&id).await;
                    busy.set(false);
                    if let Err(e) = outcome {
                        error.set(Some(e));
                    }
                    // Taken back, or found claimed meanwhile: the transaction shows which.
                    bump(refresh);
                });
            }
        };

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(heading("Token"))
            .child(QrCard {
                data: self.sent.token.clone(),
            })
            .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
            .maybe(self.sent.reclaimable, |el| {
                el.child(
                    wide_button(if busy() {
                        "Merging back…"
                    } else {
                        "Merge back into the wallet"
                    })
                    .outline()
                    .enabled(!busy())
                    .on_press(merge),
                )
            })
    }
}

/// The user's own label for a transaction, shown in place of its description.
#[derive(PartialEq)]
struct LabelEditor {
    id: String,
    label: Option<String>,
}

impl Component for LabelEditor {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let text = use_state({
            let label = self.label.clone();
            move || label.unwrap_or_default()
        });
        let mut error = use_state(|| None::<String>);
        let typed = text.read().trim().to_owned();
        let changed = typed != self.label.clone().unwrap_or_default();

        let mut save = {
            let (engine, id) = (engine.clone(), self.id.clone());
            move || {
                let typed = text.read().trim().to_owned();
                match engine.set_label(&id, Some(typed)) {
                    Ok(()) => {
                        error.set(None);
                        bump(refresh);
                    }
                    Err(e) => error.set(Some(e)),
                }
            }
        };

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .spacing(8.)
                    .cross_align(Alignment::center())
                    .child(
                        Input::new(text)
                            .width(Size::flex(1.))
                            .placeholder("Add a label")
                            .on_submit({
                                let mut save = save.clone();
                                move |_: String| save()
                            }),
                    )
                    .maybe(changed, |el| {
                        el.child(
                            button()
                                .filled()
                                .on_press(move |_| save())
                                .child(if typed.is_empty() { "Remove" } else { "Save" }),
                        )
                    }),
            )
            .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
    }
}
