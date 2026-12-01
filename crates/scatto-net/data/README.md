# Vendored Public Suffix List

`public_suffix_list.dat` is an unmodified copy of the Mozilla Public Suffix
List used by `cookie_store` to reject public-suffix cookies.

- Source: `https://github.com/publicsuffix/list`
- Commit: `38e0f384d199f2c98b7417f699adfbe1df144e49`
- Commit date: `2026-11-30T18:44:14Z`
- File: `public_suffix_list.dat`
- SHA-256: `fae00e78fd8220aff6b470d9f5504627712405712ae6122fa83cb6bd0c80406b`
- License: Mozilla Public License 2.0, as stated in the file header

Update procedure: replace this file with the same path from a new pinned
`publicsuffix/list` commit, update this record, then rerun the `scatto-net`
tests and Clippy.
