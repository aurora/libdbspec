# ADR-0004 — Code completion: the context from the library, the schema from the client

- Status: Accepted (2026-12-27); level 1 built (ABI 0.10), level 2 deferred
- Date: 2026-12-13
- Deciders: Harald Lapp (project owner)

## Context

QueryMole wants code completion in its SQL editor ("IntelliSense"): after `FROM` the tables, after `o.` the columns
of the table aliased `o`, function names with their signatures, the keywords that fit. Its list of requests
([libdbspec-requests.md](../libdbspec-requests.md)) mentions completion only as a by-product of the syntax check (the
expected-token set at the cursor) and table-name completion as part of the late "light statement analysis"; the
roadmap followed it (steps 4.4 and 6).

Completion is a pipeline of four parts, and they differ in what they need:

1. **The context at the cursor:** what kind of thing fits here (keyword, function, data type, schema, table, column,
   a new alias), which qualifier precedes the cursor (`o.`), which relations the statement brings into scope
   (tables with their aliases, CTE names, derived tables), which text the choice replaces, and for signature help
   which function call and argument the cursor is in. This depends on the engine's syntax.
2. **Candidates from the specs:** keywords, built-in functions, data types for the engine and version.
3. **Candidates from the database:** the real schemas, tables, columns. They come from the server and change while
   the program runs.
4. **Ranking and presentation:** prefix or fuzzy matching, ordering, snippets, history, the popup.

