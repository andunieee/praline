use std::{collections::HashSet, rc::Rc, time::Duration};

use freya::{
    clipboard::Clipboard, elements::image::ImageHandle, engine::prelude::AlphaType, icons::lucide,
    prelude::*, router::RouterContext,
};
use qrcode::{QrCode, render::svg};

use crate::{
    animated,
    app::Route,
    back::OnBack,
    engine::{Currency, Engine, TxKind, TxStatus, TxView, token_proofs},
    fmt,
    keypad::{self, Key, Unit},
    state::{Refresh, SelectedTx},
};

pub const ACCENT: Color = Color::from_rgb(201, 138, 84);
pub const POSITIVE: Color = Color::from_rgb(76, 200, 120);
pub const NEGATIVE: Color = Color::from_rgb(235, 95, 95);
/// Money that left: told apart from [`NEGATIVE`], which is for what failed.
pub const OUTGOING: Color = Color::from_rgb(120, 160, 230);

/// The theme colors this wallet draws with.
#[derive(Clone, Copy)]
pub struct Palette {
    pub border: Color,
    pub surface_primary: Color,
    pub surface_secondary: Color,
    pub surface_tertiary: Color,
    pub text_inverse: Color,
    pub text_placeholder: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
}

pub fn palette() -> Palette {
    let theme = get_theme_or_default();
    let theme = theme.read();
    Palette {
        border: theme.color(ColorRole::Border),
        surface_primary: theme.color(ColorRole::SurfacePrimary),
        surface_secondary: theme.color(ColorRole::SurfaceSecondary),
        surface_tertiary: theme.color(ColorRole::SurfaceTertiary),
        text_inverse: theme.color(ColorRole::TextInverse),
        text_placeholder: theme.color(ColorRole::TextPlaceholder),
        text_primary: theme.color(ColorRole::TextPrimary),
        text_secondary: theme.color(ColorRole::TextSecondary),
    }
}

pub fn use_engine() -> Engine {
    use_consume::<Engine>()
}

pub fn use_refresh() -> State<u64> {
    use_consume::<Refresh>().0
}

/// Tell every screen the wallet's data changed.
pub fn bump(mut refresh: State<u64>) {
    let next = refresh() + 1;
    refresh.set(next);
}

/// What `load` gives, loaded on opening and whenever the wallet changes, and again every 10
/// seconds while `live` says it may still change, for as long as the screen is open. What was
/// loaded last stays shown meanwhile.
pub fn use_live<T: 'static, F: Future<Output = Result<T, String>> + 'static>(
    mut load: impl FnMut() -> F + 'static,
    live: fn(&T) -> bool,
) -> State<Option<Result<T, String>>> {
    let refresh = use_refresh();
    let mut tick = use_state(|| 0u64);
    let mut shown = use_state(|| None);
    use_future(move || {
        let _ = (refresh(), tick());
        let loading = load();
        async move {
            let loaded = loading.await;
            let again = loaded.as_ref().is_ok_and(live);
            shown.set(Some(loaded));
            if again {
                async_io::Timer::after(std::time::Duration::from_secs(10)).await;
                let next = tick() + 1;
                tick.set(next);
            }
        }
    });
    shown
}

pub fn icon(bytes: Bytes, size: f32, color: Color) -> SvgViewer {
    SvgViewer::new(bytes)
        .stroke(color)
        .width(Size::px(size))
        .height(Size::px(size))
}

/// Round icon badge used for list rows and actions.
pub fn icon_badge(bytes: Bytes, size: f32, color: Color, background: Color) -> Rect {
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(size / 2.)
        .background(background)
        .center()
        .child(icon(bytes, size * 0.5, color))
}

/// Screen title row, with an optional back button.
pub fn page_header(title: impl Into<String>, back: bool) -> Rect {
    let colors = palette();
    rect()
        .horizontal()
        .width(Size::fill())
        .content(Content::flex())
        .padding((14., 16., 10., 16.))
        .spacing(8.)
        .cross_align(Alignment::center())
        .maybe(back, |el| {
            el.child(
                rect()
                    .padding(6.)
                    .corner_radius(99.)
                    .background(colors.surface_secondary)
                    .cursor(CursorIcon::Pointer)
                    .on_press(|_| RouterContext::get().go_back())
                    .child(icon(lucide::chevron_left(), 22., colors.text_primary)),
            )
        })
        .child(
            label()
                .font_size(24.)
                .font_weight(FontWeight::BOLD)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .text(title.into()),
        )
}

