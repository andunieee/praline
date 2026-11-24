//! The proofs of a mint as pills that wrap, each opening to what there is to know of it.

use freya::{prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{LockedProofView, ProofView},
    fmt,
    state::SelectedTx,
    ui::*,
};

/// A proof as a pill: its amount, then `note` smaller. `open` marks the one whose details show;
/// `dim` one that cannot be spent now.
fn proof_pill(text: String, note: Option<String>, open: bool, dim: bool) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .spacing(6.)
        .cross_align(Alignment::center())
        .padding((7., 12.))
        .corner_radius(99.)
        .background(if open {
            ACCENT.with_a(48)
        } else {
            colors.surface_secondary
        })
        .border(
            Border::new()
                .fill(if open { ACCENT } else { colors.border })
                .width(1.)
                .alignment(BorderAlignment::Inner),
        )
        .cursor(CursorIcon::Pointer)
        .child(
            label()
                .font_size(14.)
                .font_weight(FontWeight::BOLD)
                .color(if dim {
                    colors.text_secondary
                } else {
                    colors.text_primary
                })
                .max_lines(1)
                .text(text),
        )
        .maybe_child(note.map(|note| {
            label()
                .font_size(12.)
                .color(colors.text_secondary)
                .max_lines(1)
                .text(note)
        }))
}

/// Pills side by side, wrapping onto the next line at the edge.
fn pills(children: Vec<Element>) -> Rect {
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::wrap_spacing(8.))
        .spacing(8.)
        .children(children)
}

/// The proofs the cdk wallet holds at a mint.
#[derive(PartialEq)]
pub struct HeldProofs {
    pub proofs: Vec<ProofView>,
}

impl Component for HeldProofs {
    fn render(&self) -> impl IntoElement {
        // By `Y`, so the open one stays open when the list is loaded again.
        let mut open = use_state(|| None::<String>);
        let current = open.read().clone();
        let details = self
            .proofs
            .iter()
            .find(|p| Some(&p.y) == current.as_ref())
            .map(|p| {
                card(vec![
                    kv_row("Amount", fmt::sats(p.amount_sat)),
                    kv_row("State", if p.reserved { "In use" } else { "Spendable" }),
                    field("Keyset", p.keyset.clone()),
                    field("Secret", p.secret.clone()),
                    field("Y", p.y.clone()),
                ])
            });

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(heading("Proofs"))
            .child(if self.proofs.is_empty() {
                empty_state("No proofs.").into_element()
            } else {
                pills(
                    self.proofs
                        .iter()
                        .map(|p| {
                            let y = p.y.clone();
                            proof_pill(
                                fmt::sats(p.amount_sat),
                                None,
                                current.as_ref() == Some(&p.y),
                                p.reserved,
                            )
                            .key(y.clone())
                            .on_press(move |_| {
                                let next = (open.read().as_ref() != Some(&y)).then(|| y.clone());
                                open.set(next);
                            })
                            .into_element()
                        })
                        .collect(),
                )
                .into_element()
            })
            .maybe_child(details)
    }
}

/// The amounts of proofs a payment claimed, as pills. Only the amounts are kept: receiving swaps
/// the proofs for new ones.
#[derive(PartialEq)]
pub struct ProofAmounts {
    pub title: &'static str,
    pub amounts: Vec<u64>,
}

impl Component for ProofAmounts {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(heading(self.title))
            .child(pills(
                self.amounts
                    .iter()
                    .map(|&amount| proof_pill(fmt::sats(amount), None, false, false).into_element())
                    .collect(),
            ))
    }
}

/// HTLC-locked proofs waiting to be claimed or refunded. With `link`, the details of one lead to
/// the payment that locked it.
#[derive(PartialEq)]
pub struct LockedProofs {
    pub proofs: Vec<LockedProofView>,
    pub link: bool,
}

impl Component for LockedProofs {
    fn render(&self) -> impl IntoElement {
        // By secret, which no two proofs share.
        let mut open = use_state(|| None::<String>);
        let selected_tx = use_consume::<SelectedTx>().0;
        let current = open.read().clone();
        let link = self.link;
        let details = self
            .proofs
            .iter()
            .find(|p| Some(&p.secret) == current.as_ref())
            .map(|p| {
                let hash = p.payment_hash.clone();
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .child(card(vec![
                        kv_row("Amount", fmt::sats(p.amount_sat)),
                        kv_row("Refundable", fmt::relative_and_when(p.refundable_at)),
                        kv_row("Network", p.network.clone()),
                        field("Keyset", p.keyset.clone()),
                        field("Payment hash", p.payment_hash.clone()),
                        field("Secret", p.secret.clone()),
                    ]))
                    .maybe(link, |el| {
                        el.child(wide_button("Open the payment").outline().on_press({
                            let mut selected_tx = selected_tx;
                            move |_| {
                                selected_tx.set(Some(hash.clone()));
                                let _ = RouterContext::get().push(Route::Transaction);
                            }
                        }))
                    })
            });

        rect()
            .width(Size::fill())
            .spacing(8.)
            .child(heading("Pending HTLC proofs"))
            .child(pills(
                self.proofs
                    .iter()
                    .map(|p| {
                        let secret = p.secret.clone();
                        proof_pill(
                            fmt::sats(p.amount_sat),
                            Some(fmt::relative(p.refundable_at)),
                            current.as_ref() == Some(&p.secret),
                            false,
                        )
                        .key(secret.clone())
                        .on_press(move |_| {
                            let next =
                                (open.read().as_ref() != Some(&secret)).then(|| secret.clone());
                            open.set(next);
                        })
                        .into_element()
                    })
                    .collect(),
            ))
            .maybe_child(details)
    }
}