What database-specs has today: keyword lists per engine and version; curated grammars for 17 statements (93 files)
whose nonterminals carry names like `table_name`, but whose identifiers are all the same built-in `identifier` to a
machine, and whose expressions are deliberately loose (any tokens up to the next clause keyword; `query.expressions`
is on database-specs' roadmap). It has no lists of built-in functions or data types, and no grammar coverage data.
The library has the lexer and splitter (ADR-0002) and the introspection queries a client fills a schema cache with
(`introspection.list-tables`, `list-columns`, ...).

The syntax check (roadmap step 4) is the largest step and depends on grammar research; completion that waits for it
waits a long time.

## Decision

Accepted:

1. **The library answers the context and the spec candidates; the client owns the schema.** libdbspec gets one
   query, "complete at offset", that returns, for the unit around the offset:
   - the slots that fit: keyword (with the keywords), function, data type, and object kinds (schema, table, column,
     ...) with the qualifier typed before the cursor, resolved to a relation in scope where it is an alias;
   - the relations in scope: name or CTE, schema qualifier, alias, and the column list where the statement states
     it (a derived table, a CTE with a column list);
   - the range the choice replaces (the word being typed, quotes included);
   - for signature help, the function call and the argument index the cursor is in;
   - the spec candidates for the slots: keywords, built-in functions with their signatures, data types, filtered by
     engine and version. They depend on the server, not on the cursor, so they are lists of the profile
     (`dbspec_profile_functions`, `dbspec_profile_types`, the keyword list) that a client reads once, not part of
     every answer.

   It never learns the database's schema: no catalog callback and no cache. The client resolves the object slots
   against its own schema cache, filled with the library's introspection queries, then ranks and presents. Like
   everything else in the library, a context the rules cannot decide is answered as unknown, never guessed.

2. **Two levels with the same answer.** The answer's shape (JSON first, as for the other composite answers) is
   fixed with level 1, so the ABI and the client do not change when level 2 arrives.
   - **Level 1, context from the tokens:** the tokens of the unit and **context rules as data** in database-specs:
     which keywords open which slot (`FROM`, `JOIN`, `UPDATE`, `INTO` a table; the select list, `WHERE`, `ON`,
     `GROUP BY` a column or expression), how a relation and its alias are introduced, where a function call's
     arguments are. Generic code applies them; no engine's keywords are in the library.
     As built, the library still has a few fixed word lists (`words` in `src/completion.rs`: words before `(` that are
     no calls, what starts a subquery, what ends a select list): database-specs' reference keeps them in its tooling,
     not in the bundle. They belong into the bundle and are to be read from there. Built after highlighting
     (roadmap step 2), because it needs the function and type lists highlighting needs; before the syntax check.
   - **Level 2, context from the grammar:** the expected-token set of the matcher (roadmap step 4) and the
     identifier roles of the grammar (point 4). It replaces level 1 for a statement where the grammar coverage data
     says the grammar is complete; level 1 stays the fallback elsewhere.

3. **Editor budget.** The answer is computed per call from the unit around the offset (the splitter finds it), with
   no state between calls other than the profile, and must stay within the budget of the other editor calls on a
   statement of a few KB.

4. **Data in database-specs** (decided there, each with its schema, `BUNDLE-FORMAT.md` entry, Python reference and
   tests; this ADR only states the need):
   - built-in functions per engine and version, with signatures (parameters, optional and variadic ones, return
     type), the kind (scalar, aggregate, window) and a documentation link; data types likewise. Descriptions are
     written in the project's own words, not copied from the manuals;
   - the context rules of level 1;
   - identifier roles in the grammars (table, column, schema, function reference; alias, CTE and column-alias
     definition), for level 2;
   - the expression grammar (`query.expressions`) and grammar coverage per statement (roadmap 4.1), for level 2.

5. **Out of scope for libdbspec:**
   - the schema cache, its refresh and its connection handling: the client;
   - ranking, fuzzy matching, snippets, history, the popup: the client;
   - semantic checks against the schema (unknown column, type errors, resolving views): not planned anywhere; it
     would be a library of its own on top of libdbspec and a schema source;
   - a SQL formatter and a language server (LSP): possible later as projects of their own on top of libdbspec,
     not needed by QueryMole (SynEdit is bound natively);
   - a separate completion library for the client part: not until a second consumer needs the same ranking and
     cache logic; the engine-dependent part belongs in libdbspec either way.

## Consequences

### Positive

- Completion arrives after highlighting instead of after the syntax check, with most of its value (tables after
  `FROM`, columns of an alias, functions with signatures).
- The library stays stateless and free of database contents; the client keeps control of when it reads the catalog
  and what it shows.
- The function and type lists serve highlighting, completion and signature help at once.
- Level 2 improves the answers without a change to the ABI or the client.

### Negative

- Level 1 is rule-based and will be wrong in corners (nested subqueries, scopes of CTEs, engine oddities that no
  rule describes); it must answer unknown there, and finding those corners needs a test corpus in database-specs.
- The function lists are research work comparable to the keyword lists, for seven engines and their versions.
- Two context implementations exist until level 2 covers everything, which may be never; both have to be kept
  conformant to database-specs' reference.
- The relations-in-scope part pulls a piece of the roadmap's late "light statement analysis" (step 6) forward, on
  tokens rather than a full parse.
- Every client has to build its own schema cache.

## Alternatives considered

- **The library takes the catalog (a callback or JSON) and returns finished candidates.** One call for the client,
  but the library would hold or fetch database contents, decide ranking that is a UI matter and deal with cache
  invalidation; the stateless profile model of ADR-0001 would end. A thin helper that filters given names by slot
  can be added later if clients keep writing the same code.
- **Completion only from the grammar (wait for step 4).** Precise, but tied to grammar research for every statement
  and engine, including the expression grammar; years rather than months.
- **Keyword completion in the client from the profile's keyword list alone.** Possible today and a fine stopgap for
  QueryMole, but without context: every keyword everywhere, no tables, no columns.
- **Context rules hard-coded in the library.** Faster to write, but engine knowledge in code (ADR-0001), and the
  rules could not be checked against the reference or extended without a release.
- **A separate completion library from the start.** Would hold the client half (ranking, cache) for a single
  consumer, and still need libdbspec for the engine half.

## Related

- [ADR-0001](0001-rust-library-with-c-abi-over-the-database-specs-bundle.md): no engine knowledge in code, the
  stateless profile.
- [ADR-0002](0002-lexer-from-a-machine-readable-lexical-spec.md): the lexer and splitter level 1 builds on.
- [docs/roadmap.md](../roadmap.md): step 2a (level 1), step 4.4 (level 2), step 6 (the analysis part pulled forward).
- [docs/libdbspec-requests.md](../libdbspec-requests.md): QueryMole's requests (syntax check item 6, light statement
  analysis).
- QueryMole ADR-0058: how QueryMole uses libdbspec; its schema cache is QueryMole's to build.
- database-specs `roadmap.yaml`: `query.expressions`, `syntax.show-statements` (named there for autocomplete).