/// The title of a list on a screen.
pub fn heading(text: &'static str) -> Label {
    label()
        .font_size(18.)
        .font_weight(FontWeight::BOLD)
        .margin((0., 4.))
        .text(text)
}

/// A rounded surface with `rows` under each other, divided.
pub fn card(rows: Vec<Rect>) -> Rect {
    rect()
        .width(Size::fill())
        .padding((4., 14.))
        .corner_radius(16.)
        .background(palette().surface_secondary)
        .children(rows.into_iter().enumerate().map(|(i, row)| {
            rect()
                .width(Size::fill())
                .maybe(i > 0, |el| el.child(divider()))
                .child(row)
                .into_element()
        }))
}

/// A titled group of content on a rounded surface.
pub fn section(title: &'static str, content: impl Into<Element>) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .spacing(8.)
        .child(
            label()
                .font_size(13.)
                .font_weight(FontWeight::BOLD)
                .color(colors.text_secondary)
                .text(title.to_uppercase())
                .margin((0., 4.)),
        )
        .child(
            rect()
                .width(Size::fill())
                .background(colors.surface_secondary)
                .corner_radius(16.)
                .padding((4., 14.))
                .child(content),
        )
}

pub fn kv_row(key: impl Into<String>, value: impl Into<String>) -> Rect {
    let colors = palette();
    let value = value.into();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(12.)
        .cross_align(Alignment::center())
        .child(label().color(colors.text_secondary).text(key.into()))
        .child(
            SelectableText::new()
                .width(Size::flex(1.))
                .text_align(TextAlign::End)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .span(value),
        )
}

/// A long value under its name, wrapping rather than cut: hashes, secrets, invoices.
pub fn field(key: impl Into<String>, value: impl Into<String>) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .padding((10., 0.))
        .spacing(4.)
        .child(label().color(colors.text_secondary).text(key.into()))
        .child(
            SelectableText::new()
                .width(Size::fill())
                .font_size(13.)
                .span(value.into()),
        )
}

pub fn divider() -> Rect {
    rect()
        .width(Size::fill())
        .height(Size::px(1.))
        .background(palette().border)
}

pub fn pill(text: impl Into<String>, color: Color) -> Rect {
    rect()
        .padding((3., 8.))
        .corner_radius(99.)
        .background(color.with_a(40))
        .child(
            label()
                .font_size(11.)
                .font_weight(FontWeight::BOLD)
                .color(color)
                .text(text.into()),
        )
}

pub fn loading() -> Rect {
    rect()
        .width(Size::fill())
        .padding(32.)
        .center()
        .child(label().color(palette().text_secondary).text("Loading…"))
}

/// A tinted message. Its text can be selected, and errors ([`NEGATIVE`]) get a button to copy
/// them.
pub fn notice(text: impl Into<String>, color: Color) -> Rect {
    let text = text.into();
    rect()
        .horizontal()
        .width(Size::fill())
        .padding(12.)
        .corner_radius(12.)
        .background(color.with_a(36))
        .cross_align(Alignment::center())
        .child(
            SelectableText::new()
                .width(Size::flex(1.))
                .font_size(14.)
                .color(color)
                .span(text.clone()),
        )
        .maybe_child((color == NEGATIVE).then(|| CopyButton { text }))
}

/// A small button that copies `text` and briefly shows a check mark.
#[derive(PartialEq)]
pub struct CopyButton {
    pub text: String,
}

impl Component for CopyButton {
    fn render(&self) -> impl IntoElement {
        let mut copied = use_state(|| false);
        let text = self.text.clone();
        rect()
            .padding(8.)
            .corner_radius(99.)
            .background(palette().surface_primary)
            .cursor(CursorIcon::Pointer)
            .on_press(move |_| {
                Clipboard::set_text_deferred(text.clone());
                copied.set(true);
            })
            .child(icon(
                if copied() {
                    lucide::check()
                } else {
                    lucide::copy()
                },
                16.,
                ACCENT,
            ))
    }
}

