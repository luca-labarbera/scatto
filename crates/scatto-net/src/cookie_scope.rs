use std::ops::Deref;

use cookie_store::{Cookie, CookieDomain, CookieError, CookieStore, StoreAction};
use url::Url;

use crate::suffix_table::domain_is_public_suffix;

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
        if domain_is_public_suffix(&cookie.domain) {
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
