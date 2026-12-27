{ libdbspec Pascal binding - object API.
  SPDX-License-Identifier: MPL-2.0

  Classes own their native handles and free them in Destroy. Failures raise EDbSpecError (DbSpec.Types) with the
  library's status and message. Results are copied into Pascal records and arrays before the call returns.

  The library is loaded on first use (DbSpec.Native, DbSpecLoad). All objects are immutable and may be shared
  between threads; a TDbProfile, TDbQuery or TDbOperation stays valid after the TDbSpecs it came from is freed.
  The rules behind each answer are database-specs' README; this unit adds none. }
unit DbSpec;

{$I DbSpec.Compat.inc}

interface

uses
  SysUtils, DbSpec.Types;

type
  TDbProfile = class;
  TDbQuery = class;
  TDbOperation = class;

  { A loaded bundle (db-specs.json). }
  TDbSpecs = class
  private
    FHandle: Pointer;
  public
    constructor LoadFromFile(const Path: string);
    constructor LoadFromBytes(const Data: TBytes);
    destructor Destroy; override;
    function FormatVersion: Cardinal;
    function EngineIdsJson: string;
    { The queries detection needs on Protocol ('mysql', 'postgresql', ...), in order. }
    function DetectionQueries(const Protocol: string): TDbDetectionQueryArray;
    { Answers[I] is the answer to DetectionQueries(Protocol)[I]; DbNull if that query failed. }
    function Detect(const Protocol: string; const Answers: array of TDbValue): TDbDetected;
    { A profile for one server; the caller frees it. }
    function NewProfile(const Engine: string; Major, Minor, Patch: Cardinal): TDbProfile;
    property Handle: Pointer read FHandle;
  end;

  { One server: an engine, a version and the session settings that change lexing and quoting. }
  TDbProfile = class
  private
    FHandle: Pointer;
  public
    constructor Create(Specs: TDbSpecs; const Engine: string; Major, Minor, Patch: Cardinal);
    { Takes ownership of a native profile handle (DbSpec.Native). }
    constructor CreateFromHandle(AHandle: Pointer);
    destructor Destroy; override;
    { A new profile with a session setting (sql_mode, standard_conforming_strings, ...); the caller frees it. }
    function WithSetting(const Name, Value: string): TDbProfile;
    function Capability(const Id: string): TDbSupport;
    function Keyword(const Word: string): TDbKeyword;
    { All capabilities with notes, the keyword lists. }
    function Json: string;
    function Tokens(const Sql: string): TDbTokenArray;
    { The units to send. Terminator: the one in effect at the start of Sql (a unit's Terminator, to split again
      from that unit's start); '' for the dialect's. }
    function Split(const Sql: string; const Terminator: string = '';
      Options: TDbSplitOptions = []): TDbUnitArray;
    { The index of the last unit of Split (with the same Terminator and Options) that starts at or before
      Index (0-based, in the string's unit): the statement under the cursor; -1 before the first unit. }
    function UnitAt(const Sql: string; Index: NativeUInt; const Terminator: string = '';
      Options: TDbSplitOptions = []): Integer;
    { Every token but whitespace with its class for highlighting, the dialect's context rules applied. An editor
      classifies again from the start of the unit a change is in, with that unit's Terminator (ADR-0005). }
    function Highlight(const Sql: string; const Terminator: string = ''): TDbClassifiedTokenArray;
    function TokensJson(const Sql: string): string;
    function SplitJson(const Sql: string): string;
    function HighlightJson(const Sql: string): string;
    { Where in Sql (the statement exactly as sent) the server says Error is; an unknown location is no failure. }
    function LocateError(const Sql: string; const Error: TDbServerError): TDbErrorLocation;
    { The class of an error, whether a retry can succeed, its symbolic name. }
    function ErrorInfo(const Error: TDbServerError): TDbErrorInfo;
    { The statements of one unit (after Split) with class and facts: one, unless the unit is a batch. }
    function Classify(const Sql: string): TDbStatementInfoArray;
    function ClassifyJson(const Sql: string): string;
    { What fits at Index (0-based, in the string's unit) of Sql, a script or a statement, complete or not. The caller
      offers its own tables and columns for the slots and ranks the choices (ADR-0004). }
    function Complete(const Sql: string; Index: NativeUInt): TDbCompletion;
    function CompleteJson(const Sql: string; Index: NativeUInt): string;
    { The functions and constructs to offer, sorted by name; read them once per profile. }
    function Functions: TDbFunctionInfoArray;
    { The functions called Name with their signatures; '' for all. }
    function FunctionsJson(const Name: string = ''): string;
    { Every spelling of the data types. }
    function Types: TDbTypeInfoArray;
    function TypesJson: string;
    { Quoted for the dialect and the session settings; raises (DBSPEC_STATUS_INVALID_VALUE) rather than change a
      value the dialect cannot write. }
    function QuoteIdentifier(const Name: string): string;
    function QuoteString(const Value: string): string;
    { The query contract Id for this server; the caller frees it. Raises with DBSPEC_STATUS_NO_VARIANT if the
      server has no variant. }
    function Query(const Id: string): TDbQuery;
    { Like Query, but False when the server has no variant. }
    function TryQuery(const Id: string; out AQuery: TDbQuery): Boolean;
    { The operation Id for this server; the caller frees it. Raises with DBSPEC_STATUS_NO_VARIANT if it is not
      available. }
    function Operation(const Id: string): TDbOperation;
    function TryOperation(const Id: string; out AOperation: TDbOperation): Boolean;
    property Handle: Pointer read FHandle;
  end;

  { A query contract and the variant that applies to a server. }
  TDbQuery = class
  private
    FHandle: Pointer;
  public
    destructor Destroy; override;
    { Parameters, columns, whether the variant has a transform. }
    function InfoJson: string;
    { The SQL with inline parameters quoted and placeholders in the driver's style (pkPositional + '?',
      pkNumbered + '$', pkNamed + ':'). }
    function Bind(const Params: array of TDbParam; Kind: TDbPlaceholderKind; const Text: string): TDbBoundQuery;
    function RenderJson(const Params: array of TDbParam): string;
    { The raw rows the caller fetched (column names, then rows of cells as text) as the contract's rows. }
    function Transform(const Params: array of TDbParam; const Columns: array of string;
      const Rows: TDbValueRows): TDbRows;
    function TransformJson(const Params: array of TDbParam; const RawRowsJson: string): string;
    property Handle: Pointer read FHandle;
  end;

  { An operation and the implementation that applies to a server. }
  TDbOperation = class
  private
    FHandle: Pointer;
  public
    destructor Destroy; override;
    function Status: TDbSupport;
    function Method: TDbOperationMethod;
    { Parameters, requires, result_column, transactional, caveats, the protocol call. }
    function InfoJson: string;
    { The statements to send in order, each on its own. Raises with DBSPEC_STATUS_INVALID_ARGUMENT for omProtocol,
      DBSPEC_STATUS_INVALID_VALUE for a missing or unfit parameter. }
    function Render(const Params: array of TDbParam): TDbStringArray;
    function RenderJson(const Params: array of TDbParam): string;
    property Handle: Pointer read FHandle;
  end;

{ The library's version ('0.1.0'). Loads the library. }
function DbSpecVersion: string;

{ database-specs' name of a token class ('keyword.reserved'). Loads the library. }
function TokenClassName(C: TDbTokenClass): string;

{ A server error with its code and message; the protocol's fields unset. }
function DbServerError(const Code, Message: string): TDbServerError;

implementation

uses
  DbSpec.Native, DbSpec.Strings;

type
  { Parameters as C structs; the UTF-8 strings live as long as the record. }
  TNativeParams = record
    Strings: array of UTF8String;
    Items: array of DbspecParam;
    function Ptr: PDbspecParam;
  end;

  { Strings that may be NULL as a C array. }
  TNativeStrings = record
    Strings: array of UTF8String;
    Items: array of PAnsiChar;
    function Ptr: PPAnsiChar;
  end;

function TNativeParams.Ptr: PDbspecParam;
begin
  if Length(Items) = 0 then
    Result := nil
  else
    Result := @Items[0];
end;

function TNativeStrings.Ptr: PPAnsiChar;
begin
  if Length(Items) = 0 then
    Result := nil
  else
    Result := @Items[0];
end;

function NativeParams(const Params: array of TDbParam): TNativeParams;
var
  I: Integer;
begin
  Result.Strings := nil;
  Result.Items := nil;
  SetLength(Result.Strings, 2 * Length(Params));
  SetLength(Result.Items, Length(Params));
  for I := 0 to High(Params) do
  begin
    Result.Strings[2 * I] := ToUtf8(Params[I].Name);
    Result.Strings[2 * I + 1] := ToUtf8(Params[I].Value);
    Result.Items[I].name := PAnsiChar(Result.Strings[2 * I]);
    Result.Items[I].value := PAnsiChar(Result.Strings[2 * I + 1]);
  end;
end;

procedure AddString(var S: TNativeStrings; const Value: string; IsNull: Boolean);
var
  N: Integer;
begin
  N := Length(S.Items);
  SetLength(S.Strings, N + 1);
  SetLength(S.Items, N + 1);
  if IsNull then
    S.Items[N] := nil
  else
  begin
    S.Strings[N] := ToUtf8(Value);
    S.Items[N] := PAnsiChar(S.Strings[N]);  // '' gives a pointer to #0, not nil
  end;
end;

procedure Check(Status: DbspecStatus);
begin
  if Status <> DBSPEC_STATUS_OK then
    raise EDbSpecError.CreateStatus(Status, FromUtf8(dbspec_last_error()));
end;

{ Copies and frees a string the library returned through char **out. }
function TakeString(P: PAnsiChar): string;
begin
  try
    Result := FromUtf8(P);
  finally
    dbspec_string_free(P);
  end;
end;

procedure Unexpected(const What: string; Value: Integer);
begin
  raise EDbSpecError.CreateStatus(DBSPEC_STATUS_INTERNAL,
    Format('libdbspec returned %s %d, which this binding does not know', [What, Value]));
end;

function ToSupport(V: Int32): TDbSupport;
begin
  if (V < Ord(Low(TDbSupport))) or (V > Ord(High(TDbSupport))) then
    Unexpected('support', V);
  Result := TDbSupport(V);
end;

function ToKeyword(V: Int32): TDbKeyword;
begin
  if (V < Ord(Low(TDbKeyword))) or (V > Ord(High(TDbKeyword))) then
    Unexpected('keyword class', V);
  Result := TDbKeyword(V);
end;

function ToTokenKind(V: Int32): TDbTokenKind;
begin
  if (V < Ord(Low(TDbTokenKind))) or (V > Ord(High(TDbTokenKind))) then
    Unexpected('token kind', V);
  Result := TDbTokenKind(V);
end;

function ToUnitKind(V: Int32): TDbUnitKind;
begin
  if (V < Ord(Low(TDbUnitKind))) or (V > Ord(High(TDbUnitKind))) then
    Unexpected('unit kind', V);
  Result := TDbUnitKind(V);
end;

function ToTokenClass(V: Int32): TDbTokenClass;
begin
  if (V < Ord(Low(TDbTokenClass))) or (V > Ord(High(TDbTokenClass))) then
    Unexpected('token class', V);
  Result := TDbTokenClass(V);
end;

function TokenClassName(C: TDbTokenClass): string;
begin
  DbSpecLoad;
  Result := FromUtf8(dbspec_token_class_name(Ord(C)));
end;

function DbServerError(const Code, Message: string): TDbServerError;
begin
  Result.Code := Code;
  Result.Message := Message;
  Result.HasPosition := False;
  Result.Position := 0;
  Result.HasLine := False;
  Result.Line := 0;
  Result.HasSeverity := False;
  Result.Severity := 0;
end;

{ Code and Message are Error's strings as UTF-8; they must outlive the result. }
function NativeError(const Error: TDbServerError; const Code, Message: UTF8String): DbspecServerError;
begin
  Result.code := nil;
  if Code <> '' then
    Result.code := PAnsiChar(Code);
  Result.message := nil;
  if Message <> '' then
    Result.message := PAnsiChar(Message);
  Result.has_position := Error.HasPosition;
  Result.position := Error.Position;
  Result.has_line := Error.HasLine;
  Result.line := Error.Line;
  Result.has_severity := Error.HasSeverity;
  Result.severity := Error.Severity;
end;

function ToRange(V, Last: Int32; const What: string): Integer;
begin
  if (V < 0) or (V > Last) then
    Unexpected(What, V);
  Result := V;
end;

{ nil for '' (the dialect's terminator). }
function TerminatorPtr(const U: UTF8String): PAnsiChar;
begin
  if U = '' then
    Result := nil
  else
    Result := PAnsiChar(U);
end;

function ToCellKind(V: Int32): TDbCellKind;
begin
  if (V < Ord(Low(TDbCellKind))) or (V > Ord(High(TDbCellKind))) then
    Unexpected('cell kind', V);
  Result := TDbCellKind(V);
end;

function ToMethod(V: Int32): TDbOperationMethod;
begin
  if (V < Ord(Low(TDbOperationMethod))) or (V > Ord(High(TDbOperationMethod))) then
    Unexpected('operation method', V);
  Result := TDbOperationMethod(V);
end;

function SqlPtr(const U: UTF8String): PAnsiChar;
begin
  if U = '' then
    Result := ''  // a valid pointer for length 0
  else
    Result := PAnsiChar(U);
end;

function DbSpecVersion: string;
begin
  DbSpecLoad;
  Result := FromUtf8(dbspec_version());
end;

{ TDbSpecs }

constructor TDbSpecs.LoadFromFile(const Path: string);
var
  U: UTF8String;
begin
  inherited Create;
  DbSpecLoad;
  U := ToUtf8(Path);
  Check(dbspec_specs_load_file(PAnsiChar(U), @FHandle));
end;

constructor TDbSpecs.LoadFromBytes(const Data: TBytes);
var
  P: PByte;
begin
  inherited Create;
  DbSpecLoad;
  if Length(Data) = 0 then
    P := nil
  else
    P := @Data[0];
  Check(dbspec_specs_load_bytes(P, Length(Data), @FHandle));
end;

destructor TDbSpecs.Destroy;
begin
  if FHandle <> nil then
    dbspec_specs_free(FHandle);
  inherited;
end;

function TDbSpecs.FormatVersion: Cardinal;
begin
  Check(dbspec_specs_format_version(FHandle, @Result));
end;

function TDbSpecs.EngineIdsJson: string;
var
  P: PAnsiChar;
begin
  Check(dbspec_specs_engine_ids_json(FHandle, @P));
  Result := TakeString(P);
end;

function TDbSpecs.DetectionQueries(const Protocol: string): TDbDetectionQueryArray;
var
  U: UTF8String;
  Count, I: dbspec_size_t;
  P: PAnsiChar;
begin
  Result := nil;
  U := ToUtf8(Protocol);
  Check(dbspec_detection_query_count(FHandle, PAnsiChar(U), @Count));
  SetLength(Result, Count);
  if Count = 0 then
    Exit;
  for I := 0 to Count - 1 do
  begin
    Check(dbspec_detection_query(FHandle, PAnsiChar(U), I, @P));
    Result[I].IsHandshake := P = nil;
    Result[I].Sql := FromUtf8(P);
  end;
end;

function TDbSpecs.Detect(const Protocol: string; const Answers: array of TDbValue): TDbDetected;
var
  U: UTF8String;
  A: TNativeStrings;
  I: Integer;
  D: DbspecDetected;
begin
  U := ToUtf8(Protocol);
  A.Strings := nil;
  A.Items := nil;
  for I := 0 to High(Answers) do
    AddString(A, Answers[I].Value, Answers[I].IsNull);
  Check(dbspec_detect(FHandle, PAnsiChar(U), A.Ptr, Length(A.Items), @D));
  Result.Engine := FromUtf8(D.engine);
  Result.Major := D.major;
  Result.Minor := D.minor;
  Result.Patch := D.patch;
end;

function TDbSpecs.NewProfile(const Engine: string; Major, Minor, Patch: Cardinal): TDbProfile;
begin
  Result := TDbProfile.Create(Self, Engine, Major, Minor, Patch);
end;

{ TDbProfile }

constructor TDbProfile.Create(Specs: TDbSpecs; const Engine: string; Major, Minor, Patch: Cardinal);
var
  U: UTF8String;
begin
  inherited Create;
  U := ToUtf8(Engine);
  Check(dbspec_profile_new(Specs.Handle, PAnsiChar(U), Major, Minor, Patch, @FHandle));
end;

constructor TDbProfile.CreateFromHandle(AHandle: Pointer);
begin
  inherited Create;
  FHandle := AHandle;
end;

destructor TDbProfile.Destroy;
begin
  if FHandle <> nil then
    dbspec_profile_free(FHandle);
  inherited;
end;

function TDbProfile.WithSetting(const Name, Value: string): TDbProfile;
var
  N, V: UTF8String;
  H: Pointer;
begin
  N := ToUtf8(Name);
  V := ToUtf8(Value);
  Check(dbspec_profile_with_setting(FHandle, PAnsiChar(N), PAnsiChar(V), @H));
  Result := TDbProfile.CreateFromHandle(H);
end;

function TDbProfile.Capability(const Id: string): TDbSupport;
var
  U: UTF8String;
  V: DbspecSupport;
begin
  U := ToUtf8(Id);
  Check(dbspec_profile_capability(FHandle, PAnsiChar(U), @V));
  Result := ToSupport(V);
end;

function TDbProfile.Keyword(const Word: string): TDbKeyword;
var
  U: UTF8String;
  V: DbspecKeyword;
begin
  U := ToUtf8(Word);
  Check(dbspec_profile_keyword(FHandle, PAnsiChar(U), @V));
  Result := ToKeyword(V);
end;

function TDbProfile.Json: string;
var
  P: PAnsiChar;
begin
  Check(dbspec_profile_json(FHandle, @P));
  Result := TakeString(P);
end;

function TDbProfile.Tokens(const Sql: string): TDbTokenArray;
var
  U: UTF8String;
  List: PDbspecTokenList;
  I, N: dbspec_size_t;
  T: DbspecToken;
  X: TDbIndexer;
begin
  Result := nil;
  U := ToUtf8(Sql);
  InitIndexer(X, U);
  Check(dbspec_profile_tokens(FHandle, SqlPtr(U), Length(U), @List));
  try
    N := dbspec_token_list_len(List);
    SetLength(Result, N);
    if N = 0 then
      Exit;
    for I := 0 to N - 1 do
    begin
      Check(dbspec_token_list_get(List, I, @T));
      Result[I].Kind := ToTokenKind(T.kind);
      Result[I].StartByte := T.start;
      Result[I].EndByte := T.end_;
      Result[I].StartIndex := IndexOf(X, T.start);
      Result[I].EndIndex := IndexOf(X, T.end_);
      Result[I].Text := FromUtf8(PAnsiChar(U) + T.start, T.end_ - T.start);
      Result[I].Sub := FromUtf8(T.sub);
      Result[I].Unterminated := T.unterminated;
      Result[I].HasVersion := T.has_version;
      Result[I].Major := T.major;
      Result[I].Minor := T.minor;
      Result[I].Patch := T.patch;
      Result[I].Terminator := FromUtf8(T.terminator);
      Result[I].HasCount := T.has_count;
      Result[I].Count := T.count;
    end;
  finally
    dbspec_token_list_free(List);
  end;
end;

function SplitFlags(Options: TDbSplitOptions): Cardinal;
begin
  Result := 0;
  if soWholeExecutableComments in Options then
    Result := Result or DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS;
end;

function TDbProfile.Split(const Sql: string; const Terminator: string; Options: TDbSplitOptions): TDbUnitArray;
var
  U, Term: UTF8String;
  List: PDbspecUnitList;
  I, N, K: dbspec_size_t;
  S: DbspecUnit;
  Info: DbspecUnitInfo;
  Setting: PAnsiChar;
  X: TDbIndexer;
begin
  Result := nil;
  U := ToUtf8(Sql);
  Term := ToUtf8(Terminator);
  InitIndexer(X, U);
  Check(dbspec_profile_split_with(FHandle, SqlPtr(U), Length(U), TerminatorPtr(Term), SplitFlags(Options), @List));
  try
    N := dbspec_unit_list_len(List);
    SetLength(Result, N);
    if N = 0 then
      Exit;
    for I := 0 to N - 1 do
    begin
      Check(dbspec_unit_list_get(List, I, @S));
      Result[I].Kind := ToUnitKind(S.kind);
      Result[I].StartByte := S.start;
      Result[I].EndByte := S.end_;
      Result[I].StartIndex := IndexOf(X, S.start);
      Result[I].EndIndex := IndexOf(X, S.end_);
      Result[I].Sql := FromUtf8(PAnsiChar(U) + S.start, S.end_ - S.start);
      Result[I].HasRepeat := S.has_repeat;
      Result[I].Repeats := S.repeat_;
      Check(dbspec_unit_list_info(List, I, @Info));
      Result[I].Complete := Info.complete;
      Result[I].Terminator := FromUtf8(Info.terminator);
      SetLength(Result[I].ChangesSetting, Info.changes_setting_count);
      if Info.changes_setting_count > 0 then
        for K := 0 to Info.changes_setting_count - 1 do
        begin
          Check(dbspec_unit_list_changed_setting(List, I, K, @Setting));
          Result[I].ChangesSetting[K] := FromUtf8(Setting);
        end;
    end;
  finally
    dbspec_unit_list_free(List);
  end;
end;

function TDbProfile.UnitAt(const Sql: string; Index: NativeUInt; const Terminator: string;
  Options: TDbSplitOptions): Integer;
var
  U, Term: UTF8String;
  List: PDbspecUnitList;
  Found: dbspec_size_t;
  Status: DbspecStatus;
begin
  U := ToUtf8(Sql);
  Term := ToUtf8(Terminator);
  Check(dbspec_profile_split_with(FHandle, SqlPtr(U), Length(U), TerminatorPtr(Term), SplitFlags(Options), @List));
  try
    // the byte offset of the first Index string units
    Status := dbspec_unit_list_find(List, Length(ToUtf8(Copy(Sql, 1, Index))), @Found);
    if Status = DBSPEC_STATUS_NOT_FOUND then
      Exit(-1);
    Check(Status);
    Result := Found;
  finally
    dbspec_unit_list_free(List);
  end;
end;

function TDbProfile.Highlight(const Sql: string; const Terminator: string): TDbClassifiedTokenArray;
var
  U, Term: UTF8String;
  List: PDbspecHighlightList;
  I, N: dbspec_size_t;
  T: DbspecClassifiedToken;
  X: TDbIndexer;
begin
  Result := nil;
  U := ToUtf8(Sql);
  Term := ToUtf8(Terminator);
  InitIndexer(X, U);
  Check(dbspec_profile_highlight(FHandle, SqlPtr(U), Length(U), TerminatorPtr(Term), @List));
  try
    N := dbspec_highlight_list_len(List);
    SetLength(Result, N);
    if N = 0 then
      Exit;
    for I := 0 to N - 1 do
    begin
      Check(dbspec_highlight_list_get(List, I, @T));
      Result[I].TokenClass := ToTokenClass(T.token_class);
      Result[I].Kind := ToTokenKind(T.kind);
      Result[I].StartByte := T.start;
      Result[I].EndByte := T.end_;
      Result[I].StartIndex := IndexOf(X, T.start);
      Result[I].EndIndex := IndexOf(X, T.end_);
      Result[I].Text := FromUtf8(PAnsiChar(U) + T.start, T.end_ - T.start);
    end;
  finally
    dbspec_highlight_list_free(List);
  end;
end;

function TDbProfile.LocateError(const Sql: string; const Error: TDbServerError): TDbErrorLocation;
var
  U, Code, Message: UTF8String;
  E: DbspecServerError;
  L: DbspecErrorLocation;
  X: TDbIndexer;
begin
  U := ToUtf8(Sql);
  Code := ToUtf8(Error.Code);
  Message := ToUtf8(Error.Message);
  E := NativeError(Error, Code, Message);
  Check(dbspec_profile_locate_error(FHandle, SqlPtr(U), Length(U), @E, @L));
  InitIndexer(X, U);
  Result.Located := L.located;
  Result.StartByte := L.start;
  Result.EndByte := L.end_;
  Result.StartIndex := IndexOf(X, L.start);
  Result.EndIndex := IndexOf(X, L.end_);
  Result.Hint := L.hint;
end;

function TDbProfile.ErrorInfo(const Error: TDbServerError): TDbErrorInfo;
var
  Code, Message: UTF8String;
  E: DbspecServerError;
  Info: PDbspecErrorInfo;
  D: DbspecErrorDetails;
begin
  Code := ToUtf8(Error.Code);
  Message := ToUtf8(Error.Message);
  E := NativeError(Error, Code, Message);
  Check(dbspec_profile_error_info(FHandle, @E, @Info));
  try
    Check(dbspec_error_info_get(Info, @D));
    Result.ErrorClass := FromUtf8(D.error_class);
    Result.Retry := TDbRetry(ToRange(D.retry, Ord(High(TDbRetry)), 'retry'));
    Result.Name := FromUtf8(D.name);
    Result.SqlState := FromUtf8(D.sqlstate);
    Result.Kind := FromUtf8(D.kind);
    Result.HasSeverity := D.has_severity;
    Result.Severity := D.severity;
  finally
    dbspec_error_info_free(Info);
  end;
end;

function TDbProfile.Classify(const Sql: string): TDbStatementInfoArray;
var
  U: UTF8String;
  List: PDbspecStatementInfoList;
  I, N: dbspec_size_t;
  S: DbspecStatementInfo;
  X: TDbIndexer;
begin
  Result := nil;
  U := ToUtf8(Sql);
  InitIndexer(X, U);
  Check(dbspec_profile_classify(FHandle, SqlPtr(U), Length(U), @List));
  try
    N := dbspec_statement_info_list_len(List);
    SetLength(Result, N);
    if N = 0 then
      Exit;
    for I := 0 to N - 1 do
    begin
      Check(dbspec_statement_info_list_get(List, I, @S));
      Result[I].StatementClass := FromUtf8(S.statement_class);
      Result[I].StartByte := S.start;
      Result[I].EndByte := S.end_;
      Result[I].StartIndex := IndexOf(X, S.start);
      Result[I].EndIndex := IndexOf(X, S.end_);
      Result[I].Rows := TDbStatementRows(ToRange(S.rows, Ord(High(TDbStatementRows)), 'rows'));
      Result[I].Writes := TDbStatementWrites(ToRange(S.writes, Ord(High(TDbStatementWrites)), 'writes'));
      Result[I].Transaction := TDbStatementTransaction(
        ToRange(S.transaction, Ord(High(TDbStatementTransaction)), 'transaction'));
      Result[I].ChangesSchema := S.changes_schema;
      Result[I].ChangesSettings := S.changes_settings;
      Result[I].ChangesTransaction := S.changes_transaction;
    end;
  finally
    dbspec_statement_info_list_free(List);
  end;
end;

function TDbProfile.ClassifyJson(const Sql: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_classify_json(FHandle, SqlPtr(U), Length(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.Complete(const Sql: string; Index: NativeUInt): TDbCompletion;
type
  TTextGetter = function(completion: PDbspecCompletion; index: dbspec_size_t; k: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
var
  U: UTF8String;
  C: PDbspecCompletion;

  function Texts(Getter: TTextGetter; At, Count: dbspec_size_t): TDbStringArray;
  var
    K: Integer;
    P: PAnsiChar;
  begin
    Result := nil;
    SetLength(Result, Count);
    for K := 0 to High(Result) do
    begin
      Check(Getter(C, At, K, @P));
      Result[K] := FromUtf8(P);
    end;
  end;

  function ToRelation(const R: DbspecRelation): TDbRelation;
  begin
    Result.Name := FromUtf8(R.name);
    Result.Alias := FromUtf8(R.alias);
    Result.Kind := TDbRelationKind(ToRange(R.kind, Ord(High(TDbRelationKind)), 'relation kind'));
    Result.HasColumns := R.has_columns;
    Result.Columns := nil;
  end;

  function ToCall(Name: PAnsiChar; HasArgument: Boolean; Argument: dbspec_size_t): TDbCall;
  begin
    Result.FunctionName := FromUtf8(Name);
    Result.Argument := -1;
    if HasArgument then
      Result.Argument := Argument;
  end;

var
  Info: DbspecCompletionInfo;
  R: DbspecRelation;
  P: DbspecParameter;
  O: DbspecCall;
  X: TDbIndexer;
  S: TDbSlot;
  I: Integer;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_complete(FHandle, SqlPtr(U), Length(U), Length(ToUtf8(Copy(Sql, 1, Index))), @C));
  try
    Check(dbspec_completion_get(C, @Info));
    Result.Slots := [];
    for S := Low(TDbSlot) to High(TDbSlot) do
      if Info.slots and (UInt32(1) shl Ord(S)) <> 0 then
        Include(Result.Slots, S);
    InitIndexer(X, U);
    Result.StartByte := Info.replace_start;
    Result.EndByte := Info.replace_end;
    Result.StartIndex := IndexOf(X, Info.replace_start);
    Result.EndIndex := IndexOf(X, Info.replace_end);
    Result.Qualifier := FromUtf8(Info.qualifier);
    Result.QualifierRelation := -1;
    if Info.has_qualifier_relation then
      Result.QualifierRelation := Info.qualifier_relation;
    Result.Call := ToCall(Info.function_, Info.has_argument, Info.argument);
    Result.Relations := nil;
    SetLength(Result.Relations, Info.relation_count);
    for I := 0 to High(Result.Relations) do
    begin
      Check(dbspec_completion_relation(C, I, @R));
      Result.Relations[I] := ToRelation(R);
      Result.Relations[I].Columns := Texts(dbspec_completion_relation_column, I, R.column_count);
    end;
    Result.Ctes := nil;
    SetLength(Result.Ctes, Info.cte_count);
    for I := 0 to High(Result.Ctes) do
    begin
      Check(dbspec_completion_cte(C, I, @R));
      Result.Ctes[I] := ToRelation(R);
      Result.Ctes[I].Columns := Texts(dbspec_completion_cte_column, I, R.column_count);
    end;
    Result.Parameters := nil;
    SetLength(Result.Parameters, Info.parameter_count);
    for I := 0 to High(Result.Parameters) do
    begin
      Check(dbspec_completion_parameter(C, I, @P));
      Result.Parameters[I].Name := FromUtf8(P.name);
      Result.Parameters[I].Slot := TDbParameterSlot(ToRange(P.slot, Ord(High(TDbParameterSlot)), 'parameter slot'));
      Result.Parameters[I].Values := Texts(dbspec_completion_parameter_value, I, P.value_count);
    end;
    Result.OuterCalls := nil;
    SetLength(Result.OuterCalls, Info.outer_call_count);
    for I := 0 to High(Result.OuterCalls) do
    begin
      Check(dbspec_completion_outer_call(C, I, @O));
      Result.OuterCalls[I] := ToCall(O.function_, O.has_argument, O.argument);
    end;
  finally
    dbspec_completion_free(C);
  end;
end;

function TDbProfile.CompleteJson(const Sql: string; Index: NativeUInt): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_complete_json(FHandle, SqlPtr(U), Length(U), Length(ToUtf8(Copy(Sql, 1, Index))), @P));
  Result := TakeString(P);
end;

function TDbProfile.Functions: TDbFunctionInfoArray;
var
  List: PDbspecFunctionList;
  F: DbspecFunction;
  K: TDbFunctionKind;
  I: Integer;
begin
  Result := nil;
  Check(dbspec_profile_functions(FHandle, @List));
  try
    SetLength(Result, dbspec_function_list_len(List));
    for I := 0 to High(Result) do
    begin
      Check(dbspec_function_list_get(List, I, @F));
      Result[I].Name := FromUtf8(F.name);
      Result[I].Kinds := [];
      for K := Low(TDbFunctionKind) to High(TDbFunctionKind) do
        if F.kinds and (UInt32(1) shl Ord(K)) <> 0 then
          Include(Result[I].Kinds, K);
      Result[I].Construct := F.construct;
      Result[I].Parens := TDbFunctionParens(ToRange(F.parens, Ord(High(TDbFunctionParens)), 'parens'));
      Result[I].Description := FromUtf8(F.description);
      Result[I].Docs := FromUtf8(F.docs);
    end;
  finally
    dbspec_function_list_free(List);
  end;
end;

function TDbProfile.FunctionsJson(const Name: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Name);
  Check(dbspec_profile_functions_json(FHandle, TerminatorPtr(U), @P));  // nil for ''
  Result := TakeString(P);
end;

function TDbProfile.Types: TDbTypeInfoArray;
var
  List: PDbspecTypeList;
  T: DbspecType;
  I: Integer;
begin
  Result := nil;
  Check(dbspec_profile_types(FHandle, @List));
  try
    SetLength(Result, dbspec_type_list_len(List));
    for I := 0 to High(Result) do
    begin
      Check(dbspec_type_list_get(List, I, @T));
      Result[I].Name := FromUtf8(T.name);
      Result[I].TypeName := FromUtf8(T.type_name);
      Result[I].Category := FromUtf8(T.category);
      Result[I].Column := T.column;
      Result[I].Cast := T.cast;
      Result[I].Description := FromUtf8(T.description);
      Result[I].Docs := FromUtf8(T.docs);
    end;
  finally
    dbspec_type_list_free(List);
  end;
end;

function TDbProfile.TypesJson: string;
var
  P: PAnsiChar;
begin
  Check(dbspec_profile_types_json(FHandle, @P));
  Result := TakeString(P);
end;

function TDbProfile.HighlightJson(const Sql: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_highlight_json(FHandle, SqlPtr(U), Length(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.TokensJson(const Sql: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_tokens_json(FHandle, SqlPtr(U), Length(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.SplitJson(const Sql: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Sql);
  Check(dbspec_profile_split_json(FHandle, SqlPtr(U), Length(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.QuoteIdentifier(const Name: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Name);
  Check(dbspec_profile_quote_identifier(FHandle, SqlPtr(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.QuoteString(const Value: string): string;
var
  U: UTF8String;
  P: PAnsiChar;
begin
  U := ToUtf8(Value);
  Check(dbspec_profile_quote_string(FHandle, SqlPtr(U), @P));
  Result := TakeString(P);
end;

function TDbProfile.TryQuery(const Id: string; out AQuery: TDbQuery): Boolean;
var
  U: UTF8String;
  H: Pointer;
  S: DbspecStatus;
begin
  AQuery := nil;
  U := ToUtf8(Id);
  S := dbspec_profile_query(FHandle, PAnsiChar(U), @H);
  if S = DBSPEC_STATUS_NO_VARIANT then
    Exit(False);
  Check(S);
  AQuery := TDbQuery.Create;
  AQuery.FHandle := H;
  Result := True;
end;

function TDbProfile.Query(const Id: string): TDbQuery;
var
  U: UTF8String;
begin
  U := ToUtf8(Id);
  Result := TDbQuery.Create;
  try
    Check(dbspec_profile_query(FHandle, PAnsiChar(U), @Result.FHandle));
  except
    Result.Free;
    raise;
  end;
end;

function TDbProfile.TryOperation(const Id: string; out AOperation: TDbOperation): Boolean;
var
  U: UTF8String;
  H: Pointer;
  S: DbspecStatus;
begin
  AOperation := nil;
  U := ToUtf8(Id);
  S := dbspec_profile_operation(FHandle, PAnsiChar(U), @H);
  if S = DBSPEC_STATUS_NO_VARIANT then
    Exit(False);
  Check(S);
  AOperation := TDbOperation.Create;
  AOperation.FHandle := H;
  Result := True;
end;

function TDbProfile.Operation(const Id: string): TDbOperation;
var
  U: UTF8String;
begin
  U := ToUtf8(Id);
  Result := TDbOperation.Create;
  try
    Check(dbspec_profile_operation(FHandle, PAnsiChar(U), @Result.FHandle));
  except
    Result.Free;
    raise;
  end;
end;

{ TDbQuery }

destructor TDbQuery.Destroy;
begin
  if FHandle <> nil then
    dbspec_query_free(FHandle);
  inherited;
end;

function TDbQuery.InfoJson: string;
var
  P: PAnsiChar;
begin
  Check(dbspec_query_info_json(FHandle, @P));
  Result := TakeString(P);
end;

function TDbQuery.Bind(const Params: array of TDbParam; Kind: TDbPlaceholderKind;
  const Text: string): TDbBoundQuery;
var
  NP: TNativeParams;
  T: UTF8String;
  B: PDbspecBoundQuery;
  I, N: dbspec_size_t;
begin
  Result.ParamNames := nil;
  NP := NativeParams(Params);
  T := ToUtf8(Text);
  Check(dbspec_query_bind(FHandle, NP.Ptr, Length(NP.Items), Ord(Kind), SqlPtr(T), @B));
  try
    Result.Sql := FromUtf8(dbspec_bound_query_sql(B));
    N := dbspec_bound_query_param_count(B);
    SetLength(Result.ParamNames, N);
    if N > 0 then
      for I := 0 to N - 1 do
        Result.ParamNames[I] := FromUtf8(dbspec_bound_query_param_name(B, I));
  finally
    dbspec_bound_query_free(B);
  end;
end;

function TDbQuery.RenderJson(const Params: array of TDbParam): string;
var
  NP: TNativeParams;
  P: PAnsiChar;
begin
  NP := NativeParams(Params);
  Check(dbspec_query_render_json(FHandle, NP.Ptr, Length(NP.Items), @P));
  Result := TakeString(P);
end;

function TDbQuery.Transform(const Params: array of TDbParam; const Columns: array of string;
  const Rows: TDbValueRows): TDbRows;
var
  NP: TNativeParams;
  Cols, Cells: TNativeStrings;
  I, J: Integer;
  R: PDbspecRows;
  NR, NC, RI, CI: dbspec_size_t;
  C: DbspecCell;
begin
  Result.Columns := nil;
  Result.Rows := nil;
  NP := NativeParams(Params);
  Cols.Strings := nil;
  Cols.Items := nil;
  Cells.Strings := nil;
  Cells.Items := nil;
  for I := 0 to High(Columns) do
    AddString(Cols, Columns[I], False);
  for I := 0 to High(Rows) do
  begin
    if Length(Rows[I]) <> Length(Columns) then
      raise EDbSpecError.CreateStatus(DBSPEC_STATUS_INVALID_ARGUMENT,
        Format('row %d has %d cells for %d columns', [I, Length(Rows[I]), Length(Columns)]));
    for J := 0 to High(Rows[I]) do
      AddString(Cells, Rows[I][J].Value, Rows[I][J].IsNull);
  end;
  Check(dbspec_query_transform(FHandle, NP.Ptr, Length(NP.Items), Cols.Ptr, Length(Cols.Items), Cells.Ptr,
    Length(Rows), @R));
  try
    NC := dbspec_rows_column_count(R);
    NR := dbspec_rows_len(R);
    SetLength(Result.Columns, NC);
    SetLength(Result.Rows, NR);
    if NC = 0 then
      Exit;
    for CI := 0 to NC - 1 do
      Result.Columns[CI] := FromUtf8(dbspec_rows_column_name(R, CI));
    if NR = 0 then
      Exit;
    for RI := 0 to NR - 1 do
    begin
      SetLength(Result.Rows[RI], NC);
      for CI := 0 to NC - 1 do
      begin
        Check(dbspec_rows_get(R, RI, CI, @C));
        Result.Rows[RI][CI].Kind := ToCellKind(C.kind);
        Result.Rows[RI][CI].Text := FromUtf8(C.text);
        Result.Rows[RI][CI].Int := C.integer;
        Result.Rows[RI][CI].Bool := C.boolean;
      end;
    end;
  finally
    dbspec_rows_free(R);
  end;
end;

function TDbQuery.TransformJson(const Params: array of TDbParam; const RawRowsJson: string): string;
var
  NP: TNativeParams;
  U: UTF8String;
  P: PAnsiChar;
begin
  NP := NativeParams(Params);
  U := ToUtf8(RawRowsJson);
  Check(dbspec_query_transform_json(FHandle, NP.Ptr, Length(NP.Items), SqlPtr(U), @P));
  Result := TakeString(P);
end;

{ TDbOperation }

destructor TDbOperation.Destroy;
begin
  if FHandle <> nil then
    dbspec_operation_free(FHandle);
  inherited;
end;

function TDbOperation.Status: TDbSupport;
var
  V: DbspecSupport;
begin
  Check(dbspec_operation_status(FHandle, @V));
  Result := ToSupport(V);
end;

function TDbOperation.Method: TDbOperationMethod;
var
  V: DbspecOperationMethod;
begin
  Check(dbspec_operation_method(FHandle, @V));
  Result := ToMethod(V);
end;

function TDbOperation.InfoJson: string;
var
  P: PAnsiChar;
begin
  Check(dbspec_operation_info_json(FHandle, @P));
  Result := TakeString(P);
end;

function TDbOperation.Render(const Params: array of TDbParam): TDbStringArray;
var
  NP: TNativeParams;
  L: PDbspecStatementList;
  I, N: dbspec_size_t;
begin
  Result := nil;
  NP := NativeParams(Params);
  Check(dbspec_operation_render(FHandle, NP.Ptr, Length(NP.Items), @L));
  try
    N := dbspec_statement_list_len(L);
    SetLength(Result, N);
    if N > 0 then
      for I := 0 to N - 1 do
        Result[I] := FromUtf8(dbspec_statement_list_get(L, I));
  finally
    dbspec_statement_list_free(L);
  end;
end;

function TDbOperation.RenderJson(const Params: array of TDbParam): string;
var
  NP: TNativeParams;
  P: PAnsiChar;
begin
  NP := NativeParams(Params);
  Check(dbspec_operation_render_json(FHandle, NP.Ptr, Length(NP.Items), @P));
  Result := TakeString(P);
end;

end.
