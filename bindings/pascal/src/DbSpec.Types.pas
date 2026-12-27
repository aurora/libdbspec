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

  { How to split. soWholeExecutableComments: a terminator inside an open executable comment ends no unit, so
    /*!50003 CREATE PROCEDURE ... END */ is sent whole; without it the comment is cut, as the vendors' clients do. }
  TDbSplitOption = (soWholeExecutableComments);
  TDbSplitOptions = set of TDbSplitOption;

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

  { An error as the server or the client library reported it: start with DbServerError(Code, Message), then set what
    the protocol gives besides. }
  TDbServerError = record
    Code: string;            // the number ('1064') or the SQLSTATE (PostgreSQL); '' if unknown
    Message: string;         // as the server sent it, nothing a driver adds
    HasPosition: Boolean;    // PostgreSQL's position: 1-based, in characters
    Position: Cardinal;
    HasLine: Boolean;        // SQL Server's line; leave it out for an error from a procedure
    Line: Cardinal;
    HasSeverity: Boolean;    // SQL Server's severity
    Severity: Cardinal;
  end;

  { Where in the statement an error is. Located False: unknown. An empty range is the end of the statement. }
  TDbErrorLocation = record
    Located: Boolean;
    StartByte, EndByte: NativeUInt;
    StartIndex, EndIndex: NativeUInt;
    Hint: Boolean;           // only a name the message mentions, not a position the server sent
  end;

  TDbRetry = (drNone, drStatement, drTransaction);

  { What an error is. ErrorClass: 'deadlock', 'duplicate-key', 'connection-lost', 'syntax', ..., 'other'
    (database-specs README, "Error catalogue and classes"). }
  TDbErrorInfo = record
    ErrorClass: string;
    Retry: TDbRetry;         // what to repeat for a retry to succeed
    Name: string;            // 'ER_DUP_ENTRY', 'unique_violation' or ''
    SqlState: string;
    Kind: string;            // 'client', 'warning', 'success' or '' for a server error
    HasSeverity: Boolean;
    Severity: Cardinal;
  end;

  { The facts of a statement; the Unknown values only for an unknown statement. }
  TDbStatementRows = (srUnknown, srNo, srYes, srDepends);
  TDbStatementWrites = (swUnknown, swNo, swData, swSchema, swDepends);
  TDbStatementTransaction = (stUnknown, stTransactional, stNonTransactional, stImplicitCommit, stNotAllowed,
    stControl, stDepends);

  { A statement of a unit: what it is and what to know before sending it. }
  TDbStatementInfo = record
    StatementClass: string;  // 'dml.select', 'ddl.create-table', ...; '' for an unknown statement
    StartByte, EndByte: NativeUInt;
    StartIndex, EndIndex: NativeUInt;
    Rows: TDbStatementRows;
    Writes: TDbStatementWrites;
    Transaction: TDbStatementTransaction;
    ChangesSchema: Boolean;      // USE
    ChangesSettings: Boolean;    // SET
    ChangesTransaction: Boolean; // BEGIN, COMMIT, SET autocommit
  end;
  TDbStatementInfoArray = array of TDbStatementInfo;

  { What fits at a cursor. slRelation: a schema, a table or a CTE; slNewName, slNewAlias: nothing to offer. }
  TDbSlot = (slColumn, slFunction, slKeyword, slType, slRelation, slTable, slSchema, slNewName, slNewAlias, slUnknown);
  TDbSlots = set of TDbSlot;

  TDbRelationKind = (rkTable, rkCte, rkDerived, rkFunction);

  { A relation in scope, or a CTE. }
  TDbRelation = record
    Name: string;            // as written, without quotes ('shop.orders'); '' for a derived table
    Alias: string;
    Kind: TDbRelationKind;
    HasColumns: Boolean;     // the statement names the columns; else ask the schema
    Columns: TDbStringArray;
  end;
  TDbRelationArray = array of TDbRelation;

  { A call around the cursor. }
  TDbCall = record
    FunctionName: string;    // '' if there is none
    Argument: Integer;       // from 0; -1 behind a keyword that separates arguments (CAST(x AS |)
  end;
  TDbCallArray = array of TDbCall;

  TDbParameterSlot = (psExpression, psType, psKeyword, psName, psList, psUnknown);

  { A parameter that may begin or go on at the cursor, of a call with its own syntax (TRIM, EXTRACT). }
  TDbCallParameter = record
    Name: string;
    Slot: TDbParameterSlot;
    Values: TDbStringArray;  // the words a psKeyword parameter takes
  end;
  TDbCallParameterArray = array of TDbCallParameter;

  { The answer of TDbProfile.Complete. }
  TDbCompletion = record
    Slots: TDbSlots;         // []: nothing to complete (inside a string, comment, number or variable)
    StartByte, EndByte: NativeUInt;   // what a choice replaces
    StartIndex, EndIndex: NativeUInt;
    Qualifier: string;       // the name before a '.' at the cursor
    QualifierRelation: Integer;       // its index in Relations; -1: a schema, unknown, or no qualifier
    Relations: TDbRelationArray;      // in scope
    Ctes: TDbRelationArray;  // of the statement: candidates for slRelation
    Call: TDbCall;           // the innermost call around the cursor
    OuterCalls: TDbCallArray;
    Parameters: TDbCallParameterArray;
  end;

  TDbFunctionKind = (fkScalar, fkAggregate, fkWindow, fkTable, fkProcedure);
  TDbFunctionKinds = set of TDbFunctionKind;
  TDbFunctionParens = (fpRequired, fpNone, fpOptional);

  { A built-in function, or a construct such as CAST. }
  TDbFunctionInfo = record
    Name: string;
    Kinds: TDbFunctionKinds;
    Construct: Boolean;
    Parens: TDbFunctionParens;        // fpNone: CURRENT_DATE
    Description: string;
    Docs: string;            // link to the vendor's documentation
  end;
  TDbFunctionInfoArray = array of TDbFunctionInfo;

  { A spelling of a data type. }
  TDbTypeInfo = record
    Name: string;            // 'INT4'
    TypeName: string;        // the type it spells: 'INTEGER'
    Category: string;        // 'integer', 'string', ...
    Column: Boolean;         // valid as a column type
    Cast: Boolean;           // valid in CAST; False too where the engine has no CAST
    Description: string;
    Docs: string;
  end;
  TDbTypeInfoArray = array of TDbTypeInfo;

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
