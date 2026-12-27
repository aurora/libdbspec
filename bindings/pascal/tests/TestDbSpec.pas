{ Tests of the object API against the real library and bundle (scripts/pascal-test.sh). The expected values are
  database-specs' (dbspecs show); tests/c/smoke.c checks the same calls from C.
  SPDX-License-Identifier: MPL-2.0 }
unit TestDbSpec;

{$I ../src/DbSpec.Compat.inc}

interface

uses
  SysUtils, fpcunit, testregistry, DbSpec, DbSpec.Types, DbSpec.Native;

type
  TDbSpecTests = class(TTestCase)
  private
    FSpecs: TDbSpecs;
    FMariaDb: TDbProfile;
  protected
    procedure SetUp; override;
    procedure TearDown; override;
  published
    procedure LoadsTheBundle;
    procedure DetectsMariaDbOnTheMySqlProtocol;
    procedure AnswersCapabilitiesAndKeywords;
    procedure ProfileOutlivesTheSpecs;
    procedure SplitsADelimiterScript;
    procedure KeepsExecutableCommentsWhole;
    procedure ClientCommandsAreUnitsOfTheirOwn;
    procedure UnitsCarryTerminatorSettingsAndCompleteness;
    procedure HighlightsWithContextRules;
    procedure LocatesAndClassesServerErrors;
    procedure ClassifiesStatements;
    procedure CompletesAtACursor;
    procedure ListsFunctionsAndTypes;
    procedure TokensCarryVersionGateAndTerminator;
    procedure BatchSeparatorRepeatCount;
    procedure Utf8OffsetsAndText;
    procedure QuotesForTheDialect;
    procedure BindsAQuery;
    procedure TransformsManticoreRows;
    procedure RendersAnOperation;
    procedure ProtocolOperationHasNoSql;
    procedure NoVariant;
    procedure ErrorsCarryStatusAndMessage;
  end;

implementation

function BundlePath: string;
begin
  Result := GetEnvironmentVariable('DBSPEC_BUNDLE');
  if Result = '' then
    Result := 'vendor/database-specs/dist/db-specs.json';
end;

procedure TDbSpecTests.SetUp;
begin
  FSpecs := TDbSpecs.LoadFromFile(BundlePath);
  FMariaDb := FSpecs.NewProfile('mariadb', 11, 4, 5);
end;

procedure TDbSpecTests.TearDown;
begin
  FMariaDb.Free;
  FSpecs.Free;
end;

procedure TDbSpecTests.LoadsTheBundle;
begin
  AssertTrue(DbSpecVersion <> '');
  AssertTrue(FSpecs.FormatVersion > 0);
  AssertTrue(Pos('"mariadb"', FSpecs.EngineIdsJson) > 0);
end;

procedure TDbSpecTests.DetectsMariaDbOnTheMySqlProtocol;
var
  Queries: TDbDetectionQueryArray;
  Answers: TDbValueArray;
  I: Integer;
  Found: TDbDetected;
begin
  Queries := FSpecs.DetectionQueries('mysql');
  AssertTrue(Length(Queries) > 0);
  SetLength(Answers, Length(Queries));
  for I := 0 to High(Queries) do
    if Queries[I].IsHandshake then
      Answers[I] := DbValue('5.5.5-11.4.5-MariaDB-ubu2404')
    else
      Answers[I] := DbValue('11.4.5-MariaDB-ubu2404');
  Found := FSpecs.Detect('mysql', Answers);
  AssertTrue(Found.Found);
  AssertEquals('mariadb', Found.Engine);
  AssertEquals(11, Found.Major);
  AssertEquals(4, Found.Minor);
  AssertEquals(5, Found.Patch);

  for I := 0 to High(Answers) do
    Answers[I] := DbNull;  // every query failed
  AssertFalse(FSpecs.Detect('mysql', Answers).Found);
end;

procedure TDbSpecTests.AnswersCapabilitiesAndKeywords;
begin
  AssertTrue(FMariaDb.Capability('dml.returning') = dsPartial);  // no UPDATE ... RETURNING
  AssertTrue(FMariaDb.Keyword('select') = dkReserved);
  AssertTrue(Pos('"engine":"mariadb"', FMariaDb.Json) > 0);
end;

procedure TDbSpecTests.ProfileOutlivesTheSpecs;
var
  Specs: TDbSpecs;
  Profile: TDbProfile;
