# Contributing

Start with the [offline checks](README.md#first-check) on a clean checkout.
Keep the Rust crate dependency-free and Python tools standard-library only.
Add a regression test for each behavior change and describe the trust
assumptions it affects. For a boundary change, include a decision record
under docs/adrs and update the unreleased changelog.

Use Conventional Commits. Keep local receipts, build products and caches
out of patches. Maintainers regenerate release checksums at release time.
Contributions use MIT OR Apache-2.0.
