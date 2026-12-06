use freya::{icons::lucide, prelude::*, router::*};

use crate::{
    back::{BackLayers, is_back, leave},
    engine::{ClaimedToken, Engine, wallet_exists},
    fmt,
    screens::*,
    state::{AddingContact, PendingFlow, PendingInvoice, Refresh, SelectedMint, SelectedTx},
    ui::{ACCENT, NEGATIVE, POSITIVE, bump, icon, icon_badge, notice, palette, use_engine},
};

/// Extra breathing room under the nav tabs. On Android the system bar insets are
/// applied as padding on the root element, so no extra space is needed.
const BOTTOM_INSET: f32 = if cfg!(target_os = "android") { 0. } else { 6. };

/// The window width from which the tabs become a sidebar.
const SIDEBAR_FROM: f32 = 720.;
const SIDEBAR_WIDTH: f32 = 200.;

/// How long a toast stays up.
const TOAST_DURATION: std::time::Duration = std::time::Duration::from_secs(6);
/// How far a toast is swiped, sideways or up, to put it away.
const TOAST_SWIPE: f64 = 80.;
/// How far a press moves before it is a swipe rather than a tap.
const TOAST_SLOP: f64 = 6.;

/// Text on the accent: white or the light background on it are too faint to read.
const ON_ACCENT: Color = Color::from_rgb(33, 22, 16);

pub fn wallet_theme(dark: bool) -> Theme {
    let mut theme = if dark { dark_theme() } else { light_theme() };
    theme.name = if dark { "dark" } else { "light" };
    // Three steps of surface: cards stand out from the background, what can be pressed is raised
    // above them (`surface_primary`) and what can be typed into is sunk below them
    // (`surface_tertiary`), so a field never looks like a button.
    let colors: [(ColorRole, Color); 13] = if dark {
        [
            (ColorRole::Primary, ACCENT),
            (ColorRole::Secondary, Color::from_rgb(110, 70, 48)),
            (ColorRole::Tertiary, Color::from_rgb(160, 104, 64)),
            (ColorRole::Background, Color::from_rgb(19, 14, 12)),
            (ColorRole::SurfacePrimary, Color::from_rgb(66, 51, 44)),
            (ColorRole::SurfaceSecondary, Color::from_rgb(39, 30, 26)),
            (ColorRole::SurfaceTertiary, Color::from_rgb(26, 19, 16)),
            (ColorRole::Border, Color::from_rgb(78, 61, 53)),
            (ColorRole::BorderFocus, ACCENT),
            (ColorRole::TextSecondary, Color::from_rgb(192, 174, 163)),
            (ColorRole::TextPlaceholder, Color::from_rgb(140, 124, 115)),
            (ColorRole::TextHighlight, ACCENT),
            (ColorRole::TextInverse, ON_ACCENT),
        ]
    } else {
        [
            (ColorRole::Primary, ACCENT),
            (ColorRole::Secondary, Color::from_rgb(110, 70, 48)),
            (ColorRole::Tertiary, Color::from_rgb(160, 104, 64)),
            (ColorRole::Background, Color::from_rgb(246, 240, 234)),
            (ColorRole::SurfacePrimary, Color::from_rgb(232, 219, 207)),
            (ColorRole::SurfaceSecondary, Color::WHITE),
            (ColorRole::SurfaceTertiary, Color::from_rgb(249, 245, 241)),
            (ColorRole::Border, Color::from_rgb(219, 204, 191)),
            (ColorRole::BorderFocus, ACCENT),
            (ColorRole::TextSecondary, Color::from_rgb(108, 86, 74)),
            (ColorRole::TextPlaceholder, Color::from_rgb(160, 143, 132)),
            (ColorRole::TextHighlight, ACCENT),
            (ColorRole::TextInverse, ON_ACCENT),
        ]
    };
    for (role, color) in colors {
        theme.set_var(role.key(), color);
    }
    let hover = Color::lerp(
        theme.color(ColorRole::SurfacePrimary),
        theme.color(ColorRole::TextPrimary),
        0.08,
    );
    for key in ["button", "outline_button"] {
        let color = if key == "button" {
            ColorRole::TextPrimary
        } else {
            ColorRole::Primary
        };
        theme.set_theme(
            key,
            ButtonColorsThemePreference {
                background: Preference::Reference(ColorRole::SurfacePrimary.key()),
                hover_background: Preference::Specific(hover),
                border_fill: Preference::Specific(Color::TRANSPARENT),
                focus_border_fill: Preference::Reference(ColorRole::BorderFocus.key()),
                color: Preference::Reference(color.key()),
            },
        );
    }
    // A dropdown is pressed to open, so it is raised like a button.
    theme.set_theme(
        "select",
        SelectThemePreference {
            font_size: Preference::Reference(TextRole::Control.key()),
            corner_radius: Preference::Reference(CornerRadiusRole::Lg.key()),
            list_corner_radius: Preference::Reference(CornerRadiusRole::Xl.key()),
            width: Preference::Specific(Size::Inner),
            margin: Preference::Specific(Gaps::new_all(0.)),
            padding: PaddingRole::COMPACT_WIDE.into(),
            options_padding: PaddingRole::COMPACT.into(),
            select_background: Preference::Reference(ColorRole::Background.key()),
            background_button: Preference::Reference(ColorRole::SurfacePrimary.key()),
            hover_background: Preference::Specific(hover),
            color: Preference::Reference(ColorRole::TextPrimary.key()),
            border_fill: Preference::Reference(ColorRole::Border.key()),
            focus_border_fill: Preference::Reference(ColorRole::BorderFocus.key()),
            arrow_fill: Preference::Reference(ColorRole::TextPrimary.key()),
        },
    );
    theme.set_theme(
        "input",
        InputColorsThemePreference {
            background: Preference::Reference(ColorRole::SurfaceTertiary.key()),
            focus_background: Preference::Reference(ColorRole::SurfaceTertiary.key()),
            color: Preference::Reference(ColorRole::TextPrimary.key()),
            placeholder_color: Preference::Reference(ColorRole::TextPlaceholder.key()),
            border_fill: Preference::Reference(ColorRole::Border.key()),
            focus_border_fill: Preference::Reference(ColorRole::BorderFocus.key()),
        },
    );
    // As tall as a wide button, so the two line up when one follows the other.
    theme.set_theme(
        "input_layout",
        InputLayoutThemePreference {
            font_size: Preference::Reference(TextRole::Control.key()),
            corner_radius: Preference::Specific(CornerRadius::new_all(8.)),
            padding: Preference::Specific(Gaps::new(10., 12., 10., 12.)),
        },
    );
    theme
}