/// A wide outlined button that copies `text` and then says so.
#[derive(PartialEq)]
pub struct CopyWideButton {
    pub label: &'static str,
    pub text: String,
}

impl Component for CopyWideButton {
    fn render(&self) -> impl IntoElement {
        let mut copied = use_state(|| false);
        let text = self.text.clone();
        wide_button(if copied() { "Copied" } else { self.label })
            .outline()
            .on_press(move |_| {
                Clipboard::set_text_deferred(text.clone());
                copied.set(true);
            })
    }
}

pub fn empty_state(text: &'static str) -> Rect {
    rect()
        .width(Size::fill())
        .padding((28., 12.))
        .center()
        .child(label().color(palette().text_secondary).text(text))
}

pub fn qr_svg(data: &str) -> Option<Bytes> {
    // Bech32 reads the same in capitals, which QR codes hold more compactly; anything else, like
    // a cashu token or a Cassis invoice, is case-sensitive.
    let lower = data.to_ascii_lowercase();
    let bech32 = [
        "lightning:",
        "lnbc",
        "lntb",
        "lnbcrt",
        "bitcoin:",
        "bc1",
        "tb1",
        "bcrt1",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    let data = if bech32 {
        data.to_uppercase()
    } else {
        data.to_owned()
    };
    let code = QrCode::new(data.as_bytes()).ok()?;
    let image = code
        .render::<svg::Color>()
        .quiet_zone(true)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Some(Bytes::from(image))
}

/// How long each frame of an animated code is shown, as the reference wallets show it.
const FRAME_TIME: Duration = Duration::from_millis(150);

/// The frames of an animated code, compared by identity.
#[derive(Clone)]
struct Frames(Rc<Vec<ImageHandle>>);

impl PartialEq for Frames {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// A cashu token as an animated code (NUT-16), if it holds more than 2 proofs or is too long for
/// one code. Anything else is shown as one code.
fn animated_token(data: &str) -> Option<Frames> {
    let proofs = token_proofs(data)?;
    if proofs <= 2 && QrCode::new(data.as_bytes()).is_ok() {
        return None;
    }
    let frames: Vec<_> = animated::parts(data)
        .iter()
        .filter_map(|part| qr_image(part))
        .collect();
    (!frames.is_empty()).then(|| Frames(Rc::new(frames)))
}

/// `data` as a QR code, a pixel a module with its quiet zone around, to be scaled up sharply.
fn qr_image(data: &str) -> Option<ImageHandle> {
    const QUIET: usize = 4;
    let code = QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let side = width + 2 * QUIET;
    let mut rgba = vec![255; side * side * 4];
    for (i, module) in code.to_colors().into_iter().enumerate() {
        if module == qrcode::Color::Dark {
            let at = ((i / width + QUIET) * side + i % width + QUIET) * 4;
            rgba[at..at + 3].fill(0);
        }
    }
    let side = side as u32;
    ImageHandle::from_rgba(side, side, Bytes::from(rgba), AlphaType::Opaque)
}

/// A QR code of `data`, and a row that copies it. A token too large for one code is shown as an
/// animated one.
#[derive(PartialEq)]
pub struct QrCard {
    pub data: String,
}

impl Component for QrCard {
    fn render(&self) -> impl IntoElement {
        let mut copied = use_state(|| false);
        let colors = palette();
        let data = self.data.clone();
        let animated = use_memo({
            let data = self.data.clone();
            move || animated_token(&data)
        });
        let qr = use_memo({
            let data = self.data.clone();
            move || animated.read().is_none().then(|| qr_svg(&data)).flatten()
        });
        let mut frame = use_state(|| 0usize);
        use_future(move || {
            let count = animated.read().as_ref().map_or(0, |frames| frames.0.len());
            async move {
                if count == 0 {
                    return;
                }
                loop {
                    async_io::Timer::after(FRAME_TIME).await;
                    let next = (*frame.peek() + 1) % count;
                    frame.set(next);
                }
            }
        });
        let shown = animated
            .read()
            .as_ref()
            .and_then(|frames| frames.0.get(frame() % frames.0.len()).cloned())
            .map(|handle| {
                image(handle)
                    .width(Size::px(260.))
                    .height(Size::px(260.))
                    .sampling_mode(SamplingMode::Nearest)
                    .into_element()
            });

        rect()
            .width(Size::fill())
            .spacing(14.)
            .cross_align(Alignment::center())
            .child(
                rect()
                    .padding(14.)
                    .corner_radius(24.)
                    .background(Color::WHITE)
                    .maybe_child(shown)
                    .map(qr.read().clone(), |el, bytes| {
                        el.child(
                            SvgViewer::new((self.data.clone(), bytes))
                                .width(Size::px(260.))
                                .height(Size::px(260.)),
                        )
                    }),
            )
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .spacing(10.)
                    .padding((12., 14.))
                    .corner_radius(14.)
                    .background(colors.surface_secondary)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        Clipboard::set_text_deferred(data.clone());
                        copied.set(true);
                    })
                    // Whole, so it can be checked against what the payer sees: it wraps anywhere,
                    // having no spaces to wrap at.
                    .child(
                        label()
                            .width(Size::flex(1.))
                            .font_size(13.)
                            .text(self.data.clone()),
                    )
                    .child(icon(
                        if copied() {
                            lucide::check()
                        } else {
                            lucide::copy()
                        },
                        18.,
                        if copied() { POSITIVE } else { ACCENT },
                    )),
            )
    }
}

