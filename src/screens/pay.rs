use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};

use crate::{
    app::Route,
    fmt,
    scan::{VIEWFINDER, Viewfinder},
    screens::{PayCard, PendingToken, RedeemCard, Sheet, message_card, sheet_card},
    state::{FlowRequest, PendingFlow, PendingInvoice, SelectedMint},
    ui::*,
};

/// What a scanned or pasted text is for.
enum Scanned {
    /// A cashu token to redeem, maybe as a `cashu:` URI.
    Token(String),
    /// A Lightning invoice to pay out of a mint.
    Lightning(String),
    /// A Cassis invoice, which is JSON.
    Cassis(String),
    /// Anything else: an order (`cop://…` or a web address).
    Order(String),
}

fn classify(raw: &str) -> Scanned {
    let text = raw.trim();
    let lower = text.to_ascii_lowercase();
    let bare = lower.strip_prefix("lightning:").unwrap_or(&lower);
    if lower.starts_with("cashu") {
        Scanned::Token(text.to_owned())
    } else if text.starts_with('{') {
        Scanned::Cassis(text.to_owned())
    } else if ["lnbc", "lntb", "lnbcrt", "lntbs"]
        .iter()
        .any(|p| bare.starts_with(p))
    {
        let skip = if lower.starts_with("lightning:") {
            "lightning:".len()
        } else {
            0
        };
        Scanned::Lightning(text[skip..].to_owned())
    } else {
        Scanned::Order(text.to_owned())
    }
}

/// Where payments start: scan or paste an order, an invoice or a token. Orders opened before are
/// listed to be reopened.
#[derive(PartialEq)]
pub struct PayScreen;