/// Where the wallet keeps its files.
fn data_dir() -> std::path::PathBuf {
    #[cfg(target_os = "android")]
    {
        use freya::prelude::GlobalContexts;
        use winit::platform::android::activity::AndroidApp;
        if let Some(dir) = GlobalContexts::get()
            .try_get_context::<AndroidApp>()
            .and_then(|app| app.internal_data_path())
        {
            return dir;
        }
    }
    dirs_next()
}

/// The folder the wallet's files are in: the build for test money keeps its own, apart from the
/// sats.
const DATA_NAME: &str = if crate::engine::TEST_MONEY {
    "praline-test"
} else {
    "praline"
};

#[cfg(not(target_os = "android"))]
fn dirs_next() -> std::path::PathBuf {
    std::env::var_os("PRALINE_HOME")
        .map(Into::into)
        .or_else(|| {
            std::env::var_os("XDG_DATA_HOME").map(|d| std::path::PathBuf::from(d).join(DATA_NAME))
        })
        .or_else(|| {
            std::env::var_os("HOME").map(|d| {
                std::path::PathBuf::from(d)
                    .join(".local/share")
                    .join(DATA_NAME)
            })
        })
        .unwrap_or_else(|| std::path::PathBuf::from(format!("{DATA_NAME}-data")))
}

#[cfg(target_os = "android")]
fn dirs_next() -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{DATA_NAME}-data"))
}