/// A button that shows a pointer cursor on hover.
pub fn button() -> Button {
    Button::new().cursor(CursorIcon::Pointer)
}

/// A wide button.
pub fn wide_button(text: impl Into<String>) -> Button {
    button().expanded().width(Size::fill()).child(text.into())
}

/// Actions laid out two to a line: a pair shares the line, and a third goes below them.
pub fn action_rows(actions: Vec<Element>) -> Rect {
    rect()
        .width(Size::fill())
        .spacing(8.)
        .children(actions.chunks(2).map(|row| {
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .spacing(8.)
                .children(
                    row.iter()
                        .cloned()
                        .map(|action| rect().width(Size::flex(1.)).child(action).into_element()),
                )
        }))
}

/// The amount in sats, typed on a keypad: the soft keyboard of Android is too limited to type
/// into fields there. What the keys do is [`keypad::press`], which the payment portal's page uses
/// too.
#[derive(PartialEq)]
pub struct AmountKeypad {
    pub amount: State<u64>,
    pub presets: &'static [u64],
    /// Whether nothing typed means the payer chooses the amount: the display says so instead of
    /// showing `0`, and offers to clear what was typed.
    pub variable: bool,
    /// When given, the amount can be typed in fiat instead.
    pub fiat: Option<FiatAmount>,
}

/// An amount of fiat typed on the [`AmountKeypad`] instead of sats.
#[derive(Clone, Copy, PartialEq)]
pub struct FiatAmount {
    pub currency: Currency,
    /// What was typed, see [`keypad::press`].
    pub text: State<String>,
    /// Whether the keypad types in fiat.
    pub on: State<bool>,
}

