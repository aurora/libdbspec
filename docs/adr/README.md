# Architecture Decision Records

Binding decisions for libdbspec. Each ADR is immutable once accepted; to change a decision, add a new ADR that
supersedes the old one (and mark the old one `Superseded by ADR-XXXX`).

Template: Status · Context · Decision · Consequences · Alternatives · Related.

| ADR | Title | Status |
|---|---|---|
| [0001](0001-rust-library-with-c-abi-over-the-database-specs-bundle.md) | A Rust library with a C ABI over the database-specs bundle | Proposed |

## Numbering

`NNNN-kebab-title.md`, zero-padded, monotonically increasing. Do not reuse numbers. Status values: `Proposed`,
`Accepted`, `Deprecated`, `Superseded by ADR-XXXX`; compound values (`Accepted; slice 2 deferred`) where a plain one
would overstate how settled or built a decision is.
