use freya::{icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    engine::{AcceptedMint, CashuRequest, RequestOptions},
    fmt,
    state::SelectedMint,
    ui::*,
};

/// A Cashu payment request to pay, and whether it was read from a terminal's tag: the token then
/// goes back to it with another tap.
#[derive(Clone, PartialEq)]
pub struct PendingRequest {
    pub request: CashuRequest,
    pub tapped: bool,
}

#[derive(Clone, PartialEq)]
enum Step {
    Choosing,
    /// The token is made, and waits for the terminal to be tapped again.
    Tap(String),
    /// The token, to hand over some other way.
    Token(String),
    Done,
    Failed(String),
}

/// A payment request: the mints it can be paid from, to choose one, or, when none holds enough,
/// the mints the payee takes, to add or fund. Closing it sets `state` to none.
#[derive(PartialEq)]
pub struct RequestCard {
    pub pending: PendingRequest,
    pub state: State<Option<PendingRequest>>,
}

impl Component for RequestCard {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let colors = palette();
        let mut state = self.state;
        let PendingRequest { request, tapped } = self.pending.clone();
        let mut step = use_state(|| Step::Choosing);
        let mut chosen = use_state(|| 0usize);
        let mut busy = use_state(|| false);
        let written = use_state(|| None::<Result<(), String>>);
        let options = use_live(
            {
                let (engine, request) = (engine.clone(), request.clone());
                move || {
                    let (engine, request) = (engine.clone(), request.clone());
                    async move { engine.request_options(&request).await }
                }
            },
            |_| false,
        );

        use_side_effect(move || {
            if let Some(Ok(())) = *written.read() {
                step.set(Step::Done);
            }
        });
        // Closed while waiting for the tap: the next tag is read again.
        use_drop(|| {
            #[cfg(target_os = "android")]
            crate::nfc::cancel_write();
        });

