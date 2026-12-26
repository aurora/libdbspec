{ libdbspec Pascal binding - public types and exceptions of the object API (unit DbSpec).
  SPDX-License-Identifier: MPL-2.0

  Enumerations have the ordinal values of the C ABI. Records are copies with managed strings: the object API
  frees native memory before it returns, so callers never handle it. }
unit DbSpec.Types;

{$I DbSpec.Compat.inc}

interface

uses
  SysUtils;

type
  TDbStringArray = array of string;

  { Support of a capability. dsUnknown means database-specs has not researched it, never unsupported. }
  TDbSupport = (dsUnknown, dsSupported, dsPartial, dsUnsupported);

  { What a word is for a server. }
  TDbKeyword = (
    dkUnknown,      // no keyword list applies to this server's version
    dkReserved,     // fails as an unquoted name
    dkNonReserved,  // a keyword that may be used as a name
    dkNotKeyword,   // not a keyword (the list is complete)
    dkNotReserved   // not reserved; whether it is a keyword is unknown
  );

  TDbTokenKind = (
    tkWhitespace, tkComment, tkExecutableOpen, tkExecutableClose, tkString, tkIdentifier, tkWord, tkNumber,
    tkParameter, tkVariable, tkOperator, tkPunctuation, tkTerminator, tkDelimiterCommand, tkBatchSeparator,
    tkClientCommand
  );

  TDbUnitKind = (ukStatement, ukBatch, ukClientCommand);

  { The class of a token for highlighting; TokenClassName gives database-specs' name (keyword.reserved, ...). }
  TDbTokenClass = (
    tcKeywordReserved, tcKeywordNonreserved, tcType, tcFunction, tcIdentifier, tcIdentifierQuoted, tcString,
    tcNumber, tcCommentLine, tcCommentBlock, tcCommentHint, tcCommentExecutable, tcOperator, tcPunctuation,
    tcParameter, tcVariable, tcClientCommand, tcUnterminated, tcUnknown
  );

  { How a driver writes placeholders: pkPositional '?', pkNumbered '$1', pkNamed ':name'. }
  TDbPlaceholderKind = (pkPositional, pkNumbered, pkNamed);

  TDbCellKind = (ckNull, ckText, ckInteger, ckBoolean);

  { omTemplate: one statement; omEmulated: several (e.g. a table rebuild); omProtocol: a client library call, no
    SQL. }
  TDbOperationMethod = (omTemplate, omEmulated, omProtocol);

  { A parameter of a query or an operation. Booleans of operations are 'true' / 'false', of queries '1' / '0';
    '' is not set. }
  TDbParam = record
    Name: string;
    Value: string;
  end;
  TDbParamArray = array of TDbParam;

  { A detected server. Engine is '' if no engine of the protocol matched. }
  TDbDetected = record
    Engine: string;
    Major, Minor, Patch: Cardinal;
    function Found: Boolean;
  end;

  { Offsets: StartByte..EndByte are bytes of the input's UTF-8; StartIndex..EndIndex the same range in the input
    string's own unit (0-based; bytes where string is UTF-8, UTF-16 code units otherwise), for an editor. }

  { A token: bytes StartByte..EndByte of the input's UTF-8, and those bytes as Text. }
  TDbToken = record
    Kind: TDbTokenKind;
    StartByte, EndByte: NativeUInt;
    StartIndex, EndIndex: NativeUInt;
    Text: string;
    Sub: string;             // 'national', 'line', 'hex', ... or ''
    Unterminated: Boolean;   // a quote or comment that runs to the end of the input
    HasVersion: Boolean;     // tkExecutableOpen with a version gate
    Major, Minor, Patch: Cardinal;
    Terminator: string;      // tkDelimiterCommand: the new terminator
    HasCount: Boolean;       // tkBatchSeparator with a repeat count
    Count: UInt64;
  end;
  TDbTokenArray = array of TDbToken;

  { A unit to send: bytes StartByte..EndByte of the input (without the terminator), and those bytes as Sql. }
  TDbUnit = record
    Kind: TDbUnitKind;       // ukClientCommand: the client's own command (\G, source), never sent
    StartByte, EndByte: NativeUInt;
    StartIndex, EndIndex: NativeUInt;
    Sql: string;
    HasRepeat: Boolean;      // a batch the separator repeats (GO 3): send it Repeats times
    Repeats: UInt64;
    Complete: Boolean;       // False only for an unfinished last unit (open block, string or comment)
    ChangesSetting: TDbStringArray; // settings it changes (sql_mode): read them back, WithSetting for the rest
    Terminator: string;      // in effect at its start: pass it to Split / Highlight to start again from here
  end;
  TDbUnitArray = array of TDbUnit;

  { A token with its class for highlighting (no whitespace tokens). }
  TDbClassifiedToken = record
    TokenClass: TDbTokenClass;
    Kind: TDbTokenKind;
    StartByte, EndByte: NativeUInt;
    StartIndex, EndIndex: NativeUInt;
    Text: string;
  end;
  TDbClassifiedTokenArray = array of TDbClassifiedToken;

  { A query with the placeholders in the driver's style; ParamNames in the order the driver takes the values. }
  TDbBoundQuery = record
    Sql: string;
    ParamNames: TDbStringArray;
  end;

  { A text value that may be NULL: a raw cell for TDbQuery.Transform (SQL NULL), an answer for TDbSpecs.Detect
    (the query failed). }
  TDbValue = record
    Value: string;
    IsNull: Boolean;
  end;
  TDbValueArray = array of TDbValue;
  TDbValueRows = array of TDbValueArray;

  { A query detection needs: Sql to run (answer: the first column of the first row as text), or, if
    IsHandshake, the version text the server sent when the connection was opened. }
  TDbDetectionQuery = record
    Sql: string;
    IsHandshake: Boolean;
  end;
  TDbDetectionQueryArray = array of TDbDetectionQuery;

  { A transformed cell. }
  TDbCell = record
    Kind: TDbCellKind;
    Text: string;            // ckText
    Int: Int64;              // ckInteger
    Bool: Boolean;           // ckBoolean
  end;
  TDbRow = array of TDbCell;

  { Transformed rows: the contract's columns, then the variant's extra columns. }
  TDbRows = record
    Columns: TDbStringArray;
    Rows: array of TDbRow;
  end;

  { A failed call. Status is a DBSPEC_STATUS_* value (DbSpec.Native); Message comes from the library. }
  EDbSpecError = class(Exception)
  private
    FStatus: Integer;
  public
    constructor CreateStatus(AStatus: Integer; const AMessage: string);
    property Status: Integer read FStatus;
  end;

  { The native library could not be loaded, lacks an export, or has an incompatible ABI version. }
  EDbSpecLibraryError = class(EDbSpecError);

function DbParam(const Name, Value: string): TDbParam;
function DbValue(const Value: string): TDbValue;
function DbNull: TDbValue;

implementation

function TDbDetected.Found: Boolean;
begin
  Result := Engine <> '';
end;

constructor EDbSpecError.CreateStatus(AStatus: Integer; const AMessage: string);
begin
  inherited Create(AMessage);
  FStatus := AStatus;
end;

function DbParam(const Name, Value: string): TDbParam;
begin
  Result.Name := Name;
  Result.Value := Value;
end;

function DbValue(const Value: string): TDbValue;
begin
  Result.Value := Value;
  Result.IsNull := False;
end;

function DbNull: TDbValue;
begin
  Result.Value := '';
  Result.IsNull := True;
end;

end.