pub fn app() -> impl IntoElement {
    use_init_theme(|| wallet_theme(true));
    let selected = use_state(|| None::<String>);
    use_provide_context(move || SelectedMint(selected));
    let selected_tx = use_state(|| None::<String>);
    use_provide_context(move || SelectedTx(selected_tx));
    let flow = use_state(|| None);
    use_provide_context(move || PendingFlow(flow));
    let invoice = use_state(|| None::<String>);
    use_provide_context(move || PendingInvoice(invoice));
    let refresh = use_state(|| 0u64);
    use_provide_context(move || Refresh(refresh));
    let adding_contact = use_state(|| false);
    use_provide_context(move || AddingContact(adding_contact));
    use_provide_context(BackLayers::default);

    // Opening the wallet takes the database and the node; it happens once, with the first frame,
    // or once it is made new or restored from its phrase.
    let dir = use_hook(data_dir);
    let engine = use_state({
        let dir = dir.clone();
        move || wallet_exists(&dir).then(|| Engine::start(&dir))
    });
    let opening = use_state(|| match &*engine.peek() {
        None => Opening::Welcome,
        Some(Ok(engine)) if engine.restore_pending() => Opening::Restoring,
        Some(_) => Opening::Open,
    });
    match (engine.read().clone(), opening()) {
        (Some(Err(error)), _) => rect()
            .expanded()
            .theme_background()
            .padding(24.)
            .center()
            .child(notice(
                format!("The wallet could not start: {error}"),
                NEGATIVE,
            ))
            .into_element(),
        (None, _) | (_, Opening::Welcome) => WelcomeScreen {
            dir,
            engine,
            opening,
        }
        .into_element(),
        (Some(Ok(engine)), Opening::ShowPhrase) => PhraseScreen { engine, opening }.into_element(),
        (Some(Ok(engine)), Opening::Restoring) => RestoreScreen { engine, opening }.into_element(),
        (Some(Ok(engine)), Opening::Open) => Wallet { engine }.into_element(),
    }
}

/// The wallet, open.
#[derive(PartialEq)]
struct Wallet {
    engine: Engine,
}

impl Component for Wallet {
    fn render(&self) -> impl IntoElement {
        let engine = self.engine.clone();
        let refresh = use_consume::<Refresh>().0;
        let changes = engine.changes();
        use_provide_context(move || engine.clone());
        // What the wallet did on its own, like taking a deposit no screen waited on, shows.
        use_hook(move || {
            spawn(async move {
                while changes.recv().await.is_ok() {
                    bump(refresh);
                }
            })
        });
        Router::<Route>::new(RouterConfig::default)
    }
}

#[derive(Routable, Clone, PartialEq)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/mints", HomeScreen)]
        Home,
        #[route("/mint", MintScreen)]
        Mint,
        #[route("/mint/deposit", DepositScreen)]
        Deposit,
        #[route("/mint/withdraw", WithdrawScreen)]
        Withdraw,
        #[route("/mint/onchain-deposit", OnchainDepositScreen)]
        OnchainDeposit,
        #[route("/mint/onchain-withdraw", OnchainWithdrawScreen)]
        OnchainWithdraw,
        #[route("/mint/send", SendTokenScreen)]
        SendToken,
        #[route("/mint/receive", ReceiveTokenScreen)]
        ReceiveToken,
        #[route("/", TransactionsScreen)]
        Transactions,
        #[route("/transaction", TransactionScreen)]
        Transaction,
        #[route("/scan", ScanScreen)]
        Scan,
        #[route("/receive", ReceiveScreen)]
        Receive,
        #[route("/order", OrderScreen)]
        Order,
        #[route("/contacts", ContactsScreen)]
        Contacts,
        #[route("/settings", SettingsScreen)]
        Settings,
}

#[derive(PartialEq)]
struct Shell;

impl Component for Shell {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let insets = crate::insets::use_insets();
        #[cfg(target_os = "android")]
        crate::android::use_text_input();
        let mut width = use_state(|| 0f32);
        let wide = width() >= SIDEBAR_FROM;
        let pan = crate::insets::use_keyboard_pan(insets);
        let layers = use_consume::<BackLayers>();