impl Component for PayScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let refresh = use_refresh();
        let mut pending_flow = use_consume::<PendingFlow>().0;
        let mut selected = use_consume::<SelectedMint>().0;
        let mut pending_invoice = use_consume::<PendingInvoice>().0;
        let mut input = use_state(String::new);
        let mut busy = use_state(|| false);
        let mut message = use_state(|| None::<Result<String, String>>);
        let mut sheet = use_state(|| None::<Sheet>);
        let mut redeem = use_state(|| None::<PendingToken>);

        let open = {
            let engine = engine.clone();
            move |raw: String, from_scan: bool| {
                if raw.trim().is_empty() || busy() {
                    rescan(from_scan);
                    return;
                }
                message.set(None);
                match classify(&raw) {
                    Scanned::Token(token) => {
                        busy.set(true);
                        let engine = engine.clone();
                        spawn(async move {
                            match engine.inspect_token(&token).await {
                                Ok(preview) => {
                                    input.set(String::new());
                                    redeem.set(Some(PendingToken { token, preview }));
                                }
                                Err(e) => {
                                    message.set(Some(Err(e)));
                                    rescan(from_scan);
                                }
                            }
                            busy.set(false);
                        });
                    }
                    Scanned::Lightning(invoice) => {
                        busy.set(true);
                        let engine = engine.clone();
                        spawn(async move {
                            match engine.mints().await {
                                Ok(mints) => {
                                    let payers = mints.into_iter().filter(|m| m.lightning_withdraw);
                                    match payers.max_by_key(|m| m.balance_sat) {
                                        Some(mint) => {
                                            selected.set(Some(mint.url));
                                            pending_invoice.set(Some(invoice));
                                            let _ = RouterContext::get().push(Route::Withdraw);
                                        }
                                        None => {
                                            message.set(Some(Err(
                                                "None of your mints pays Lightning invoices."
                                                    .into(),
                                            )));
                                            rescan(from_scan);
                                        }
                                    }
                                }
                                Err(e) => {
                                    message.set(Some(Err(e)));
                                    rescan(from_scan);
                                }
                            }
                            busy.set(false);
                        });
                    }
                    Scanned::Cassis(text) => {
                        let invoice = match serde_json::from_str(&text) {
                            Ok(invoice) => invoice,
                            Err(e) => {
                                message.set(Some(Err(format!("not a Cassis invoice: {e}"))));
                                rescan(from_scan);
                                return;
                            }
                        };
                        busy.set(true);
                        let engine = engine.clone();
                        spawn(async move {
                            match engine.offer(invoice).await {
                                Ok(offer) => {
                                    input.set(String::new());
                                    sheet.set(Some(Sheet::Pay { offer }));
                                }
                                Err(e) => {
                                    message.set(Some(Err(e)));
                                    rescan(from_scan);
                                }
                            }
                            busy.set(false);
                        });
                    }
                    Scanned::Order(text) => {
                        busy.set(true);
                        let engine = engine.clone();
                        spawn(async move {
                            let resolved = engine
                                .run(async move {
                                    freya_cop::resolve(&text).await.map_err(|e| e.to_string())
                                })
                                .await;
                            match resolved {
                                Ok(uri) => {
                                    pending_flow.set(Some(FlowRequest { uri, session: None }));
                                    input.set(String::new());
                                    let _ = RouterContext::get().push(Route::Order);
                                }
                                Err(e) => {
                                    message.set(Some(Err(e)));
                                    rescan(from_scan);
                                }
                            }
                            busy.set(false);
                        });
                    }
                }
            }
        };

        #[cfg(target_os = "android")]
        {
            let mut scan = crate::scanner::use_scan_result();
            let mut open = open.clone();
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    open(contents, true);
                }
            });
            // A scanned invoice or token opens a sheet: scan again once it is closed.
            use_side_effect(move || {
                if sheet.read().is_none() && redeem.read().is_none() {
                    crate::scanner::resume();
                }
            });
        }

        let recent = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move {
                    let mut flows = engine
                        .db()
                        .cop_sessions()
                        .all()
                        .map_err(|e| e.to_string())?;
                    flows.sort_by_key(|f| std::cmp::Reverse(f.last_opened));
                    flows.truncate(8);
                    Ok::<_, String>(flows)
                }
            }
        });

        let recent_rows: Vec<Element> = match &*recent.state().read() {
            FutureState::Fulfilled(Ok(flows)) => flows
                .iter()
                .filter_map(|flow| {
                    let uri = freya_cop::CopUri::parse(&flow.uri).ok()?;
                    let session = flow.id.0.clone();
                    let title = flow
                        .name
                        .clone()
                        .unwrap_or_else(|| fmt::short(&uri.endpoint));
                    let colors = palette();
                    Some(
                        rect()
                            .key(session.clone())
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::flex())
                            .padding((10., 0.))
                            .spacing(12.)
                            .cross_align(Alignment::center())
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |_| {
                                pending_flow.set(Some(FlowRequest {
                                    uri: uri.clone(),
                                    session: Some(session.clone()),
                                }));
                                let _ = RouterContext::get().push(Route::Order);
                            })
                            .child(icon_badge(lucide::store(), 38., ACCENT, ACCENT.with_a(36)))
                            .child(
                                rect()
                                    .width(Size::flex(1.))
                                    .child(label().font_size(15.).max_lines(1).text(title))
                                    .child(
                                        label()
                                            .font_size(12.)
                                            .color(colors.text_secondary)
                                            .text(fmt::relative(flow.last_opened)),
                                    ),
                            )
                            .into_element(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };

        let outcome: Option<Rect> = message.read().clone().map(|m| match m {
            Ok(text) => notice(text, POSITIVE),
            Err(e) => notice(e, NEGATIVE),
        });

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Pay", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .spacing(16.)
                    .cross_align(Alignment::center())
                    .child(Viewfinder { size: VIEWFINDER })
                    .child(
                        Input::new(input)
                            .width(Size::fill())
                            .placeholder("cop://… · example.com/order · lnbc… · cashu…")
                            .on_submit({
                                let mut open = open.clone();
                                move |text: String| open(text, false)
                            }),
                    )
                    .child(
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::flex())
                            .spacing(8.)
                            .child(
                                button()
                                    .width(Size::flex(1.))
                                    .outline()
                                    .on_press(move |_| {
                                        spawn(async move {
                                            if let Ok(text) = Clipboard::get_text().await {
                                                input.set(text.trim().to_owned());
                                            }
                                        });
                                    })
                                    .child("Paste"),
                            )
                            .child(
                                button()
                                    .width(Size::flex(2.))
                                    .filled()
                                    .enabled(!input.read().trim().is_empty() && !busy())
                                    .on_press({
                                        let mut open = open.clone();
                                        move |_| open(input.read().clone(), false)
                                    })
                                    .child(if busy() { "Opening…" } else { "Open" }),
                            ),
                    )
                    .maybe_child(outcome)
                    .maybe(!recent_rows.is_empty(), |el| {
                        el.child(section(
                            "Recent orders",
                            rect().width(Size::fill()).children(recent_rows),
                        ))
                    }),
            )
            .maybe_child(sheet.read().clone().map(|s| match s {
                Sheet::Pay { offer } => overlay(sheet_card().child(PayCard {
                    offer,
                    state: sheet,
                    peer: None,
                    cop_session: None,
                })),
                Sheet::Message(result) => overlay(message_card(sheet_card(), &result, sheet)),
                // Only a page offers money.
                Sheet::Receive { .. } => rect(),
            }))
            .maybe_child(redeem.read().clone().map(|pending| {
                overlay(sheet_card().child(RedeemCard {
                    pending,
                    state: redeem,
                }))
            }))
    }
}

/// Starts the scanner again when a scanned code did not open anything.
fn rescan(from_scan: bool) {
    if from_scan {
        #[cfg(target_os = "android")]
        crate::scanner::resume();
    }
}
