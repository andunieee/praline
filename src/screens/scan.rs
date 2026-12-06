use freya::{clipboard::Clipboard, icons::lucide, prelude::*, router::RouterContext};
use freya_cop::CopUri;

use crate::{
    app::Route,
    engine::{payment_request, store::Contact},
    links::{BitcoinLink, bitcoin_link, is_payment_request},
    scan::{VIEWFINDER, Viewfinder},
    screens::{
        PayCard, PendingRequest, PendingToken, RedeemCard, RequestCard, Sheet, message_card,
        sheet_card,
    },
    state::{AddingContact, FlowRequest, PendingFlow, PendingInvoice, SelectedMint},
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
    /// A Cashu payment request, maybe in a `bitcoin:` URI.
    Request(String),
    /// A `bitcoin:` URI with nothing to pay it with but an address or a Lightning invoice.
    Bitcoin,
    /// Anything else: an order (`cop://…`, a web address, or in a `bitcoin:` URI).
    Order(String),
}

/// Where a text to open came from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Typed,
    Camera,
    /// The tag of a terminal: what pays it goes back to it.
    Tap,
}

fn classify(raw: &str) -> Scanned {
    let text = raw.trim();
    let lower = text.to_ascii_lowercase();
    let bare = lower.strip_prefix("lightning:").unwrap_or(&lower);
    let request = text
        .get(..6)
        .filter(|s| s.eq_ignore_ascii_case("cashu:"))
        .map_or(text, |_| &text[6..]);
    if let Some(link) = bitcoin_link(text) {
        match link {
            BitcoinLink::Order(uri) => Scanned::Order(uri),
            BitcoinLink::Request(request) => Scanned::Request(request),
            BitcoinLink::Other => Scanned::Bitcoin,
        }
    } else if is_payment_request(request) {
        Scanned::Request(request.to_owned())
    } else if lower.starts_with("cashu") {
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

/// Where money moves: scan or paste an order or an invoice to pay, or a token to take, or ask to
/// be paid.
#[derive(PartialEq)]
pub struct ScanScreen;

impl Component for ScanScreen {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut pending_flow = use_consume::<PendingFlow>().0;
        let mut selected = use_consume::<SelectedMint>().0;
        let mut pending_invoice = use_consume::<PendingInvoice>().0;
        let mut input = use_state(String::new);
        let mut busy = use_state(|| false);
        let mut message = use_state(|| None::<Result<String, String>>);
        let mut sheet = use_state(|| None::<Sheet>);
        let mut redeem = use_state(|| None::<PendingToken>);
        let mut request = use_state(|| None::<PendingRequest>);
        let refresh = use_refresh();
        let mut adding_contact = use_consume::<AddingContact>().0;

        let open = {
            let engine = engine.clone();
            move |raw: String, source: Source| {
                let from_scan = source == Source::Camera;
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
                    Scanned::Request(text) => match payment_request(&text) {
                        Ok(parsed) => {
                            input.set(String::new());
                            request.set(Some(PendingRequest {
                                request: parsed,
                                tapped: source == Source::Tap,
                            }));
                        }
                        Err(e) => {
                            message.set(Some(Err(e)));
                            rescan(from_scan);
                        }
                    },
                    Scanned::Bitcoin => {
                        message.set(Some(Err(
                            "This bitcoin: link has no Cashu or Cassis payment.".into(),
                        )));
                        rescan(from_scan);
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
            let mut open_scanned = open.clone();
            use_side_effect(move || {
                let scanned = scan.read().clone();
                if let Some(contents) = scanned {
                    scan.set(None);
                    open_scanned(contents, Source::Camera);
                }
            });
            // A scanned invoice or token opens a sheet: scan again once it is closed.
            use_side_effect(move || {
                if sheet.read().is_none() && redeem.read().is_none() && request.read().is_none() {
                    crate::scanner::resume();
                }
            });
            // A terminal's tag, tapped. While a sheet is open, a tap is for it (the terminal
            // tapped again to take its token), not something new to open.
            let mut tapped = crate::nfc::use_nfc();
            let mut open = open.clone();
            use_side_effect(move || {
                let read = tapped.read().clone();
                if let Some(text) = read {
                    tapped.set(None);
                    let idle = sheet.peek().is_none()
                        && redeem.peek().is_none()
                        && request.peek().is_none();
                    if idle {
                        open(text, Source::Tap);
                    }
                }
            });
        }

        let contacts = use_future({
            let engine = engine.clone();
            move || {
                let _ = refresh();
                let engine = engine.clone();
                async move { engine.contacts() }
            }
        });
        // Those kept first, each the last opened first.
        let mut known = match &*contacts.state().read() {
            FutureState::Fulfilled(Ok(all)) => all.clone(),
            _ => Vec::new(),
        };
        known.sort_by_key(|c| !c.saved);

        let mut open_contact = move |contact: &Contact| match CopUri::parse(&contact.uri.0) {
            Ok(uri) => {
                pending_flow.set(Some(FlowRequest { uri, session: None }));
                input.set(String::new());
                let _ = RouterContext::get().push(Route::Order);
            }
            Err(e) => message.set(Some(Err(e.to_string()))),
        };
        let press_contact = move |contact: &Contact| {
            let contact = contact.clone();
            move |_| open_contact(&contact)
        };

        let query = input.read().trim().to_owned();
        let found: Vec<Contact> = if query.is_empty() {
            Vec::new()
        } else {
            known
                .iter()
                .filter(|c| c.matches(&query))
                .take(FOUND)
                .cloned()
                .collect()
        };
        let address = looks_like_address(&query);

        let submit = {
            let mut open = open.clone();
            let found = found.clone();
            move |text: String| match &found[..] {
                // A name that finds one contact opens it, anything else is opened as it is.
                [only] if !looks_like_address(text.trim()) => open_contact(only),
                _ => open(text, Source::Typed),
            }
        };

        let colors = palette();
        let paste = rect()
            .padding(6.)
            .corner_radius(99.)
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                spawn(async move {
                    if let Ok(text) = Clipboard::get_text().await {
                        input.set(text.trim().to_owned());
                    }
                });
            })
            .child(icon(lucide::clipboard_paste(), 18., colors.text_secondary));
        let field = Input::new(input)
            .width(Size::fill())
            .leading(icon(lucide::search(), 18., colors.text_secondary))
            .trailing(paste)
            .placeholder("Paste token, address, or search contacts")
            .on_submit(submit);

        // What the field finds: the contacts, and the text itself to open.
        let results = (!query.is_empty()).then(|| {
            let mut rows: Vec<Rect> = found
                .iter()
                .map(|contact| contact_row(contact).on_press(press_contact(contact)))
                .collect();
            if address || found.is_empty() {
                let mut open = open.clone();
                let text = query.clone();
                rows.push(
                    list_row(
                        icon_badge(lucide::arrow_up_right(), 38., ACCENT, ACCENT.with_a(36)),
                        if busy() { "Opening…" } else { "Open" },
                        Some(query.clone()),
                    )
                    .on_press(move |_| open(text.clone(), Source::Typed)),
                );
            }
            card(rows)
        });

        let strip = query.is_empty().then(|| {
            let chips = known
                .iter()
                .take(STRIP)
                .map(|contact| {
                    contact_chip(
                        avatar(contact.shown_icon().as_deref(), &contact.shown_name(), 52.),
                        contact.shown_name(),
                    )
                    .key(contact.uri.0.clone())
                    .on_press(press_contact(contact))
                    .into_element()
                })
                .chain([contact_chip(
                    icon_badge(
                        lucide::user_plus(),
                        52.,
                        colors.text_secondary,
                        colors.surface_secondary,
                    )
                    .into_element(),
                    "Add".into(),
                )
                .key("add")
                .on_press(move |_| {
                    adding_contact.set(true);
                    let _ = RouterContext::get().push(Route::Contacts);
                })
                .into_element()]);
            rect()
                .width(Size::fill())
                .spacing(10.)
                .child(
                    rect()
                        .horizontal()
                        .width(Size::fill())
                        .content(Content::flex())
                        .cross_align(Alignment::center())
                        .child(heading("Contacts").width(Size::flex(1.)))
                        .child(
                            rect()
                                .horizontal()
                                .padding((4., 6.))
                                .spacing(2.)
                                .cross_align(Alignment::center())
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    adding_contact.set(false);
                                    let _ = RouterContext::get().push(Route::Contacts);
                                })
                                .child(label().font_size(14.).color(ACCENT).text("All"))
                                .child(icon(lucide::chevron_right(), 16., ACCENT)),
                        ),
                )
                .child(
                    ScrollView::new()
                        .horizontal()
                        .width(Size::fill())
                        .height(Size::px(CHIP_HEIGHT))
                        .spacing(8.)
                        .show_scrollbar(false)
                        .children(chips),
                )
        });

        let outcome: Option<Rect> = message.read().clone().map(|m| match m {
            Ok(text) => notice(text, POSITIVE),
            Err(e) => notice(e, NEGATIVE),
        });

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(page_header("Pay & Request", false))
            .child(
                rect()
                    .width(Size::fill())
                    .padding((4., 16., 24., 16.))
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::fill())
                            .max_width(Size::px(520.))
                            .spacing(16.)
                            .cross_align(Alignment::center())
                            .child(Viewfinder { size: VIEWFINDER })
                            .child(field)
                            .maybe_child(outcome)
                            .maybe_child(results)
                            .maybe_child(strip)
                            .child(
                                list_row(
                                    icon_badge(
                                        lucide::arrow_down_left(),
                                        38.,
                                        ACCENT,
                                        ACCENT.with_a(36),
                                    ),
                                    "Request payment",
                                    None,
                                )
                                .corner_radius(16.)
                                .background(colors.surface_secondary)
                                .on_press(|_| {
                                    let _ = RouterContext::get().push(Route::Receive);
                                }),
                            ),
                    ),
            )
            .maybe_child(sheet.read().clone().map(|s| match s {
                Sheet::Pay { offer } => overlay(
                    sheet_card().child(PayCard {
                        offer,
                        state: sheet,
                        peer: None,
                        cop_session: None,
                    }),
                    sheet,
                ),
                Sheet::Message(result) => {
                    overlay(message_card(sheet_card(), &result, sheet), sheet)
                }
                // Only a page offers money.
                Sheet::Receive { .. } => rect(),
            }))
            .maybe_child(request.read().clone().map(|pending| {
                overlay(
                    sheet_card().child(RequestCard {
                        pending,
                        state: request,
                    }),
                    request,
                )
            }))
            .maybe_child(redeem.read().clone().map(|pending| {
                overlay(
                    sheet_card().child(RedeemCard {
                        pending,
                        state: redeem,
                    }),
                    redeem,
                )
            }))
    }
}

