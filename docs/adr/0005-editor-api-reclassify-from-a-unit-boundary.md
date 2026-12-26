# ADR-0005 — Editor API: classify again from a unit boundary, not line by line

- Status: Accepted
- Date: 2026-12-26
- Deciders: Harald Lapp (project owner)

## Context

Roadmap step 2 planned highlighting for editors such as SynEdit "line by line": `highlight(line, state_in) ->
tokens, state_out`, the state an interned id the profile keeps, because SynEdit stores one value per line (its
`Range`) and re-scans lines until the state at a line's end is unchanged.

database-specs now defines the token classes (README, "Highlighting") and **context rules** that refine them
(`context/<dialect>.yaml`): a word at a type position is `type` (`CREATE TABLE t (a INT, ...)`), a name after `FROM`
is `identifier`, `count(` is `function`. The rules look at the tokens of the whole statement: whether `INT` in line 3
is a type depends on `CREATE TABLE t (` in line 1, an `in` condition on a sequence anywhere earlier in the statement.
libdbspec implements them (`Profile::highlight`, conformant with the reference on 32,547 cases). A per-line state
that reproduces them would have to carry the statement's tokens so far: not internable, not comparable cheaply.

What the lexer needs to restart at a statement boundary is small: after a terminator, batch separator or client
command, no quote or comment is open and the statement starts afresh; only the terminator in effect (a `DELIMITER $$`
earlier in the script) carries over. database-specs' reference lexer already takes it as a parameter (`tokens(sql,
terminator)`, for a client that re-lexes the rest of a script after a setting change). The splitter is fast enough
for this: 211 KB of SQL split in about 60 ms, a statement of a few KB well under a millisecond.

QueryMole's script editor already keeps statement boundaries per line (`TLineData` in `ScriptPanel.pas`).

## Decision

1. **The editor classifies again from a unit boundary.** A client keeps the classified tokens of the document. On a
   change it asks for the units (`split`), takes the unit that contains the first changed offset (`unit_at`) and
   classifies the text from that unit's start, with the terminator in effect there and the profile of the session
   settings in effect there, until the tokens are the same as before. It maps the tokens onto lines itself. The
   library keeps no editor state.
2. **What the library offers for it** (Rust API and C ABI 0.8):
   - `highlight(sql)` / `highlight_from(sql, terminator)`: every token but whitespace with its class
     (`TokenClass`, database-specs' names) and its lexer kind; JSON like `dbspecs show highlight --json`;
   - `split_from(sql, terminator)`, and per unit: `complete` (false for an unfinished last unit), `changes_setting`
     (the settings the unit changes; the client reads the new value and uses a derived profile for the units after
     it) and `terminator` (the terminator in effect at the unit's start, to restart there);
   - `unit_at(units, offset)`: the last unit that starts at or before the offset ("run the statement under the
     cursor").
3. **No line API now.** A `highlight_line` with an interned state may be added later for lexical classes only (no
   `type` / `function`), if a client needs it; it would be a new function, not a change of these.
4. **Positions** stay UTF-8 byte offsets in the C ABI. The Pascal binding adds offsets in its own string unit
   (bytes where `string` is UTF-8, UTF-16 code units in Delphi and `{$ModeSwitch unicodestrings}`), computed from the
   bytes; lines and columns are the client's, which has the lines.

## Consequences

### Positive

- The classes are exactly the reference's, context rules included, also across lines.
- The library stays stateless; the profile is still immutable and shareable.
- The same calls serve "run the statement under the cursor", script execution and highlighting.

### Negative

- The client does the bookkeeping SynEdit's `Range` would do: a token cache per document, mapping tokens to lines,
  re-classifying from a unit start. QueryMole's `TLineData` covers part of it.
- A change inside a long statement re-classifies the whole statement; a script of one huge statement (a 1 MB
  `INSERT`) costs proportionally.
- After a unit that changes a setting, the client must know the new value (read it from the server) to classify the
  rest exactly; without a connection it keeps the old one.

## Alternatives considered

- **Line by line with an interned state (roadmap step 2 as planned).** Fits SynEdit directly, but exact only for the
  lexical classes; the context rules would be dropped across lines or approximated, which the conformance tests
  would show as differences from the reference.
- **The library keeps a document and updates it incrementally.** A stateful API (handles that change), against the
  immutable profile model of ADR-0001; the client's editor component owns the text anyway.
- **Classify the whole document on every change.** Simplest, but proportional to the document, not to the change.

## Related

- [ADR-0002](0002-lexer-from-a-machine-readable-lexical-spec.md): the lexer and splitter.
- [ADR-0004](0004-code-completion-context-from-the-library-schema-from-the-client.md): completion uses the same unit
  boundaries.
- [docs/roadmap.md](../roadmap.md), steps 1 and 2.
- database-specs README, "Highlighting", "Context rules", "Lexing and splitting" (setting changes, client commands).
- QueryMole `app/src/ScriptPanel.pas` (`TLineData`), `app/compat/UCESQLHighlighter.pas`.