        let card = rect()
            .width(Size::fill())
            .spacing(14.)
            .child(
                label()
                    .font_size(13.)
                    .color(colors.text_secondary)
                    .text("Payment request"),
            )
            .child(
                label()
                    .font_size(34.)
                    .font_weight(FontWeight::BOLD)
                    .text(fmt::sats(request.amount_sat)),
            )
            .maybe_child(
                request
                    .description
                    .clone()
                    .map(|d| kv_row("Description", d)),
            );
        let close = move |text: &'static str| {
            wide_button(text)
                .outline()
                .on_press(move |_| state.set(None))
        };

        match step.read().clone() {
            Step::Choosing => {}
            Step::Tap(token) => {
                let error = match &*written.read() {
                    Some(Err(e)) => Some(notice(e.clone(), NEGATIVE)),
                    _ => None,
                };
                return card
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(16.)
                            .spacing(10.)
                            .cross_align(Alignment::center())
                            .child(icon(lucide::smartphone_nfc(), 48., ACCENT))
                            .child(
                                label()
                                    .text_align(TextAlign::Center)
                                    .text("Hold your phone to the terminal again to pay."),
                            ),
                    )
                    .maybe_child(error)
                    .child(action_rows(vec![
                        wide_button("Show token")
                            .flat()
                            .on_press(move |_| {
                                #[cfg(target_os = "android")]
                                crate::nfc::cancel_write();
                                step.set(Step::Token(token.clone()));
                            })
                            .into_element(),
                        close("Cancel").into_element(),
                    ]))
                    .into_element();
            }
            Step::Token(token) => {
                return card
                    .child(QrCard { data: token })
                    .child(notice(
                        "Give this token to the payee. Until they claim it, you can take it back from its transaction.",
                        ACCENT,
                    ))
                    .child(close("Done"))
                    .into_element();
            }
            Step::Done => {
                return card
                    .child(notice(
                        format!("Sent {} to the terminal", fmt::sats(request.amount_sat)),
                        POSITIVE,
                    ))
                    .child(close("Done"))
                    .into_element();
            }
            Step::Failed(e) => {
                return card
                    .child(notice(e, NEGATIVE))
                    .child(close("Close"))
                    .into_element();
            }
        }

        let options: RequestOptions = match options.read().clone() {
            None => return card.child(loading()).into_element(),
            Some(Err(e)) => {
                return card
                    .child(notice(e, NEGATIVE))
                    .child(close("Close"))
                    .into_element();
            }
            Some(Ok(options)) => options,
        };
        if options.payable.is_empty() {
            return card
                .child(MintsToFund {
                    accepted: options.accepted,
                    any: request.mints.is_empty(),
                    state,
                })
                .child(close("Close"))
                .into_element();
        }

        let current = options
            .payable
            .get(chosen())
            .or(options.payable.first())
            .map(|m| m.url.clone());
        let pay = move |_| {
            let Some(url) = current.clone() else {
                return;
            };
            if busy() {
                return;
            }
            busy.set(true);
            let (engine, request) = (engine.clone(), request.clone());
            spawn(async move {
                match engine.pay_request(&request, &url).await {
                    Ok(token) => {
                        bump(refresh);
                        if tapped {
                            #[cfg(target_os = "android")]
                            crate::nfc::write(&token, written);
                            step.set(Step::Tap(token));
                        } else {
                            step.set(Step::Token(token));
                        }
                    }
                    Err(e) => step.set(Step::Failed(e)),
                }
                busy.set(false);
            });
        };

        card.child(
            rect()
                .width(Size::fill())
                .spacing(6.)
                .child(
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .text("Pay from"),
                )
                .children(options.payable.iter().enumerate().map(|(i, mint)| {
                    rect()
                        .key(mint.url.clone())
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .padding((10., 12.))
                        .spacing(8.)
                        .corner_radius(12.)
                        .background(if chosen() == i {
                            ACCENT.with_a(40)
                        } else {
                            colors.surface_tertiary
                        })
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| chosen.set(i))
                        .child(
                            label()
                                .width(Size::flex(1.))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .text(mint.title()),
                        )
                        .child(
                            label()
                                .color(colors.text_secondary)
                                .text(fmt::sats(mint.balance_sat)),
                        )
                        .into_element()
                })),
        )
        .child(action_rows(vec![
            wide_button(if busy() { "Paying…" } else { "Pay" })
                .filled()
                .enabled(!busy())
                .on_press(pay)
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

/// None of the wallet's mints the payee takes holds enough: the mints it takes, those of the
/// wallet with what they hold, to open and fund, and the others to add.
#[derive(PartialEq)]
struct MintsToFund {
    accepted: Vec<AcceptedMint>,
    /// Whether the payee takes any mint, and these are the wallet's own.
    any: bool,
    state: State<Option<PendingRequest>>,
}

impl Component for MintsToFund {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let colors = palette();
        let mut selected = use_consume::<SelectedMint>().0;
        let mut adding = use_state(|| None::<String>);
        let mut error = use_state(|| None::<String>);
        let mut state = self.state;

        let text = if self.any {
            "None of your mints holds enough. Fund one, then pay again."
        } else {
            "The payee takes only these mints, and none of yours holds enough. Add or fund one, then pay again."
        };

        rect()
            .width(Size::fill())
            .spacing(6.)
            .child(notice(text, NEGATIVE))
            .children(self.accepted.iter().map(|mint| {
                let url = mint.url.clone();
                let row = rect()
                    .key(url.clone())
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .padding((10., 12.))
                    .spacing(8.)
                    .corner_radius(12.)
                    .cross_align(Alignment::center())
                    .background(colors.surface_tertiary)
                    .child(
                        label()
                            .width(Size::flex(1.))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(mint.title.clone()),
                    );
                match mint.held {
                    // One of the wallet's: its page, to fund it.
                    Some(held) => row
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            selected.set(Some(url.clone()));
                            state.set(None);
                            let _ = RouterContext::get().push(Route::Mint);
                        })
                        .child(label().color(colors.text_secondary).text(fmt::sats(held)))
                        .child(icon(lucide::chevron_right(), 16., colors.text_secondary)),
                    None => {
                        let busy = adding.read().as_deref() == Some(url.as_str());
                        let engine = engine.clone();
                        row.child(
                            button()
                                .enabled(adding.read().is_none())
                                .on_press(move |_| {
                                    adding.set(Some(url.clone()));
                                    error.set(None);
                                    let (engine, url) = (engine.clone(), url.clone());
                                    spawn(async move {
                                        match engine.add_mint(&url).await {
                                            Ok(_) => bump(refresh),
                                            Err(e) => error.set(Some(e)),
                                        }
                                        adding.set(None);
                                    });
                                })
                                .child(if busy { "Adding…" } else { "Add" }),
                        )
                    }
                }
                .into_element()
            }))
            .maybe_child(error.read().clone().map(|e| notice(e, NEGATIVE)))
    }
}