/// How many contacts a search shows.
const FOUND: usize = 5;
/// How many contacts the strip under the scanner holds.
const STRIP: usize = 12;
const CHIP_HEIGHT: f32 = 82.;

/// Whether typed text is something to open rather than a name to find: an address, an invoice
/// or a token.
fn looks_like_address(text: &str) -> bool {
    text.contains([':', '.', '/', '{']) || (text.len() > 40 && !text.contains(' '))
}

/// A row to press: a picture, a title, and a line under it.
fn list_row(picture: impl Into<Element>, title: impl Into<String>, line: Option<String>) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((12., 14.))
        .spacing(12.)
        .cross_align(Alignment::center())
        .cursor(CursorIcon::Pointer)
        .child(picture)
        .child(
            rect()
                .width(Size::flex(1.))
                .spacing(2.)
                .child(
                    label()
                        .font_size(16.)
                        .font_weight(FontWeight::BOLD)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(title.into()),
                )
                .maybe_child(line.map(|line| {
                    label()
                        .font_size(13.)
                        .color(colors.text_secondary)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(line)
                })),
        )
}

/// A contact found by a search.
fn contact_row(contact: &Contact) -> Rect {
    let name = contact.shown_name();
    list_row(
        avatar(contact.shown_icon().as_deref(), &name, 38.),
        name,
        contact
            .shown_description()
            .or_else(|| (!contact.saved).then(|| "Suggested".into())),
    )
    .key(contact.uri.0.clone())
}

/// A picture with a name under it, in the strip of contacts.
fn contact_chip(picture: Element, name: String) -> Rect {
    rect()
        .width(Size::px(68.))
        .spacing(6.)
        .cross_align(Alignment::center())
        .cursor(CursorIcon::Pointer)
        .child(picture)
        .child(
            label()
                .width(Size::fill())
                .font_size(12.)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .text_align(TextAlign::Center)
                .text(name),
        )
}

/// Starts the scanner again when a scanned code did not open anything.
fn rescan(from_scan: bool) {
    if from_scan {
        #[cfg(target_os = "android")]
        crate::scanner::resume();
    }
}
