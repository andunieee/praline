//! The servers of the `cop://` pages the wallet opened, as contacts: each reusable page opened is
//! suggested, and kept once the user adds it, or added by hand from its URI.

use freya_cop::{CopUri, Mode};
use hypereffect::Metadata;

use super::{
    Engine,
    store::{Contact, ContactUri, SessionMetadata, SessionMetadataId, unix_now},
};

/// Text worth showing: not missing, not blank.
pub(super) fn given(text: &Option<String>) -> Option<String> {
    text.as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

impl Contact {
    pub(super) fn new(uri: &CopUri) -> Self {
        Self {
            uri: ContactUri(uri.to_string()),
            name: None,
            description: None,
            icon: None,
            own_name: None,
            own_description: None,
            hide_icon: false,
            saved: false,
            last_opened: 0,
        }
    }

    /// The server's iroh endpoint id, from the URI.
    pub fn endpoint(&self) -> String {
        CopUri::parse(&self.uri.0)
            .map(|uri| uri.endpoint)
            .unwrap_or_else(|_| self.uri.0.clone())
    }

    /// What it is called when the user gave it no name: what the server calls itself, else its
    /// key.
    pub fn default_name(&self) -> String {
        given(&self.name).unwrap_or_else(|| crate::fmt::short(&self.endpoint()))
    }

    /// What it is shown as.
    pub fn shown_name(&self) -> String {
        given(&self.own_name).unwrap_or_else(|| self.default_name())
    }

    /// What the server says it is, if it says.
    pub fn default_description(&self) -> Option<String> {
        given(&self.description)
    }

    /// The description it is shown with: the user's, which may be empty to show none, else the
    /// server's.
    pub fn shown_description(&self) -> Option<String> {
        match &self.own_description {
            Some(own) => given(&Some(own.clone())),
            None => self.default_description(),
        }
    }

    /// The icon to show, none for the first letter of its name.
    pub fn shown_icon(&self) -> Option<String> {
        if self.hide_icon {
            None
        } else {
            given(&self.icon)
        }
    }

    /// Whether a search for `query` finds it: by its name, its description or its address,
    /// ignoring case.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        [
            Some(self.shown_name()),
            self.shown_description(),
            Some(self.uri.0.clone()),
        ]
        .into_iter()
        .flatten()
        .any(|text| text.to_lowercase().contains(&query))
    }
}

impl Engine {
    /// The contacts and the suggestions, the last opened first.
    pub fn contacts(&self) -> Result<Vec<Contact>, String> {
        let mut contacts = self.0.db.contacts().all().map_err(|e| e.to_string())?;
        contacts.sort_by_key(|c| std::cmp::Reverse(c.last_opened));
        Ok(contacts)
    }