begin
  Specs := TDbSpecs.LoadFromFile(BundlePath);
  Profile := Specs.NewProfile('postgresql', 16, 0, 0);
  Specs.Free;
  try
    AssertEquals('"a""b"', Profile.QuoteIdentifier('a"b'));
  finally
    Profile.Free;
  end;
end;

procedure TDbSpecTests.SplitsADelimiterScript;
var
  Units: TDbUnitArray;
begin
  Units := FMariaDb.Split('DELIMITER $$' + #10 + 'CREATE PROCEDURE p() BEGIN SELECT ''a;b''; END$$' + #10 +
    'DELIMITER ;' + #10 + 'CALL p(); -- done' + #10);
  AssertEquals(2, Length(Units));
  AssertEquals('CREATE PROCEDURE p() BEGIN SELECT ''a;b''; END', Units[0].Sql);
  AssertEquals('CALL p()', Units[1].Sql);
  AssertTrue(Units[1].Kind = ukStatement);
  AssertFalse(Units[1].HasRepeat);
end;

procedure TDbSpecTests.KeepsExecutableCommentsWhole;
const
  WRAPPED = '/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END */; SELECT 3;';
var
  Units: TDbUnitArray;
begin
  // dbspecs show split -e mariadb -v 11.4.5 [--param whole_executable_comments=true]
  AssertEquals(4, Length(FMariaDb.Split(WRAPPED)));
  Units := FMariaDb.Split(WRAPPED, '', [soWholeExecutableComments]);
  AssertEquals(2, Length(Units));
  AssertEquals('/*!50003 CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END */', Units[0].Sql);
  AssertEquals('SELECT 3', Units[1].Sql);
  AssertEquals(2, FMariaDb.UnitAt(WRAPPED, 58));
  AssertEquals(0, FMariaDb.UnitAt(WRAPPED, 58, '', [soWholeExecutableComments]));
end;

procedure TDbSpecTests.ClientCommandsAreUnitsOfTheirOwn;
var
  Units: TDbUnitArray;
begin
  // dbspecs show split -e mariadb -v 11.4.5: \G ends the statement, source takes its line; neither is sent
  Units := FMariaDb.Split('SELECT 1\G' + #10 + 'source x.sql' + #10 + 'SELECT 2');
  AssertEquals(4, Length(Units));
  AssertEquals('SELECT 1', Units[0].Sql);
  AssertTrue(Units[0].Kind = ukStatement);
  AssertEquals('\G', Units[1].Sql);
  AssertTrue(Units[1].Kind = ukClientCommand);
  AssertEquals('source x.sql', Units[2].Sql);
  AssertTrue(Units[2].Kind = ukClientCommand);
  AssertEquals('SELECT 2', Units[3].Sql);
end;

procedure TDbSpecTests.UnitsCarryTerminatorSettingsAndCompleteness;
var
  Sql: string;
  Units, Again: TDbUnitArray;
begin
  // dbspecs show split -e mariadb -v 11.4.5
  Sql := 'SET sql_mode = ''ANSI_QUOTES'';' + #10 + 'DELIMITER $$' + #10 + 'SELECT 1$$' + #10 + 'SELECT ''x';
  Units := FMariaDb.Split(Sql);
  AssertEquals(3, Length(Units));
  AssertEquals(1, Length(Units[0].ChangesSetting));
  AssertEquals('sql_mode', Units[0].ChangesSetting[0]);
  AssertEquals(';', Units[0].Terminator);
  AssertTrue(Units[0].Complete);
  AssertEquals('SELECT 1', Units[1].Sql);
  AssertEquals('$$', Units[1].Terminator);
  AssertEquals(0, Length(Units[1].ChangesSetting));
  AssertFalse(Units[2].Complete);
  AssertEquals(43, Units[1].StartByte);
  AssertEquals(43, Units[1].StartIndex);  // ASCII: the same in every string unit
  // Splitting again from unit 1 with its terminator gives the same units.
  Again := FMariaDb.Split(Copy(Sql, Units[1].StartIndex + 1, MaxInt), Units[1].Terminator);
  AssertEquals(2, Length(Again));
  AssertEquals('SELECT 1', Again[0].Sql);
  AssertEquals(1, FMariaDb.UnitAt(Sql, 45));
  AssertEquals(0, FMariaDb.UnitAt(Sql, 0));
  AssertEquals(-1, FMariaDb.UnitAt('  SELECT 1', 0));
end;

procedure TDbSpecTests.HighlightsWithContextRules;
var
  Tokens: TDbClassifiedTokenArray;
begin
  // dbspecs show highlight -e mariadb -v 11.4.5 --sql 'SELECT count(*) FROM t'
  Tokens := FMariaDb.Highlight('SELECT count(*) FROM t');
  AssertEquals(7, Length(Tokens));
  AssertTrue(Tokens[0].TokenClass = tcKeywordReserved);
  AssertEquals('count', Tokens[1].Text);
  AssertTrue(Tokens[1].TokenClass = tcFunction);
  AssertTrue(Tokens[6].TokenClass = tcIdentifier);
  AssertEquals(21, Tokens[6].StartIndex);
  AssertEquals('function', TokenClassName(tcFunction));
  AssertEquals('keyword.reserved', TokenClassName(tcKeywordReserved));
  AssertTrue(Pos('"class":"function"', FMariaDb.HighlightJson('SELECT count(*)')) > 0);
end;

procedure TDbSpecTests.LocatesAndClassesServerErrors;
var
  Location: TDbErrorLocation;
  Info: TDbErrorInfo;
  Postgres: TDbProfile;
  Error: TDbServerError;
begin
  // dbspecs show errors -e mariadb -v 11.4.5 --sql 'SELECT 1 FORM t' --param code=1064 --param message=...
  Location := FMariaDb.LocateError('SELECT 1 FORM t', DbServerError('1064', 'You have an error in your SQL syntax; ' +
    'check the manual that corresponds to your MariaDB server version for the right syntax to use near ''t'' at line 1'));
  AssertTrue(Location.Located);
  AssertEquals(14, Location.StartIndex);
  AssertEquals(15, Location.EndIndex);
  AssertFalse(Location.Hint);
  AssertFalse(FMariaDb.LocateError('SELECT 1', DbServerError('1213', 'Deadlock found')).Located);
  Info := FMariaDb.ErrorInfo(DbServerError('1213', ''));
  AssertEquals('deadlock', Info.ErrorClass);
  AssertEquals('ER_LOCK_DEADLOCK', Info.Name);
  AssertTrue(Info.Retry = drTransaction);
  AssertEquals('other', FMariaDb.ErrorInfo(DbServerError('', '')).ErrorClass);
  Postgres := FSpecs.NewProfile('postgresql', 17, 0, 0);
  try
    Error := DbServerError('42601', 'syntax error at or near "t"');
    Error.HasPosition := True;
    Error.Position := 15;
    Location := Postgres.LocateError('SELECT 1 FORM t', Error);
    AssertTrue(Location.Located);
    AssertEquals(14, Location.StartIndex);
  finally
    Postgres.Free;
  end;
end;

procedure TDbSpecTests.ClassifiesStatements;
var
  S: TDbStatementInfoArray;
begin
  // dbspecs show statement -e mariadb -v 11.4.5
  S := FMariaDb.Classify('CREATE TABLE t (a INT)');
  AssertEquals(1, Length(S));
  AssertEquals('ddl.create-table', S[0].StatementClass);
  AssertTrue(S[0].Rows = srNo);
  AssertTrue(S[0].Writes = swSchema);
  AssertTrue(S[0].Transaction = stImplicitCommit);
  S := FMariaDb.Classify('USE shop');
  AssertTrue(S[0].ChangesSchema);
  AssertFalse(S[0].ChangesTransaction);
  S := FMariaDb.Classify('FROBNICATE x');
  AssertEquals('', S[0].StatementClass);
  AssertTrue(S[0].Rows = srUnknown);
  AssertEquals(0, Length(FMariaDb.Classify(' -- nothing')));
  AssertTrue(Pos('"class":"dml.select"', FMariaDb.ClassifyJson('SELECT 1')) > 0);
end;

procedure TDbSpecTests.CompletesAtACursor;
var
  Sql: string;
  C: TDbCompletion;
begin
  // dbspecs show complete -e mariadb -v 11.4.5
  Sql := 'WITH w (x, y) AS (SELECT 1, 2) SELECT o.na FROM shop.orders AS o, w';
  C := FMariaDb.Complete(Sql, Pos('o.na', Sql) + 3);
  AssertTrue(C.Slots = [slColumn]);
  AssertEquals('na', Copy(Sql, C.StartIndex + 1, C.EndIndex - C.StartIndex));
  AssertEquals('o', C.Qualifier);
  AssertEquals(2, Length(C.Relations));
  AssertEquals(0, C.QualifierRelation);
  AssertEquals('shop.orders', C.Relations[0].Name);
  AssertEquals('o', C.Relations[0].Alias);
  AssertFalse(C.Relations[0].HasColumns);
  AssertTrue(C.Relations[1].Kind = rkCte);
  AssertEquals('y', C.Relations[1].Columns[1]);
  AssertEquals(1, Length(C.Ctes));
  AssertEquals('', C.Call.FunctionName);
  C := FMariaDb.Complete('SELECT * FROM ', 14);
  AssertTrue(C.Slots = [slRelation]);
  AssertEquals(-1, C.QualifierRelation);
  C := FMariaDb.Complete('SELECT upper(concat(a, ', 23);
  AssertEquals('concat', C.Call.FunctionName);
  AssertEquals(1, C.Call.Argument);
  AssertEquals('upper', C.OuterCalls[0].FunctionName);
  C := FMariaDb.Complete('SELECT CAST(a AS ', 17);
  AssertTrue(C.Slots = [slType]);
  AssertEquals(-1, C.Call.Argument);
  AssertTrue(FMariaDb.Complete('SELECT ''abc', 9).Slots = []);
  AssertTrue(Pos('"slots":["relation"]', FMariaDb.CompleteJson('SELECT * FROM ', 14)) > 0);
end;

procedure TDbSpecTests.ListsFunctionsAndTypes;
var
  F: TDbFunctionInfoArray;
  T: TDbTypeInfoArray;
  I, Found: Integer;
begin
  F := FMariaDb.Functions;
  Found := 0;
  for I := 0 to High(F) do
    if F[I].Name = 'GROUP_CONCAT' then
    begin
      Inc(Found);
      AssertTrue(fkAggregate in F[I].Kinds);
      AssertTrue(F[I].Description <> '');
    end;
  AssertEquals(1, Found);
  AssertTrue(Pos('"signatures"', FMariaDb.FunctionsJson('concat')) > 0);
  AssertEquals('[]', FMariaDb.FunctionsJson('no_such_function'));
  T := FMariaDb.Types;
  Found := 0;
  for I := 0 to High(T) do
    if (T[I].Name = 'VARCHAR') and T[I].Column then
      Inc(Found);
  AssertEquals(1, Found);
  AssertTrue(Pos('"VARCHAR"', FMariaDb.TypesJson) > 0);
end;

procedure TDbSpecTests.TokensCarryVersionGateAndTerminator;
var
  Ansi: TDbProfile;
  Tokens: TDbTokenArray;
  T: TDbToken;
  Identifiers, Gates, Delimiters: Integer;
begin
  Ansi := FMariaDb.WithSetting('sql_mode', 'STRICT_TRANS_TABLES,ANSI_QUOTES');
  try
    Tokens := Ansi.Tokens('DELIMITER $$' + #10 + 'SELECT "x" /*!50001 , 1 */$$');
  finally
    Ansi.Free;
  end;
  Identifiers := 0;
  Gates := 0;
  Delimiters := 0;
  for T in Tokens do
    case T.Kind of
      tkIdentifier:
        begin
          Inc(Identifiers);
          AssertEquals('"x"', T.Text);
        end;
      tkExecutableOpen:
        begin
          Inc(Gates);
          AssertTrue(T.HasVersion);
          AssertEquals(5, T.Major);
          AssertEquals(0, T.Minor);
          AssertEquals(1, T.Patch);
        end;
      tkDelimiterCommand:
        begin
          Inc(Delimiters);
          AssertEquals('$$', T.Terminator);
        end;
    end;
  AssertEquals(1, Identifiers);
  AssertEquals(1, Gates);
  AssertEquals(1, Delimiters);
  AssertEquals('$$', Tokens[High(Tokens)].Text);
  AssertTrue(Tokens[High(Tokens)].Kind = tkTerminator);
end;

procedure TDbSpecTests.BatchSeparatorRepeatCount;
var
  SqlServer: TDbProfile;
  Tokens: TDbTokenArray;
  Units: TDbUnitArray;
begin
  SqlServer := FSpecs.NewProfile('sqlserver', 16, 0, 0);
  try
    Tokens := SqlServer.Tokens('SELECT 1' + #10 + 'GO 3' + #10);
    Units := SqlServer.Split('SELECT 1' + #10 + 'GO 3' + #10);
  finally
    SqlServer.Free;
  end;
  AssertEquals(5, Length(Tokens));
  AssertTrue(Tokens[3].Kind = tkBatchSeparator);
  AssertTrue(Tokens[3].HasCount);
  AssertEquals(3, Tokens[3].Count);
  AssertEquals('decimal', Tokens[2].Sub);
  AssertEquals(1, Length(Units));
  AssertTrue(Units[0].Kind = ukBatch);
  AssertTrue(Units[0].HasRepeat);
  AssertEquals(3, Units[0].Repeats);
  AssertEquals('SELECT 1', Units[0].Sql);
end;

procedure TDbSpecTests.Utf8OffsetsAndText;
var
  Tokens: TDbTokenArray;
  UUml: string;
begin
{$IFDEF DBSPEC_STRING_IS_UTF8}
  UUml := #$C3#$BC;
{$ELSE}
  UUml := string(UnicodeString(#$00FC));
{$ENDIF}
  // U+00FC is two bytes in UTF-8: offsets count bytes, Text is the token's characters.
  Tokens := FMariaDb.Tokens('SELECT ''' + UUml + ''' x');
  AssertEquals(5, Length(Tokens));
  AssertTrue(Tokens[2].Kind = tkString);
  AssertEquals(7, Tokens[2].StartByte);
  AssertEquals(11, Tokens[2].EndByte);
  AssertEquals(12, Tokens[4].StartByte);
  AssertEquals('x', Tokens[4].Text);
  AssertTrue(Tokens[2].Text = '''' + UUml + '''');
  // StartIndex / EndIndex count the string's own units (bytes here, UTF-16 units in Delphi)
  AssertEquals('x', Copy('SELECT ''' + UUml + ''' x', Tokens[4].StartIndex + 1, 1));
  AssertEquals(Length('SELECT ''' + UUml + ''''), Tokens[2].EndIndex);
end;

procedure TDbSpecTests.QuotesForTheDialect;
begin
  AssertEquals('`a``b`', FMariaDb.QuoteIdentifier('a`b'));
  AssertEquals('''x''''y''', FMariaDb.QuoteString('x''y'));
end;

procedure TDbSpecTests.BindsAQuery;
var
  Q: TDbQuery;
  B: TDbBoundQuery;
begin
  Q := FMariaDb.Query('introspection.list-columns');
  try
    B := Q.Bind([], pkPositional, '?');
    AssertTrue(Pos('?', B.Sql) > 0);
    AssertTrue(Pos(':schema', B.Sql) = 0);
    AssertTrue(Length(B.ParamNames) > 0);
    AssertTrue(Pos('"columns"', Q.InfoJson) > 0);
  finally
    Q.Free;
  end;
end;

procedure TDbSpecTests.TransformsManticoreRows;
var
  Manticore: TDbProfile;
  Q: TDbQuery;
  B: TDbBoundQuery;
  Raw: TDbValueRows;
  Rows: TDbRows;
  Params: TDbParamArray;
begin
  SetLength(Params, 2);
  Params[0] := DbParam('schema', 'Manticore');
  Params[1] := DbParam('table', 'docs');
  SetLength(Raw, 2);
  SetLength(Raw[0], 3);
  SetLength(Raw[1], 3);
  Raw[0][0] := DbValue('id');
  Raw[0][1] := DbValue('bigint');
  Raw[0][2] := DbValue('');
  Raw[1][0] := DbValue('title');
  Raw[1][1] := DbValue('text');
  Raw[1][2] := DbValue('indexed stored');
  Manticore := FSpecs.NewProfile('manticore', 13, 0, 0);
  try
    Q := Manticore.Query('introspection.list-columns');
    try
      B := Q.Bind(Params, pkPositional, '?');
      AssertTrue(Pos('`docs`', B.Sql) > 0);
      Rows := Q.Transform(Params, ['Field', 'Type', 'Properties'], Raw);
      AssertTrue(Pos('ordinal_position', Q.TransformJson(Params,
        '[{"Field": "id", "Type": "bigint", "Properties": ""}]')) > 0);
    finally
      Q.Free;
    end;
  finally
    Manticore.Free;
  end;
  AssertEquals(2, Length(Rows.Rows));
  AssertEquals('ordinal_position', Rows.Columns[3]);
  AssertTrue(Rows.Rows[1][3].Kind = ckInteger);
  AssertEquals(2, Rows.Rows[1][3].Int);
  AssertEquals('column_name', Rows.Columns[2]);
  AssertTrue(Rows.Rows[1][2].Kind = ckText);
  AssertEquals('title', Rows.Rows[1][2].Text);
end;

procedure TDbSpecTests.RendersAnOperation;
var
  Op: TDbOperation;
  Sql: TDbStringArray;
  Status: Integer;
begin
  Op := FMariaDb.Operation('ddl.add-column');
  try
    AssertTrue(Op.Method = omTemplate);
    AssertTrue(Op.Status in [dsSupported, dsPartial]);
    Sql := Op.Render([DbParam('table', 'db.t'), DbParam('column', 'a`b'),
      DbParam('column_definition', 'INT NOT NULL'), DbParam('after', 'id')]);
    AssertEquals(1, Length(Sql));
    AssertEquals('ALTER TABLE `db`.`t` ADD COLUMN `a``b` INT NOT NULL AFTER `id`', Sql[0]);
    AssertTrue(Pos('"statements"', Op.RenderJson([DbParam('table', 't'), DbParam('column', 'c'),
      DbParam('column_definition', 'INT')])) > 0);
    Status := DBSPEC_STATUS_OK;
    try
      Op.Render([DbParam('table', 'db.t'), DbParam('column', 'c')]);  // column_definition is required
    except
      on E: EDbSpecError do
        Status := E.Status;
    end;
    AssertEquals(DBSPEC_STATUS_INVALID_VALUE, Status);
  finally
    Op.Free;
  end;
end;

procedure TDbSpecTests.ProtocolOperationHasNoSql;
var
  Op: TDbOperation;
  Status: Integer;
begin
  Op := FMariaDb.Operation('session.validate-syntax');
  try
    AssertTrue(Op.Method = omProtocol);  // mysql_stmt_prepare
    AssertTrue(Pos('mysql_stmt_prepare', Op.InfoJson) > 0);
    Status := DBSPEC_STATUS_OK;
    try
      Op.Render([DbParam('sql', 'SELECT 1')]);
    except
      on E: EDbSpecError do
        Status := E.Status;
    end;
    AssertEquals(DBSPEC_STATUS_INVALID_ARGUMENT, Status);
  finally
    Op.Free;
  end;
end;

procedure TDbSpecTests.NoVariant;
var
  Manticore: TDbProfile;
  Op: TDbOperation;
  Status: Integer;
begin
  Manticore := FSpecs.NewProfile('manticore', 28, 4, 4);
  try
    // Manticore has no foreign keys: no implementation, which TryOperation tells from an error.
    AssertFalse(Manticore.TryOperation('ddl.add-foreign-key', Op));
    AssertNull(Op);
    Status := DBSPEC_STATUS_OK;
    try
      Manticore.Operation('ddl.add-foreign-key');
    except
      on E: EDbSpecError do
        Status := E.Status;
    end;
    AssertEquals(DBSPEC_STATUS_NO_VARIANT, Status);
    AssertTrue(FMariaDb.TryOperation('ddl.add-foreign-key', Op));
    Op.Free;
    Status := DBSPEC_STATUS_OK;
    try
      FMariaDb.TryOperation('no.such-operation', Op);  // an unknown id is an error, not a gap
    except
      on E: EDbSpecError do
        Status := E.Status;
    end;
    AssertEquals(DBSPEC_STATUS_NOT_FOUND, Status);
  finally
    Manticore.Free;
  end;
end;

procedure TDbSpecTests.ErrorsCarryStatusAndMessage;
var
  Status: Integer;
  Msg: string;
  Data: TBytes;
  Bad: AnsiString;
begin
  Bad := '{"format_version": 999, "engines": {}}';
  SetLength(Data, Length(Bad));
  Move(Bad[1], Data[0], Length(Bad));
  Status := DBSPEC_STATUS_OK;
  try
    TDbSpecs.LoadFromBytes(Data).Free;
  except
    on E: EDbSpecError do
    begin
      Status := E.Status;
      Msg := E.Message;
    end;
  end;
  AssertEquals(DBSPEC_STATUS_UNSUPPORTED_FORMAT, Status);
  AssertTrue(Pos('999', Msg) > 0);

  Status := DBSPEC_STATUS_OK;
  try
    FSpecs.NewProfile('no-such-engine', 1, 0, 0).Free;
  except
    on E: EDbSpecError do
      Status := E.Status;
  end;
  AssertEquals(DBSPEC_STATUS_NOT_FOUND, Status);
end;

initialization
  RegisterTest(TDbSpecTests);
end.