        let tabs = [
            NavTab::new(Route::Transactions, "Activity", lucide::list, wide),
            NavTab::new(Route::Scan, "Pay & Request", lucide::scan_line, wide),
            NavTab::new(Route::Home, "Mints", lucide::landmark, wide),
            NavTab::new(Route::Settings, "Settings", lucide::settings, wide),
        ];
        let edge = |side: BorderWidth| {
            Border::new()
                .fill(colors.border)
                .width(side)
                .alignment(BorderAlignment::Inner)
        };
        let nav = if wide {
            rect()
                .width(Size::px(SIDEBAR_WIDTH))
                .height(Size::fill())
                .padding((20., 12., BOTTOM_INSET, 12.))
                .spacing(4.)
                .background(colors.surface_tertiary)
                .border(edge(BorderWidth {
                    right: 1.,
                    ..Default::default()
                }))
                .child(
                    label()
                        .font_size(20.)
                        .font_weight(FontWeight::BOLD)
                        .margin((0., 12., 16., 12.))
                        .text(crate::NAME),
                )
                .children(tabs.map(|tab| tab.into_element()))
        } else {
            rect()
                .horizontal()
                .width(Size::fill())
                .content(Content::flex())
                .padding((8., 8., BOTTOM_INSET, 8.))
                .background(colors.surface_tertiary)
                .border(edge(BorderWidth {
                    top: 1.,
                    ..Default::default()
                }))
                .children(tabs.map(|tab| tab.into_element()))
        };
        // Keyed, so the screen keeps its state when the window crosses into the other layout.
        let nav = nav.key("nav");
        let outlet = rect()
            .key("outlet")
            .width(if wide { Size::flex(1.) } else { Size::fill() })
            .height(if wide { Size::fill() } else { Size::flex(1.) })
            .offset_y(-pan)
            .child(Outlet::<Route>::new())
            .child(ClaimToast);

        let root = rect()
            .native_router()
            .expanded()
            .content(Content::flex())
            .theme_background()
            .theme_color()
            .padding((insets.top, insets.right, insets.bottom, insets.left))
            .on_sized(move |e: Event<SizedEventData>| width.set_if_modified(e.area.width()))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if is_back(&e) && !layers.close_top() {
                    back_a_screen();
                }
            });
        if wide {
            root.horizontal().child(nav).child(outlet)
        } else {
            root.child(outlet).child(nav)
        }
    }
}

/// Back to the screen this one was opened from, else to the first tab, else out of the app.
fn back_a_screen() {
    let router = RouterContext::get();
    if router.can_go_back() {
        router.go_back();
    } else if router.current::<Route>() != Route::Transactions {
        let _ = router.replace(Route::Transactions);
    } else {
        leave();
    }
}

/// A toast for each sent token found claimed, whatever screen is open: a tap on it opens the
/// transaction, a swipe sideways or up puts it away.
#[derive(PartialEq)]
struct ClaimToast;

