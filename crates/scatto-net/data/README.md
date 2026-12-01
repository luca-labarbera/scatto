# Vendored Public Suffix List

`public_suffix_list.dat` is an unmodified copy of the Mozilla Public Suffix
List used by `cookie_store` to reject public-suffix cookies.

- Source: `https://github.com/publicsuffix/list`
- Commit: `38e0f384d199f2c98b7417f699adfbe1df144e49`
- Commit date: `2026-11-30T18:44:14Z`
- File: `public_suffix_list.dat`
- SHA-256: `fae00e78fd8220aff6b470d9f5504627712405712ae6122fa83cb6bd0c80406b`
- License: Mozilla Public License 2.0, as stated in the file header
- License text: `MPL-2.0.txt`, unmodified plain text from the official Mozilla MPL 2.0 page
- License source: `https://www.mozilla.org/media/MPL/2.0/index.f75d2927d3c1.txt`
- License text SHA-256: `3f3d9e0024b1921b067d6f7f88deb4a60cbe7a78e76c64e3f1d7fc3b779b9d04`

Update procedure: replace this file with the same path from a new pinned
`publicsuffix/list` commit, update this record, then rerun the `scatto-net`
tests and Clippy.
