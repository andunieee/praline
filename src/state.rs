use freya::prelude::State;
use freya_cop::CopUri;

/// The mint the mint screens are about.
#[derive(Clone, Copy, PartialEq)]
pub struct SelectedMint(pub State<Option<String>>);

/// A flow to open: the order screen takes it when it appears.
#[derive(Clone, PartialEq)]
pub struct FlowRequest {
    pub uri: CopUri,
    /// The session to reopen, or none for a new one.
    pub session: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct PendingFlow(pub State<Option<FlowRequest>>);

/// Bumped when the wallet's data changed, so screens load it again.
#[derive(Clone, Copy, PartialEq)]
pub struct Refresh(pub State<u64>);

/// A Lightning invoice to pay, for the withdraw screen to pick up.
#[derive(Clone, Copy, PartialEq)]
pub struct PendingInvoice(pub State<Option<String>>);

/// Whether the contacts screen shows the way to add one: it opens with it when asked to.
#[derive(Clone, Copy, PartialEq)]
pub struct AddingContact(pub State<bool>);

/// The transaction the transaction screen is about, by the id of its list row.
#[derive(Clone, Copy, PartialEq)]
pub struct SelectedTx(pub State<Option<String>>);