impl Component for AmountKeypad {
    fn render(&self) -> impl IntoElement {
        let mut amount = self.amount;
        let colors = palette();
        let value = amount();
        let in_fiat = self.fiat.filter(|fiat| (fiat.on)());
        let unit = in_fiat.map_or(Unit::Sats, |fiat| Unit::Fiat(fiat.currency));
        let text = match in_fiat {
            Some(fiat) => fiat.text.read().clone(),
            None if value == 0 => String::new(),
            None => value.to_string(),
        };
        let choosing = self.variable && text.is_empty();
        let fiat = self.fiat;
        let press_key = move |key: Key| match fiat.filter(|fiat| (fiat.on)()) {
            Some(mut fiat) => {
                let current = fiat.text.read().clone();
                if let Some(next) = keypad::press(&current, key, Unit::Fiat(fiat.currency)) {
                    fiat.text.set(next);
                }
            }
            None => {
                let current = match amount() {
                    0 => String::new(),
                    sats => sats.to_string(),
                };
                if let Some(next) = keypad::press(&current, key, Unit::Sats) {
                    amount.set_if_modified(keypad::sats(&next));
                }
            }
        };
        let link = |text: String| {
            rect()
                .padding((4., 8.))
                .cursor(CursorIcon::Pointer)
                .child(label().font_size(13.).color(ACCENT).text(text))
        };

        rect()
            .width(Size::fill())
            .spacing(16.)
            .child(
                rect()
                    .width(Size::fill())
                    .padding((8., 0.))
                    .center()
                    .spacing(10.)
                    .child(
                        label()
                            .font_size(44.)
                            .font_weight(FontWeight::BOLD)
                            .color(if text.is_empty() && !choosing {
                                colors.text_placeholder
                            } else {
                                colors.text_primary
                            })
                            .text(if choosing {
                                "Any amount".to_owned()
                            } else {
                                keypad::shown(&text, unit)
                            }),
                    )
                    .child(
                        rect()
                            .horizontal()
                            .spacing(8.)
                            .maybe_child(fiat.map(|fiat| {
                                let mut on = fiat.on;
                                link(match in_fiat {
                                    Some(_) => "sats".to_owned(),
                                    None => fiat.currency.to_string(),
                                })
                                .on_press(move |_| on.toggle())
                            }))
                            .maybe_child((self.variable && !choosing).then(|| {
                                link("Any amount".to_owned()).on_press(move |_| {
                                    amount.set(0);
                                    if let Some(mut fiat) = fiat {
                                        fiat.text.set(String::new());
                                    }
                                })
                            })),
                    )
                    .maybe_child((!self.presets.is_empty() && in_fiat.is_none()).then(|| {
                        rect()
                            .horizontal()
                            .content(Content::wrap_spacing(8.))
                            .spacing(8.)
                            .children(self.presets.iter().map(|&preset| {
                                Chip::new()
                                    .cursor(CursorIcon::Pointer)
                                    .selected(value == preset)
                                    .on_press(move |_| amount.set(preset))
                                    .child(fmt::group_thousands(preset))
                            }))
                    })),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(8.)
                    .children(keypad::rows(unit).map(|row| {
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::flex())
                            .spacing(8.)
                            .children(row.map(|key| keypad_button(key, press_key)))
                    })),
            )
    }
}

fn keypad_button(key: Key, mut on_press: impl FnMut(Key) + 'static) -> Rect {
    let colors = palette();
    rect()
        .width(Size::flex(1.))
        .height(Size::px(52.))
        .center()
        .corner_radius(14.)
        .background(colors.surface_secondary)
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| on_press(key))
        .child(match key {
            Key::Backspace => icon(lucide::delete(), 24., colors.text_primary).into_element(),
            key => label()
                .font_size(22.)
                .font_weight(FontWeight::BOLD)
                .text(key.label())
                .into_element(),
        })
}

/// One transaction in a list.
#[derive(PartialEq)]
pub struct TxRow {
    pub tx: TxView,
    pub show_mint: bool,
}

