# Datastampa HTTPS check

This example logs in through the Camera SAML flow, requests an agency row with
`gettitoli`, then retrieves the first article with `getnotizia`. It reports the
row count and checks the detail page. It uses the login and request fields from
the Rust `DatastampaSession` and `AgenzieClient`.
The detail request uses `data-datanot` from the listing as its `data` field.

Use the compiler, runtime and client adapter built from the same checkout.
Provide `LOGIN_USERNAME` and `LOGIN_PASSWORD` in the environment. The
manifest requests the exact variable names and the example validates HTTPS
destinations before following redirects or submitting forms.

```sh
scatto run --allow network --allow env
```

The program keeps the login session in memory. It prints a status or error
code and omits the article content. Its only service operations are signing
in and reading the agencies feed. The local TLS conformance suite exercises
the same HTTP primitives with synthetic login data.