impl Component for ClaimToast {
    fn render(&self) -> impl IntoElement {
        let engine = use_engine();
        let mut selected = use_consume::<SelectedTx>().0;
        // The token shown, with a count so that a later one keeps its own time up.
        let mut shown = use_state(|| None::<(u64, ClaimedToken)>);
        // Where a press on the toast started, while it lasts, and how far it has moved since.
        let mut pressed = use_state(|| None::<CursorPoint>);
        let mut moved = use_state(|| (0f64, 0f64));
        // Whether the last press moved far enough to be a swipe, so its release is no tap.
        let mut swiped = use_state(|| false);
        use_hook(move || {
            let claimed = engine.claimed_tokens();
            spawn(async move {
                let mut count = 0;
                while let Ok(token) = claimed.recv().await {
                    count += 1;
                    shown.set(Some((count, token)));
                    spawn(async move {
                        async_io::Timer::after(TOAST_DURATION).await;
                        // Not while it is held: it goes once let go, unless swiped back.
                        while pressed.peek().is_some() {
                            async_io::Timer::after(std::time::Duration::from_millis(200)).await;
                        }
                        if shown.peek().as_ref().is_some_and(|(n, _)| *n == count) {
                            shown.set(None);
                        }
                    });
                }
            })
        });

        let Some((_, token)) = shown.read().clone() else {
            return rect().into_element();
        };
        let colors = palette();
        // Sideways either way, or up: down would only pull it over the screen.
        let (dx, dy) = moved();
        let dy = dy.min(0.);
        let away = (dx.abs().max(-dy) / (TOAST_SWIPE * 2.)).min(1.);
        rect()
            .layer(Layer::Overlay)
            .position(Position::new_absolute().top(0.).left(0.))
            .width(Size::fill())
            .padding((12., 16.))
            .offset_x(dx as f32)
            .offset_y(dy as f32)
            .opacity(1. - away as f32 * 0.7)
            .on_pointer_down(move |e: Event<PointerEventData>| {
                if e.data().is_primary() {
                    pressed.set(Some(e.global_location()));
                    moved.set((0., 0.));
                    swiped.set(false);
                }
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if let Some(start) = pressed() {
                    let at = e.global_location();
                    let (dx, dy) = (at.x - start.x, at.y - start.y);
                    if dx.hypot(dy) > TOAST_SLOP {
                        swiped.set_if_modified(true);
                    }
                    moved.set((dx, dy));
                }
            })
            .on_global_pointer_up(move |_| {
                if pressed().is_none() {
                    return;
                }
                pressed.set(None);
                let (dx, dy) = moved();
                if dx.abs() >= TOAST_SWIPE || dy <= -TOAST_SWIPE {
                    shown.set(None);
                }
                moved.set((0., 0.));
            })
            .child(
                rect()
                    .horizontal()
                    .width(Size::fill())
                    .content(Content::flex())
                    .cross_align(Alignment::center())
                    .spacing(12.)
                    .padding((12., 14.))
                    .corner_radius(16.)
                    .background(colors.surface_primary)
                    .border(
                        Border::new()
                            .fill(colors.border)
                            .width(1.)
                            .alignment(BorderAlignment::Inner),
                    )
                    .shadow(Shadow::new().y(4.).blur(16.).color(Color::BLACK.with_a(60)))
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if swiped() {
                            return;
                        }
                        shown.set(None);
                        selected.set(Some(token.id.clone()));
                        let _ = RouterContext::get().push(Route::Transaction);
                    })
                    .child(icon_badge(
                        lucide::check(),
                        36.,
                        POSITIVE,
                        POSITIVE.with_a(40),
                    ))
                    .child(
                        rect()
                            .width(Size::flex(1.))
                            .spacing(2.)
                            .child(
                                label().font_weight(FontWeight::BOLD).text(format!(
                                    "{} token claimed",
                                    fmt::sats(token.amount_sat)
                                )),
                            )
                            .child(
                                label()
                                    .font_size(12.)
                                    .color(colors.text_secondary)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(token.mint_name),
                            ),
                    ),
            )
            .into_element()
    }
}

#[derive(PartialEq)]
struct NavTab {
    route: Route,
    label: &'static str,
    icon: Bytes,
    /// A row of the sidebar, rather than a tab of the bottom bar.
    wide: bool,
}

impl NavTab {
    fn new(route: Route, label: &'static str, icon: fn() -> Bytes, wide: bool) -> Self {
        Self {
            route,
            label,
            icon: icon(),
            wide,
        }
    }
}

impl Component for NavTab {
    fn render(&self) -> impl IntoElement {
        let current = use_route::<Route>();
        let colors = palette();

        let active = match (&self.route, &current) {
            (
                Route::Home,
                Route::Mint
                | Route::Deposit
                | Route::Withdraw
                | Route::OnchainDeposit
                | Route::OnchainWithdraw
                | Route::SendToken
                | Route::ReceiveToken,
            ) => true,
            (Route::Scan, Route::Order | Route::Receive | Route::Contacts) => true,
            (Route::Transactions, Route::Transaction) => true,
            (a, b) => a == b,
        };
        let color = if active {
            ACCENT
        } else {
            colors.text_secondary
        };
        let route = self.route.clone();
        let go = move |_| {
            if RouterContext::get().current::<Route>() != route {
                let _ = RouterContext::get().replace(route.clone());
            }
        };

        if self.wide {
            return rect()
                .horizontal()
                .width(Size::fill())
                .padding((10., 12.))
                .spacing(12.)
                .cross_align(Alignment::center())
                .corner_radius(12.)
                .maybe(active, |el| el.background(ACCENT.with_a(36)))
                .cursor(CursorIcon::Pointer)
                .on_press(go)
                .child(icon(self.icon.clone(), 20., color))
                .child(label().font_size(15.).color(color).text(self.label));
        }

        rect()
            .width(Size::flex(1.))
            .center()
            .spacing(4.)
            .padding((6., 0.))
            .corner_radius(12.)
            .cursor(CursorIcon::Pointer)
            .on_press(go)
            .child(icon(self.icon.clone(), 22., color))
            .child(label().font_size(12.).color(color).text(self.label))
    }
}
