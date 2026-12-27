# libdbspec for Free Pascal and Delphi

A Pascal binding of libdbspec's C ABI ([ADR-0001](../../docs/adr/0001-rust-library-with-c-abi-over-the-database-specs-bundle.md),
decision 8), layered like [velopack-pas](https://github.com/aurora/velopack-pas). Source units only; the binary is
libdbspec itself (`libdbspec.so`, `dbspec.dll`, `libdbspec.dylib`), loaded at run time.

| Unit | What it is |
|------|------------|
| `DbSpec.Compat.inc` | Compiler and platform conditionals (`{$mode delphi}`, C record layout, string encoding) |
| `DbSpec.Strings` | The only place that converts between `string` and UTF-8 C strings |
| `DbSpec.Types` | Enumerations, records and `EDbSpecError` of the object API |
| `DbSpec.Native` | 1:1 translation of `include/dbspec.h` and the loader; checked against the header by `tests/pascal_binding.rs` |
| `DbSpec` | Object API: `TDbSpecs`, `TDbProfile`, `TDbQuery`, `TDbOperation` |

Add `bindings/pascal/src` to the unit path and use `DbSpec` and `DbSpec.Types`:

```pascal
uses DbSpec, DbSpec.Types;

var
  Specs: TDbSpecs;
  Profile: TDbProfile;
  Op: TDbOperation;
  U: TDbUnit;
  Sql: string;
begin
  Specs := TDbSpecs.LoadFromFile('db-specs.json');
  try
    Profile := Specs.NewProfile('mariadb', 11, 4, 5);  // or the result of Specs.Detect
  finally
    Specs.Free;                                         // the profile keeps the bundle alive
  end;
  try
    if Profile.Capability('dml.returning') = dsUnknown then ...;   // unknown is never unsupported
    for U in Profile.Split(Script) do
      if U.Kind <> ukClientCommand then Send(U.Sql);       // \G, source: the client's, never sent
    for T in Profile.Highlight(Line) do                    // T.TokenClass, T.StartIndex..T.EndIndex
      Paint(T.StartIndex, T.EndIndex, Colour[T.TokenClass]);
    Info := Profile.ErrorInfo(DbServerError('1213', Msg));  // Info.ErrorClass 'deadlock', Info.Retry drTransaction
    Loc := Profile.LocateError(Sql, DbServerError('1064', Msg));  // Loc.Located, Loc.StartIndex..Loc.EndIndex
    if Profile.Classify(Sql)[0].Transaction = stImplicitCommit then ...;
    C := Profile.Complete(Sql, Cursor);                    // C.Slots, C.Relations, C.StartIndex..C.EndIndex
    if (slColumn in C.Slots) and (C.QualifierRelation >= 0) then
      OfferColumns(C.Relations[C.QualifierRelation]);
    if Profile.TryOperation('ddl.add-column', Op) then
    try
      for Sql in Op.Render([DbParam('table', 'shop.orders'), DbParam('column', 'note'),
                            DbParam('column_definition', 'TEXT')]) do
        Execute(Sql);
    finally
      Op.Free;
    end;
  finally
    Profile.Free;
  end;
end;
```

- **Loading:** on first use, from `DbSpecLibraryName`, else the `DBSPEC_LIBRARY` environment variable, else next to
  the executable, else (macOS) in the application bundle's `Contents/Frameworks`, else the system search path. The ABI version is checked (same major, minor at least the
  binding's); `DbSpecTryLoad` lets a program run on without the library.
- **Errors** raise `EDbSpecError` with `Status` (`DBSPEC_STATUS_*` in `DbSpec.Native`) and the library's message.
  `TryQuery` / `TryOperation` return `False` for `DBSPEC_STATUS_NO_VARIANT` (the server has no variant), which is
  an answer, not an error.
- **Ownership:** classes own their handles; results (tokens, units, bound queries, rows, statements) are records and
  arrays copied before the call returns. All objects are immutable and may be shared between threads.
- **Strings:** UTF-8 on the C side. With Free Pascal outside Windows a `string` is taken to hold UTF-8, as in
  Lazarus; elsewhere it is converted through `UnicodeString`. Token and unit offsets (`StartByte`, `EndByte`) are
  bytes of the UTF-8 input; `Text` / `Sql` hold those bytes as a string. `StartIndex` / `EndIndex` are the same range
  in the input string's own unit (0-based), computed from the string the binding makes of the bytes: bytes where
  `string` holds UTF-8, UTF-16 code units in Delphi (the latter unverified).
- **Compilers:** Free Pascal 3.2 (tested in CI); Delphi 10.4+ by the same rules as velopack-pas, unverified.

Tests: `scripts/pascal-test.sh` (FPCUnit against the debug library and the bundle).
