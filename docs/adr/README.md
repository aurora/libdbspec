# Architecture Decision Records

Binding decisions for libdbspec. Each ADR is immutable once accepted; to change a decision, add a new ADR that
supersedes the old one (and mark the old one `Superseded by ADR-XXXX`).

Template: Status · Context · Decision · Consequences · Alternatives · Related.

| ADR | Title | Status |
|---|---|---|
| [0001](0001-rust-library-with-c-abi-over-the-database-specs-bundle.md) | A Rust library with a C ABI over the database-specs bundle | Accepted |
| [0002](0002-lexer-from-a-machine-readable-lexical-spec.md) | A lexer from a machine-readable lexical spec (bundle format 3 first) | Accepted |
| [0003](0003-releases-with-prebuilt-libraries-and-the-bundle.md) | Releases with prebuilt libraries and the bundle | Accepted |
| [0004](0004-code-completion-context-from-the-library-schema-from-the-client.md) | Code completion: the context from the library, the schema from the client | Accepted; level 2 deferred |
| [0005](0005-editor-api-reclassify-from-a-unit-boundary.md) | Editor API: classify again from a unit boundary, not line by line | Accepted |

## Numbering

`NNNN-kebab-title.md`, zero-padded, monotonically increasing. Do not reuse numbers. Status values: `Proposed`,
`Accepted`, `Deprecated`, `Superseded by ADR-XXXX`; compound values (`Accepted; slice 2 deferred`) where a plain one
would overstate how settled or built a decision is.
