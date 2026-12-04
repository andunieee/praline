use freya::{clipboard::Clipboard, prelude::*, router::RouterContext};

use crate::{
    engine::TokenPreview,
    fmt,
    scan::{VIEWFINDER, Viewfinder},
    screens::{sheet_card, use_selected_mint},
    ui::*,
};

#[derive(Clone, PartialEq)]
enum Sent {
    Asking,
    Token(String, u64),
    Failed(String),
}

/// Ecash out of the mint as a token to hand to someone.
#[derive(PartialEq)]
pub struct SendTokenScreen;

impl Component for SendTokenScreen {
    fn render(&self) -> impl IntoElement {
        let Some(url) = use_selected_mint() else {
            return page_header("Send token", true).into_element();
        };
        let engine = use_engine();
        let refresh = use_refresh();
        let amount = use_state(|| 0u64);
        let mut sent = use_state(|| Sent::Asking);
        let mut busy = use_state(|| false);

        let make = move |_| {
            if amount() == 0 || busy() {
                return;
            }
            busy.set(true);
            let (engine, url, sats) = (engine.clone(), url.clone(), amount());
            spawn(async move {
                match engine.send_token(&url, sats, None).await {
                    Ok(token) => {
                        bump(refresh);
                        sent.set(Sent::Token(token, sats));
                    }
                    Err(e) => sent.set(Sent::Failed(e)),
                }
                busy.set(false);
            });
        };

        let body: Element = match sent.read().clone() {
            Sent::Asking => rect()
                .width(Size::fill())
                .spacing(16.)
                .child(AmountKeypad {
                    amount,
                    presets: &[],
                    variable: false,
                    fiat: None,
                })
                .child(
                    wide_button(if busy() {
                        "Making the token…"
                    } else {
                        "Create token"
                    })
                    .filled()
                    .enabled(amount() > 0 && !busy())
                    .on_press(make),
                )
                .into_element(),
            Sent::Token(token, sats) => rect()
                .width(Size::fill())
                .spacing(16.)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .font_size(28.)
                        .font_weight(FontWeight::BOLD)
                        .text(fmt::sats(sats)),
                )
                .child(QrCard { data: token })
                .child(wide_button("Done").filled().on_press(|_| {
                    RouterContext::get().go_back();
                }))
                .into_element(),
            Sent::Failed(error) => rect()
                .width(Size::fill())
                .spacing(12.)
                .child(notice(error, NEGATIVE))
                .child(
                    wide_button("Try again")
                        .outline()
                        .on_press(move |_| sent.set(Sent::Asking)),
                )
                .into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Send token", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .child(body),
            )
            .into_element()
    }
}

/// A token somebody gave: shown, then redeemed into the wallet if the user confirms.
#[derive(PartialEq)]
pub struct ReceiveTokenScreen;

impl Component for ReceiveTokenScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut token = use_state(String::new);
        let mut busy = use_state(|| false);
        let mut error = use_state(|| None::<String>);
        let mut pending = use_state(|| None::<PendingToken>);

        #[cfg(target_os = "android")]
        {
            let mut scan = crate::scanner::use_scan_result();
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    token.set(contents.trim().to_owned());
                    // Keep the camera live so another code can replace this one.
                    crate::scanner::resume();
                }
            });
        }

        let open = move |_| {
            let text = token.read().trim().to_owned();
            if text.is_empty() || busy() {
                return;
            }
            busy.set(true);
            error.set(None);
            let engine = engine.clone();
            spawn(async move {
                match engine.inspect_token(&text).await {
                    Ok(preview) => {
                        token.set(String::new());
                        pending.set(Some(PendingToken {
                            token: text,
                            preview,
                        }));
                    }
                    Err(e) => error.set(Some(e)),
                }
                busy.set(false);
            });
        };

        let outcome = error.read().clone().map(|e| notice(e, NEGATIVE));

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Redeem a token", true))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(12.)
                    .cross_align(Alignment::center())
                    .child(Viewfinder { size: VIEWFINDER })
                    .child(
                        Input::new(token)
                            .width(Size::fill())
                            .placeholder("cashuA… / cashuB…"),
                    )
                    .child(wide_button("Paste").outline().on_press(move |_| {
                        spawn(async move {
                            if let Ok(text) = Clipboard::get_text().await {
                                token.set(text.trim().to_owned());
                            }
                        });
                    }))
                    .maybe_child(outcome)
                    .child(
                        wide_button(if busy() { "Reading…" } else { "Redeem" })
                            .filled()
                            .enabled(!token.read().trim().is_empty() && !busy())
                            .on_press(open),
                    ),
            )
            .maybe_child(pending.read().clone().map(|pending_token| {
                overlay(
                    sheet_card().child(RedeemCard {
                        pending: pending_token,
                        state: pending,
                    }),
                    pending,
                )
            }))
    }
}

/// A token scanned or pasted, waiting for the user to redeem it.
#[derive(Clone, PartialEq)]
pub(crate) struct PendingToken {
    pub token: String,
    pub preview: TokenPreview,
}

/// What a token holds and where, and whether to redeem it: its proofs are swapped at its mint
/// for new ones only the wallet knows. Closing it sets `state` to none.
#[derive(PartialEq)]
pub(crate) struct RedeemCard {
    pub pending: PendingToken,
    pub state: State<Option<PendingToken>>,
}

impl Component for RedeemCard {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let colors = palette();
        let mut busy = use_state(|| false);
        let mut result = use_state(|| None::<Result<u64, String>>);
        let mut state = self.state;
        let PendingToken { token, preview } = self.pending.clone();

        let redeem = move |_| {
            if busy() {
                return;
            }
            busy.set(true);
            let (engine, token) = (engine.clone(), token.clone());
            spawn(async move {
                let outcome = engine.receive_token(&token).await.map(|(_, sats)| sats);
                if outcome.is_ok() {
                    bump(refresh);
                }
                result.set(Some(outcome));
                busy.set(false);
            });
        };

        let card = rect()
            .width(Size::fill())
            .spacing(14.)
            .child(
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text("Ecash token"),
            )
            .child(
                label()
                    .font_size(34.)
                    .font_weight(FontWeight::BOLD)
                    .text(fmt::sats(preview.amount_sat)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .child(kv_row("Mint", preview.mint_title.clone()))
                    .maybe_child(preview.memo.clone().map(|m| kv_row("Memo", m))),
            );

        if let Some(outcome) = result.read().clone() {
            let redeemed = outcome.is_ok();
            return card
                .child(match outcome {
                    Ok(sats) => notice(format!("Received {}", fmt::sats(sats)), POSITIVE),
                    Err(e) => notice(e, NEGATIVE),
                })
                .child(
                    wide_button(if redeemed { "Done" } else { "Close" })
                        .outline()
                        .on_press(move |_| state.set(None)),
                )
                .into_element();
        }

        card.maybe_child((!preview.known).then(|| {
            notice(
                format!(
                    "{} is not one of your mints. Its ecash may be worthless: redeeming adds the \
                     mint to the wallet and trusts it to honor these proofs.",
                    preview.mint_url
                ),
                ACCENT,
            )
        }))
        .child(action_rows(vec![
            wide_button(if busy() { "Redeeming…" } else { "Redeem" })
                .filled()
                .enabled(!busy())
                .on_press(redeem)
                .into_element(),
            wide_button("Not now")
                .flat()
                .enabled(!busy())
                .on_press(move |_| state.set(None))
                .into_element(),
        ]))
        .into_element()
    }
}