    fn contact(&self, uri: &CopUri) -> Result<Contact, String> {
        let key = ContactUri(uri.to_string());
        Ok(self
            .0
            .db
            .contacts()
            .get(key)
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| Contact::new(uri)))
    }

    fn put_contact(&self, contact: &Contact) -> Result<(), String> {
        self.0
            .db
            .contacts()
            .upsert(contact)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The COP session `session` to `uri` got its first `metadata`: it is kept for the session,
    /// and unless the URI is for one flow only its server is suggested as a contact, or the
    /// contact it is takes what it says of itself now.
    pub fn saw_metadata(
        &self,
        session: &str,
        uri: &CopUri,
        metadata: &Metadata,
    ) -> Result<(), String> {
        self.0
            .db
            .session_metadatas()
            .upsert(&SessionMetadata {
                session: SessionMetadataId(session.to_owned()),
                name: metadata.name.clone(),
                description: metadata.description.clone(),
                icon: metadata.icon.clone(),
            })
            .map_err(|e| e.to_string())?;
        let mode = metadata.extra.get("mode").and_then(|m| Mode::parse(m));
        if mode == Some(Mode::SingleUse) || self.is_gateway_management(uri) {
            return Ok(());
        }
        let mut contact = self.contact(uri)?;
        contact.name = metadata.name.clone();
        contact.description = metadata.description.clone();
        contact.icon = metadata.icon.clone();
        contact.last_opened = unix_now();
        self.put_contact(&contact)
    }

    /// Keep `uri` as a contact: a suggestion, or one pasted by hand that has said nothing of
    /// itself yet.
    pub fn add_contact(&self, uri: &CopUri) -> Result<(), String> {
        let mut contact = self.contact(uri)?;
        if contact.saved {
            return Err("this contact is already in your list".into());
        }
        contact.saved = true;
        if contact.last_opened == 0 {
            contact.last_opened = unix_now();
        }
        self.put_contact(&contact)
    }

    /// Save what the user calls a contact: `None` to go back to what the server says.
    pub fn edit_contact(
        &self,
        uri: &str,
        own_name: Option<String>,
        own_description: Option<String>,
        hide_icon: bool,
    ) -> Result<(), String> {
        let mut contact = self
            .0
            .db
            .contacts()
            .get(ContactUri(uri.to_owned()))
            .map_err(|e| e.to_string())?
            .ok_or("this contact is gone")?;
        contact.own_name = own_name;
        contact.own_description = own_description;
        contact.hide_icon = hide_icon;
        self.put_contact(&contact)
    }

    /// Forget a contact or a suggestion. Opening its page again suggests it again.
    pub fn forget_contact(&self, uri: &str) -> Result<(), String> {
        let key = ContactUri(uri.to_owned());
        let db = &self.0.db;
        if db
            .contacts()
            .contains(key.clone())
            .map_err(|e| e.to_string())?
        {
            db.contacts().delete(key).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a5f1c9d0a2e1f0a9b";

    fn contact(uri: &str) -> Contact {
        Contact::new(&CopUri::parse(uri).unwrap())
    }

    #[test]
    fn the_name_falls_back_to_the_key() {
        let mut c = contact(&format!("cop://{KEY}"));
        assert_eq!(c.shown_name(), crate::fmt::short(KEY));
        let mut named = contact(&format!("cop://{KEY}#name=Luigi"));
        assert_eq!(named.shown_name(), crate::fmt::short(KEY));
        named.name = Some("Luigi's".into());
        assert_eq!(named.shown_name(), "Luigi's");
        c.name = Some("  ".into());
        c.own_name = Some("Mine".into());
        assert_eq!(c.shown_name(), "Mine");
        assert_eq!(c.default_name(), crate::fmt::short(KEY));
    }

    #[test]
    fn an_empty_own_description_hides_theirs() {
        let mut c = contact(&format!("cop://{KEY}"));
        c.description = Some("Coffee".into());
        assert_eq!(c.shown_description().as_deref(), Some("Coffee"));
        c.own_description = Some(String::new());
        assert_eq!(c.shown_description(), None);
        c.own_description = Some("Beans".into());
        assert_eq!(c.shown_description().as_deref(), Some("Beans"));
    }

    #[test]
    fn the_icon_can_be_hidden() {
        let mut c = contact(&format!("cop://{KEY}"));
        c.icon = Some("https://example.com/icon.png".into());
        assert!(c.shown_icon().is_some());
        c.hide_icon = true;
        assert!(c.shown_icon().is_none());
    }

    #[test]
    fn a_search_finds_it_by_name_description_or_address() {
        let mut c = contact(&format!("cop://{KEY}"));
        c.name = Some("Luigi's".into());
        c.description = Some("Pizza by the slice".into());
        assert!(c.matches("luigi"));
        assert!(c.matches(" SLICE "));
        assert!(c.matches(&KEY[..12]));
        assert!(!c.matches("coffee"));
        c.own_name = Some("Lunch".into());
        assert!(c.matches("lunch"));
        assert!(!c.matches("luigi"));
    }
}