impl Component for TxRow {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let tx = &self.tx;
        let (glyph, tint) = match tx.kind {
            TxKind::Deposit => (lucide::zap(), POSITIVE),
            TxKind::Withdraw => (lucide::zap(), OUTGOING),
            TxKind::TokenSent => (lucide::arrow_up_right(), OUTGOING),
            TxKind::TokenReceived => (lucide::arrow_down_left(), POSITIVE),
            TxKind::CassisSent => (lucide::arrow_up_right(), OUTGOING),
            TxKind::CassisReceived => (lucide::arrow_down_left(), POSITIVE),
        };
        // What failed moved nothing: it shows in its own color, whichever way it went.
        let (glyph, tint) = match tx.status {
            TxStatus::Failed => (lucide::circle_x(), NEGATIVE),
            _ => (glyph, tint),
        };
        let amount_color = match tx.status {
            TxStatus::Failed | TxStatus::LikelyFailed => colors.text_secondary,
            _ if tx.kind.incoming() => POSITIVE,
            _ => colors.text_primary,
        };
        // An address nothing was sent to yet has no amount.
        let amount = match (tx.amount_sat, tx.status) {
            (0, TxStatus::Pending) => String::new(),
            _ => fmt::signed_sats(tx.amount_sat, tx.kind.incoming()),
        };
        let status = tx_status_pill(tx.status);
        // Who it was with, under the title unless the title already says it.
        let peer = tx.peer.clone().filter(|p| p != tx.title());
        let mut details: Vec<String> = peer.into_iter().collect();
        details.extend(tx.note.as_ref().map(|note| format!("“{note}”")));
        details.push(fmt::relative(tx.at));
        let mint = self
            .show_mint
            .then(|| pill(tx.mint_name.clone(), colors.text_secondary));
        // Someone's: their picture, unless it failed and the failure is what to see.
        let badge = match (&tx.peer, tx.status) {
            (Some(peer), status) if status != TxStatus::Failed => {
                avatar(tx.icon.as_deref(), peer, 40.)
            }
            _ => icon_badge(glyph, 40., tint, tint.with_a(36)).into_element(),
        };
        let selected = use_consume::<SelectedTx>().0;
        let id = tx.id.clone();

        rect()
            .horizontal()
            .width(Size::fill())
            .content(Content::flex())
            .padding((10., 0.))
            .spacing(12.)
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .on_press({
                let mut selected = selected;
                move |_| {
                    selected.set(Some(id.clone()));
                    let _ = RouterContext::get().push(Route::Transaction);
                }
            })
            .child(badge)
            .child(
                rect()
                    .width(Size::flex(1.))
                    .spacing(3.)
                    .child(
                        // Wraps, so on narrow screens the pill goes under the kind instead of
                        // crowding the amount.
                        rect()
                            .horizontal()
                            .width(Size::fill())
                            .content(Content::wrap_spacing(4.))
                            .spacing(6.)
                            .child(
                                // Padded like the pill, so the two line up without alignment,
                                // which wrapping content does not do.
                                rect().padding((3., 0.)).child(
                                    label()
                                        .font_size(12.)
                                        .font_weight(FontWeight::BOLD)
                                        .color(tint)
                                        .text(tx.kind.label()),
                                ),
                            )
                            .maybe_child(status)
                            .maybe_child(mint),
                    )
                    .child(
                        label()
                            .font_size(15.)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(tx.title().to_owned()),
                    )
                    .child(
                        label()
                            .font_size(12.)
                            .color(colors.text_secondary)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .text(details.join(" · ")),
                    ),
            )
            .child(
                label()
                    .font_size(16.)
                    .font_weight(FontWeight::BOLD)
                    .color(amount_color)
                    .text(amount),
            )
    }
}

/// What a transaction that is not done shows next to its kind.
pub fn tx_status_pill(status: TxStatus) -> Option<Rect> {
    match status {
        TxStatus::Pending | TxStatus::LikelyFailed => Some(pill(status.label(), ACCENT)),
        TxStatus::Failed => Some(pill(status.label(), NEGATIVE)),
        TxStatus::Done => None,
    }
}

/// Rows for a list of transactions, with dividers between them.
pub fn tx_list(txs: &[TxView], show_mint: bool) -> Rect {
    rect()
        .width(Size::fill())
        .children(txs.iter().enumerate().map(|(i, tx)| {
            rect()
                .key(tx.id.clone())
                .width(Size::fill())
                .maybe(i > 0, |el| el.child(divider()))
                .child(TxRow {
                    tx: tx.clone(),
                    show_mint,
                })
                .into_element()
        }))
}

