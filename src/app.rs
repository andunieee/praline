use freya::{
    icons::lucide,
    prelude::*,
    router::*,
};

use crate::{
    engine::Engine,
    screens::*,
    state::{
        PendingFlow,
        PendingInvoice,
        Refresh,
        SelectedMint,
        SelectedTx,
    },
    ui::{
        ACCENT,
        bump,
        icon,
        notice,
        palette,
        NEGATIVE,
    },
};

/// Extra breathing room under the nav tabs. On Android the system bar insets are
/// applied as padding on the root element, so no extra space is needed.
const BOTTOM_INSET: f32 = if cfg!(target_os = "android") { 0. } else { 6. };

/// The window width from which the tabs become a sidebar.
const SIDEBAR_FROM: f32 = 720.;
const SIDEBAR_WIDTH: f32 = 200.;

pub fn wallet_theme(dark: bool) -> Theme {
    let mut theme = if dark { dark_theme() } else { light_theme() };
    theme.name = if dark { "dark" } else { "light" };
    theme.colors = if dark {
        ColorsSheet {
            primary: ACCENT,
            secondary: Color::from_rgb(110, 70, 48),
            tertiary: Color::from_rgb(160, 104, 64),
            background: Color::from_rgb(20, 14, 12),
            surface_primary: Color::from_rgb(54, 40, 35),
            surface_secondary: Color::from_rgb(34, 25, 22),
            surface_tertiary: Color::from_rgb(27, 19, 17),
            border: Color::from_rgb(56, 42, 37),
            text_secondary: Color::from_rgb(168, 150, 140),
            text_highlight: ACCENT,
            ..DARK_COLORS
        }
    } else {
        ColorsSheet {
            primary: ACCENT,
            secondary: Color::from_rgb(110, 70, 48),
            tertiary: Color::from_rgb(160, 104, 64),
            background: Color::from_rgb(248, 242, 236),
            surface_primary: Color::from_rgb(232, 220, 210),
            surface_secondary: Color::WHITE,
            surface_tertiary: Color::from_rgb(240, 230, 221),
            text_secondary: Color::from_rgb(122, 100, 88),
            text_highlight: ACCENT,
            ..LIGHT_COLORS
        }
    };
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

#[cfg(not(target_os = "android"))]
fn dirs_next() -> std::path::PathBuf {
    std::env::var_os("PRALINE_HOME")
        .map(Into::into)
        .or_else(|| {
            std::env::var_os("XDG_DATA_HOME")
                .map(|d| std::path::PathBuf::from(d).join("praline"))
        })
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|d| std::path::PathBuf::from(d).join(".local/share/praline"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("praline-data"))
}

#[cfg(target_os = "android")]
fn dirs_next() -> std::path::PathBuf {
    std::path::PathBuf::from("praline-data")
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

    // Opening the wallet takes the database and the node; it happens once, with the first frame.
    let engine = use_hook(|| Engine::start(&data_dir()));
    match engine {
        Ok(engine) => {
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
            Router::<Route>::new(RouterConfig::default).into_element()
        }
        Err(error) => rect()
            .expanded()
            .theme_background()
            .padding(24.)
            .center()
            .child(notice(format!("The wallet could not start: {error}"), NEGATIVE))
            .into_element(),
    }
}

#[derive(Routable, Clone, PartialEq)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/", HomeScreen)]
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
        #[route("/transactions", TransactionsScreen)]
        Transactions,
        #[route("/transaction", TransactionScreen)]
        Transaction,
        #[route("/pay", PayScreen)]
        Pay,
        #[route("/receive", ReceiveScreen)]
        Receive,
        #[route("/order", OrderScreen)]
        Order,
        #[route("/settings", SettingsScreen)]
        Settings,
}

#[derive(PartialEq)]
struct Shell;

impl Component for Shell {
    fn render(&self) -> impl IntoElement {
        let colors = palette();
        let insets = crate::insets::use_insets();
        let mut width = use_state(|| 0f32);
        let wide = width() >= SIDEBAR_FROM;

        let tabs = [
            NavTab::new(Route::Pay, "Pay", lucide::qr_code, wide),
            NavTab::new(Route::Receive, "Receive", lucide::arrow_down_left, wide),
            NavTab::new(Route::Home, "Mints", lucide::landmark, wide),
            NavTab::new(Route::Transactions, "Activity", lucide::list, wide),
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
                        .text("Praline"),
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
            .child(Outlet::<Route>::new());

        let root = rect()
            .native_router()
            .expanded()
            .content(Content::flex())
            .theme_background()
            .theme_color()
            .padding((insets.top, insets.right, insets.bottom, insets.left))
            .on_sized(move |e: Event<SizedEventData>| width.set_if_modified(e.area.width()));
        if wide {
            root.horizontal().child(nav).child(outlet)
        } else {
            root.child(outlet).child(nav)
        }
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
            (Route::Pay, Route::Order) => true,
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
