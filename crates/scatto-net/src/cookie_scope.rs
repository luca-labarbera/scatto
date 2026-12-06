use std::ops::Deref;
use std::sync::OnceLock;

use cookie_store::{Cookie, CookieDomain, CookieError, CookieStore, StoreAction};
use publicsuffix::List;
use url::Url;

pub(super) fn public_suffix_list() -> &'static List {
    static LIST: OnceLock<List> = OnceLock::new();
    LIST.get_or_init(|| {
        List::from_bytes(include_bytes!("../data/public_suffix_list.dat"))
            .expect("vendored public suffix list must parse")
    })
}

/// Cookie storage with a shared immutable suffix list. Read-only access to
/// the underlying store keeps every insertion on the checked path.
#[derive(Debug, Default)]
pub(super) struct ScopedCookieStore(CookieStore);

impl ScopedCookieStore {
    pub(super) fn active_copy(&self) -> Self {
        let active = self
            .iter_unexpired()
            .cloned()
            .map(Ok::<_, std::convert::Infallible>);
        Self(CookieStore::from_cookies(active, false).expect("infallible cookie iterator"))
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn insert(
        &mut self,
        mut cookie: Cookie<'static>,
        url: &Url,
    ) -> Result<StoreAction, CookieError> {
        // Mirror cookie_store's public-suffix step with a borrowed list.
        // A public suffix may only set a host-only cookie for itself.
        if cookie.domain.is_public_suffix(public_suffix_list()) {
            if !cookie.domain.host_is_identical(url) {
                return Err(CookieError::PublicSuffix);
            }
            cookie.domain = CookieDomain::host_only(url)?;
        }
        // The pinned store still enforces domain, HttpOnly and expiry rules.
        self.0.insert(cookie, url)
    }
}

impl Deref for ScopedCookieStore {
    type Target = CookieStore;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