/// A dimmed overlay over the window with `content` centered on it: the wallet's own screens that
/// a page cannot imitate (payments). A tap on the dim part closes it, by emptying `state`.
pub fn overlay<T: 'static>(content: impl Into<Element>, mut state: State<Option<T>>) -> Rect {
    rect()
        .layer(Layer::Overlay)
        .position(Position::new_global().top(0.).left(0.))
        .width(Size::window_percent(100.))
        .height(Size::window_percent(100.))
        .center()
        .padding(16.)
        .background(Color::BLACK.with_a(170))
        .on_press(move |_| state.set(None))
        .child(OnBack::new(move || {
            let mut state = state;
            state.set(None)
        }))
        .child(
            // Taps on the content stay on it.
            rect()
                .on_press(|e: Event<PressEventData>| e.stop_propagation())
                .child(content),
        )
}

/// A round picture of someone: the image at `icon` (a `data:` URI or a web address), else the
/// first letter of `name`, which also stands in when the image cannot be shown.
pub fn avatar(icon: Option<&str>, name: &str, size: f32) -> Element {
    let first = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect());
    let letter = rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(size / 2.)
        .background(ACCENT.with_a(36))
        .center()
        .child(
            label()
                .font_size(size * 0.45)
                .font_weight(FontWeight::BOLD)
                .color(ACCENT)
                .text(first),
        )
        .into_element();
    match icon.and_then(|src| picture(src, size, letter.clone())) {
        Some(picture) => rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .corner_radius(size / 2.)
            .overflow(Overflow::Clip)
            .child(picture)
            .into_element(),
        None => letter,
    }
}

/// The image at `src`, `fallback` in its place if it does not load.
fn picture(src: &str, size: f32, fallback: Element) -> Option<Element> {
    use base64::Engine as _;

    let on_error = move |_| fallback.clone();
    if let Some(rest) = src.strip_prefix("data:") {
        let (meta, data) = rest.split_once(',')?;
        let meta = meta.to_ascii_lowercase();
        let bytes = Bytes::from(if meta.ends_with(";base64") {
            base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .ok()?
        } else {
            percent_decode(data)
        });
        if meta.starts_with("image/svg+xml") {
            return Some(
                SvgViewer::new(bytes)
                    .width(Size::px(size))
                    .height(Size::px(size))
                    .error_renderer(on_error)
                    .into_element(),
            );
        }
        return Some(
            ImageViewer::new((src.to_owned(), bytes))
                .width(Size::px(size))
                .height(Size::px(size))
                .error_renderer(on_error)
                .into_element(),
        );
    }
    let url = Url::parse(src)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))?;
    Some(
        ImageViewer::new(url)
            .width(Size::px(size))
            .height(Size::px(size))
            .error_renderer(on_error)
            .into_element(),
    )
}

/// The bytes of a `data:` URI that is not base64: `%XX` escapes decoded.
fn percent_decode(data: &str) -> Vec<u8> {
    let bytes = data.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| data.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

/// The mints, as `(url, title)`, to receive at, each pressed to take it in or out. `excluded`
/// holds the URLs left out, so every mint is in until it is pressed.
pub fn mint_toggles(mints: &[(String, String)], excluded: State<HashSet<String>>) -> Rect {
    let colors = palette();
    rect()
        .width(Size::fill())
        .spacing(6.)
        .child(
            label()
                .font_size(13.)
                .color(colors.text_secondary)
                .text("Receive at"),
        )
        .children(mints.iter().map(|(url, title)| {
            let chosen = !excluded.read().contains(url);
            let url = url.clone();
            let mut excluded = excluded;
            rect()
                .key(url.clone())
                .horizontal()
                .width(Size::fill())
                .padding((10., 12.))
                .spacing(10.)
                .cross_align(Alignment::center())
                .corner_radius(12.)
                .background(if chosen {
                    ACCENT.with_a(40)
                } else {
                    colors.surface_tertiary
                })
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    let mut excluded = excluded.write();
                    if !excluded.remove(&url) {
                        excluded.insert(url.clone());
                    }
                })
                .child(icon(
                    if chosen {
                        lucide::square_check()
                    } else {
                        lucide::square()
                    },
                    18.,
                    if chosen {
                        ACCENT
                    } else {
                        colors.text_secondary
                    },
                ))
                .child(
                    label()
                        .width(Size::flex(1.))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .text(title.clone()),
                )
                .into_element()
        }))
}
