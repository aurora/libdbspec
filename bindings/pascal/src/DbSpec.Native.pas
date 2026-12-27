{ libdbspec Pascal binding - 1:1 translation of include/dbspec.h and a loader.
  SPDX-License-Identifier: MPL-2.0

  Names follow the C header so that a header change is easy to carry over; tests/pascal_binding.rs checks that
  every function of the header is declared here and that the ABI version matches. Applications normally use the
  object API (unit DbSpec) instead.

  All functions are resolved at run time: the program starts without the library and can report its absence.
  Call DbSpecLoad (or check DbSpecTryLoad) before calling a dbspec_* variable. }
unit DbSpec.Native;

{$I DbSpec.Compat.inc}

interface

uses
  SysUtils;

const
  { The ABI version this unit was written against (DBSPEC_ABI_VERSION_MAJOR / _MINOR in the header). }
  DBSPEC_ABI_VERSION_MAJOR = 0;
  DBSPEC_ABI_VERSION_MINOR = 11;

  { Default file name of the library. Override with DbSpecLibraryName or the DBSPEC_LIBRARY environment
    variable. }
{$IFDEF DBSPEC_WINDOWS}
  DBSPEC_DEFAULT_LIBRARY = 'dbspec.dll';
{$ELSE}
  {$IFDEF DBSPEC_MACOS}
  DBSPEC_DEFAULT_LIBRARY = 'libdbspec.dylib';
  {$ELSE}
  DBSPEC_DEFAULT_LIBRARY = 'libdbspec.so';
  {$ENDIF}
{$ENDIF}
  DBSPEC_LIBRARY_ENV_VAR = 'DBSPEC_LIBRARY';

  { DbspecStatus. New codes may be added; existing ones never change. }
  DBSPEC_STATUS_OK = 0;
  DBSPEC_STATUS_INVALID_ARGUMENT = 1;
  DBSPEC_STATUS_IO = 2;
  DBSPEC_STATUS_PARSE = 3;
  DBSPEC_STATUS_UNSUPPORTED_FORMAT = 4;
  DBSPEC_STATUS_NOT_FOUND = 5;
  DBSPEC_STATUS_NO_VARIANT = 6;
  DBSPEC_STATUS_INVALID_VALUE = 7;
  DBSPEC_STATUS_INTERNAL = 99;
  { Not a library status: EDbSpecLibraryError (loading failed). }
  DBSPEC_STATUS_LIBRARY = -1;

  { Flags of dbspec_profile_split_with }
  DBSPEC_SPLIT_WHOLE_EXECUTABLE_COMMENTS = 1;

  { DbspecSupport }
  DBSPEC_SUPPORT_UNKNOWN = 0;
  DBSPEC_SUPPORT_SUPPORTED = 1;
  DBSPEC_SUPPORT_PARTIAL = 2;
  DBSPEC_SUPPORT_UNSUPPORTED = 3;

  { DbspecKeyword }
  DBSPEC_KEYWORD_UNKNOWN = 0;
  DBSPEC_KEYWORD_RESERVED = 1;
  DBSPEC_KEYWORD_NONRESERVED = 2;
  DBSPEC_KEYWORD_NOT_KEYWORD = 3;
  DBSPEC_KEYWORD_NOT_RESERVED = 4;

  { DbspecTokenKind }
  DBSPEC_TOKEN_KIND_WHITESPACE = 0;
  DBSPEC_TOKEN_KIND_COMMENT = 1;
  DBSPEC_TOKEN_KIND_EXECUTABLE_OPEN = 2;
  DBSPEC_TOKEN_KIND_EXECUTABLE_CLOSE = 3;
  DBSPEC_TOKEN_KIND_STRING = 4;
  DBSPEC_TOKEN_KIND_IDENTIFIER = 5;
  DBSPEC_TOKEN_KIND_WORD = 6;
  DBSPEC_TOKEN_KIND_NUMBER = 7;
  DBSPEC_TOKEN_KIND_PARAMETER = 8;
  DBSPEC_TOKEN_KIND_VARIABLE = 9;
  DBSPEC_TOKEN_KIND_OPERATOR = 10;
  DBSPEC_TOKEN_KIND_PUNCTUATION = 11;
  DBSPEC_TOKEN_KIND_TERMINATOR = 12;
  DBSPEC_TOKEN_KIND_DELIMITER_COMMAND = 13;
  DBSPEC_TOKEN_KIND_BATCH_SEPARATOR = 14;
  DBSPEC_TOKEN_KIND_CLIENT_COMMAND = 15;

  { DbspecUnitKind }
  DBSPEC_UNIT_KIND_STATEMENT = 0;
  DBSPEC_UNIT_KIND_BATCH = 1;
  DBSPEC_UNIT_KIND_CLIENT_COMMAND = 2;

  { DbspecTokenClass }
  DBSPEC_TOKEN_CLASS_KEYWORD_RESERVED = 0;
  DBSPEC_TOKEN_CLASS_KEYWORD_NONRESERVED = 1;
  DBSPEC_TOKEN_CLASS_TYPE = 2;
  DBSPEC_TOKEN_CLASS_FUNCTION = 3;
  DBSPEC_TOKEN_CLASS_IDENTIFIER = 4;
  DBSPEC_TOKEN_CLASS_IDENTIFIER_QUOTED = 5;
  DBSPEC_TOKEN_CLASS_STRING = 6;
  DBSPEC_TOKEN_CLASS_NUMBER = 7;
  DBSPEC_TOKEN_CLASS_COMMENT_LINE = 8;
  DBSPEC_TOKEN_CLASS_COMMENT_BLOCK = 9;
  DBSPEC_TOKEN_CLASS_COMMENT_HINT = 10;
  DBSPEC_TOKEN_CLASS_COMMENT_EXECUTABLE = 11;
  DBSPEC_TOKEN_CLASS_OPERATOR = 12;
  DBSPEC_TOKEN_CLASS_PUNCTUATION = 13;
  DBSPEC_TOKEN_CLASS_PARAMETER = 14;
  DBSPEC_TOKEN_CLASS_VARIABLE = 15;
  DBSPEC_TOKEN_CLASS_CLIENT_COMMAND = 16;
  DBSPEC_TOKEN_CLASS_UNTERMINATED = 17;
  DBSPEC_TOKEN_CLASS_UNKNOWN = 18;

  { DbspecRetry }
  DBSPEC_RETRY_NONE = 0;
  DBSPEC_RETRY_STATEMENT = 1;
  DBSPEC_RETRY_TRANSACTION = 2;

  { DbspecStatementRows }
  DBSPEC_STATEMENT_ROWS_UNKNOWN = 0;
  DBSPEC_STATEMENT_ROWS_NO = 1;
  DBSPEC_STATEMENT_ROWS_YES = 2;
  DBSPEC_STATEMENT_ROWS_DEPENDS = 3;

  { DbspecStatementWrites }
  DBSPEC_STATEMENT_WRITES_UNKNOWN = 0;
  DBSPEC_STATEMENT_WRITES_NO = 1;
  DBSPEC_STATEMENT_WRITES_DATA = 2;
  DBSPEC_STATEMENT_WRITES_SCHEMA = 3;
  DBSPEC_STATEMENT_WRITES_DEPENDS = 4;

  { DbspecStatementTransaction }
  DBSPEC_STATEMENT_TRANSACTION_UNKNOWN = 0;
  DBSPEC_STATEMENT_TRANSACTION_TRANSACTIONAL = 1;
  DBSPEC_STATEMENT_TRANSACTION_NON_TRANSACTIONAL = 2;
  DBSPEC_STATEMENT_TRANSACTION_IMPLICIT_COMMIT = 3;
  DBSPEC_STATEMENT_TRANSACTION_NOT_ALLOWED = 4;
  DBSPEC_STATEMENT_TRANSACTION_CONTROL = 5;
  DBSPEC_STATEMENT_TRANSACTION_DEPENDS = 6;

  { DbspecCompletionInfo.slots }
  DBSPEC_SLOT_COLUMN = 1;
  DBSPEC_SLOT_FUNCTION = 2;
  DBSPEC_SLOT_KEYWORD = 4;
  DBSPEC_SLOT_TYPE = 8;
  DBSPEC_SLOT_RELATION = 16;
  DBSPEC_SLOT_TABLE = 32;
  DBSPEC_SLOT_SCHEMA = 64;
  DBSPEC_SLOT_NEW_NAME = 128;
  DBSPEC_SLOT_NEW_ALIAS = 256;
  DBSPEC_SLOT_UNKNOWN = 512;

  { DbspecFunction.kinds }
  DBSPEC_FUNCTION_KIND_SCALAR = 1;
  DBSPEC_FUNCTION_KIND_AGGREGATE = 2;
  DBSPEC_FUNCTION_KIND_WINDOW = 4;
  DBSPEC_FUNCTION_KIND_TABLE = 8;
  DBSPEC_FUNCTION_KIND_PROCEDURE = 16;

  { DbspecRelationKind }
  DBSPEC_RELATION_KIND_TABLE = 0;
  DBSPEC_RELATION_KIND_CTE = 1;
  DBSPEC_RELATION_KIND_DERIVED = 2;
  DBSPEC_RELATION_KIND_FUNCTION = 3;

  { DbspecParameterSlot }
  DBSPEC_PARAMETER_SLOT_EXPRESSION = 0;
  DBSPEC_PARAMETER_SLOT_TYPE = 1;
  DBSPEC_PARAMETER_SLOT_KEYWORD = 2;
  DBSPEC_PARAMETER_SLOT_NAME = 3;
  DBSPEC_PARAMETER_SLOT_LIST = 4;
  DBSPEC_PARAMETER_SLOT_UNKNOWN = 5;

  { DbspecFunctionParens }
  DBSPEC_FUNCTION_PARENS_REQUIRED = 0;
  DBSPEC_FUNCTION_PARENS_NONE = 1;
  DBSPEC_FUNCTION_PARENS_OPTIONAL = 2;

  { DbspecPlaceholderKind }
  DBSPEC_PLACEHOLDER_KIND_POSITIONAL = 0;
  DBSPEC_PLACEHOLDER_KIND_NUMBERED = 1;
  DBSPEC_PLACEHOLDER_KIND_NAMED = 2;

  { DbspecCellKind }
  DBSPEC_CELL_KIND_NULL = 0;
  DBSPEC_CELL_KIND_TEXT = 1;
  DBSPEC_CELL_KIND_INTEGER = 2;
  DBSPEC_CELL_KIND_BOOLEAN = 3;

  { DbspecOperationMethod }
  DBSPEC_OPERATION_METHOD_TEMPLATE = 0;
  DBSPEC_OPERATION_METHOD_EMULATED = 1;
  DBSPEC_OPERATION_METHOD_PROTOCOL = 2;

type
  { C bool: one byte, exactly 0 or 1. Not ByteBool, whose True is 255. }
  dbspec_bool = Boolean;
  dbspec_size_t = NativeUInt;
  { Every C enum of the ABI is 32 bits wide. }
  DbspecStatus = Int32;
  DbspecSupport = Int32;
  DbspecKeyword = Int32;
  DbspecTokenKind = Int32;
  DbspecUnitKind = Int32;
  DbspecTokenClass = Int32;
  DbspecRetry = Int32;
  DbspecStatementRows = Int32;
  DbspecStatementWrites = Int32;
  DbspecStatementTransaction = Int32;
  DbspecRelationKind = Int32;
  DbspecParameterSlot = Int32;
  DbspecFunctionParens = Int32;
  DbspecPlaceholderKind = Int32;
  DbspecCellKind = Int32;
  DbspecOperationMethod = Int32;

  PDbspecStatus = ^DbspecStatus;
  PDbspecSupport = ^DbspecSupport;
  PDbspecKeyword = ^DbspecKeyword;
  PDbspecOperationMethod = ^DbspecOperationMethod;
  Pdbspec_size_t = ^dbspec_size_t;

  { Opaque handles. }
  PDbspecSpecs = Pointer;
  PDbspecProfile = Pointer;
  PDbspecQuery = Pointer;
  PDbspecBoundQuery = Pointer;
  PDbspecRows = Pointer;
  PDbspecOperation = Pointer;
  PDbspecStatementList = Pointer;
  PDbspecTokenList = Pointer;
  PDbspecUnitList = Pointer;
  PDbspecHighlightList = Pointer;
  PDbspecErrorInfo = Pointer;
  PDbspecStatementInfoList = Pointer;
  PDbspecCompletion = Pointer;
  PDbspecFunctionList = Pointer;
  PDbspecTypeList = Pointer;
  PPDbspecSpecs = ^PDbspecSpecs;
  PPDbspecProfile = ^PDbspecProfile;
  PPDbspecQuery = ^PDbspecQuery;
  PPDbspecBoundQuery = ^PDbspecBoundQuery;
  PPDbspecRows = ^PDbspecRows;
  PPDbspecOperation = ^PDbspecOperation;
  PPDbspecStatementList = ^PDbspecStatementList;
  PPDbspecTokenList = ^PDbspecTokenList;
  PPDbspecUnitList = ^PDbspecUnitList;
  PPDbspecHighlightList = ^PDbspecHighlightList;
  PPDbspecErrorInfo = ^PDbspecErrorInfo;
  PPDbspecStatementInfoList = ^PDbspecStatementInfoList;
  PPDbspecCompletion = ^PDbspecCompletion;
  PPDbspecFunctionList = ^PDbspecFunctionList;
  PPDbspecTypeList = ^PDbspecTypeList;

  PDbspecDetected = ^DbspecDetected;
  DbspecDetected = record
    engine: PAnsiChar;
    major: UInt32;
    minor: UInt32;
    patch: UInt32;
  end;

  PDbspecToken = ^DbspecToken;
  DbspecToken = record
    kind: DbspecTokenKind;
    start: dbspec_size_t;
    end_: dbspec_size_t;     { "end" in C; renamed because it is a Pascal keyword }
    sub: PAnsiChar;
    unterminated: dbspec_bool;
    has_version: dbspec_bool;
    major: UInt32;
    minor: UInt32;
    patch: UInt32;
    terminator: PAnsiChar;
    has_count: dbspec_bool;
    count: UInt64;
  end;

  PDbspecUnit = ^DbspecUnit;
  DbspecUnit = record
    kind: DbspecUnitKind;
    start: dbspec_size_t;
    end_: dbspec_size_t;
    has_repeat: dbspec_bool;
    repeat_: UInt64;         { "repeat" in C }
  end;

  PDbspecUnitInfo = ^DbspecUnitInfo;
  DbspecUnitInfo = record
    complete: dbspec_bool;
    changes_setting_count: dbspec_size_t;
    terminator: PAnsiChar;
  end;

  PDbspecClassifiedToken = ^DbspecClassifiedToken;
  DbspecClassifiedToken = record
    token_class: DbspecTokenClass;
    kind: DbspecTokenKind;
    start: dbspec_size_t;
    end_: dbspec_size_t;
  end;

  PDbspecServerError = ^DbspecServerError;
  DbspecServerError = record
    code: PAnsiChar;
    message: PAnsiChar;
    has_position: dbspec_bool;
    position: UInt32;
    has_line: dbspec_bool;
    line: UInt32;
    has_severity: dbspec_bool;
    severity: UInt32;
  end;

  PDbspecErrorLocation = ^DbspecErrorLocation;
  DbspecErrorLocation = record
    located: dbspec_bool;
    start: dbspec_size_t;
    end_: dbspec_size_t;
    hint: dbspec_bool;
  end;

  PDbspecErrorDetails = ^DbspecErrorDetails;
  DbspecErrorDetails = record
    error_class: PAnsiChar;
    retry: DbspecRetry;
    name: PAnsiChar;
    sqlstate: PAnsiChar;
    kind: PAnsiChar;
    has_severity: dbspec_bool;
    severity: UInt32;
  end;

  PDbspecStatementInfo = ^DbspecStatementInfo;
  DbspecStatementInfo = record
    start: dbspec_size_t;
    end_: dbspec_size_t;
    statement_class: PAnsiChar;
    main_start: dbspec_size_t;
    rows: DbspecStatementRows;
    writes: DbspecStatementWrites;
    transaction: DbspecStatementTransaction;
    changes_schema: dbspec_bool;
    changes_settings: dbspec_bool;
    changes_transaction: dbspec_bool;
  end;

  PDbspecCompletionInfo = ^DbspecCompletionInfo;
  DbspecCompletionInfo = record
    slots: UInt32;
    replace_start: dbspec_size_t;
    replace_end: dbspec_size_t;
    qualifier: PAnsiChar;
    has_qualifier_relation: dbspec_bool;
    qualifier_relation: dbspec_size_t;
    relation_count: dbspec_size_t;
    cte_count: dbspec_size_t;
    function_: PAnsiChar;    { "function" in C }
    has_argument: dbspec_bool;
    argument: dbspec_size_t;
    parameter_count: dbspec_size_t;
    outer_call_count: dbspec_size_t;
  end;

  PDbspecRelation = ^DbspecRelation;
  DbspecRelation = record
    name: PAnsiChar;
    alias: PAnsiChar;
    kind: DbspecRelationKind;
    has_columns: dbspec_bool;
    column_count: dbspec_size_t;
  end;

  PDbspecParameter = ^DbspecParameter;
  DbspecParameter = record
    name: PAnsiChar;
    slot: DbspecParameterSlot;
    value_count: dbspec_size_t;
  end;

  PDbspecCall = ^DbspecCall;
  DbspecCall = record
    function_: PAnsiChar;
    has_argument: dbspec_bool;
    argument: dbspec_size_t;
  end;

  PDbspecFunction = ^DbspecFunction;
  DbspecFunction = record
    name: PAnsiChar;
    kinds: UInt32;
    construct: dbspec_bool;
    parens: DbspecFunctionParens;
    description: PAnsiChar;
    docs: PAnsiChar;
  end;

  PDbspecType = ^DbspecType;
  DbspecType = record
    name: PAnsiChar;
    type_name: PAnsiChar;
    category: PAnsiChar;
    column: dbspec_bool;
    has_cast: dbspec_bool;
    cast: dbspec_bool;
    description: PAnsiChar;
    docs: PAnsiChar;
  end;

  PDbspecParam = ^DbspecParam;
  DbspecParam = record
    name: PAnsiChar;
    value: PAnsiChar;
  end;

  PDbspecCell = ^DbspecCell;
  DbspecCell = record
    kind: DbspecCellKind;
    text: PAnsiChar;
    integer: Int64;
    boolean: dbspec_bool;
  end;

var
  dbspec_abi_version: function: UInt32; cdecl;
  dbspec_version: function: PAnsiChar; cdecl;
  dbspec_last_error: function: PAnsiChar; cdecl;
  dbspec_string_free: procedure(str: PAnsiChar); cdecl;

  dbspec_specs_load_file: function(path: PAnsiChar; out_: PPDbspecSpecs): DbspecStatus; cdecl;
  dbspec_specs_load_bytes: function(data: PByte; len: dbspec_size_t; out_: PPDbspecSpecs): DbspecStatus; cdecl;
  dbspec_specs_free: procedure(specs: PDbspecSpecs); cdecl;
  dbspec_specs_format_version: function(specs: PDbspecSpecs; out_: PCardinal): DbspecStatus; cdecl;
  dbspec_specs_engine_ids_json: function(specs: PDbspecSpecs; out_: PPAnsiChar): DbspecStatus; cdecl;

  dbspec_detection_query_count: function(specs: PDbspecSpecs; protocol: PAnsiChar;
    out_: Pdbspec_size_t): DbspecStatus; cdecl;
  dbspec_detection_query: function(specs: PDbspecSpecs; protocol: PAnsiChar; index: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_detect: function(specs: PDbspecSpecs; protocol: PAnsiChar; answers: PPAnsiChar; count: dbspec_size_t;
    out_: PDbspecDetected): DbspecStatus; cdecl;

  dbspec_profile_new: function(specs: PDbspecSpecs; engine: PAnsiChar; major, minor, patch: UInt32;
    out_: PPDbspecProfile): DbspecStatus; cdecl;
  dbspec_profile_free: procedure(profile: PDbspecProfile); cdecl;
  dbspec_profile_capability: function(profile: PDbspecProfile; capability: PAnsiChar;
    out_: PDbspecSupport): DbspecStatus; cdecl;
  dbspec_profile_keyword: function(profile: PDbspecProfile; word: PAnsiChar;
    out_: PDbspecKeyword): DbspecStatus; cdecl;
  dbspec_profile_json: function(profile: PDbspecProfile; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_with_setting: function(profile: PDbspecProfile; name, value: PAnsiChar;
    out_: PPDbspecProfile): DbspecStatus; cdecl;

  dbspec_profile_tokens: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPDbspecTokenList): DbspecStatus; cdecl;
  dbspec_token_list_len: function(list: PDbspecTokenList): dbspec_size_t; cdecl;
  dbspec_token_list_get: function(list: PDbspecTokenList; index: dbspec_size_t;
    out_: PDbspecToken): DbspecStatus; cdecl;
  dbspec_token_list_free: procedure(list: PDbspecTokenList); cdecl;
  dbspec_profile_split: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPDbspecUnitList): DbspecStatus; cdecl;
  dbspec_unit_list_len: function(list: PDbspecUnitList): dbspec_size_t; cdecl;
  dbspec_unit_list_get: function(list: PDbspecUnitList; index: dbspec_size_t;
    out_: PDbspecUnit): DbspecStatus; cdecl;
  dbspec_unit_list_free: procedure(list: PDbspecUnitList); cdecl;
  dbspec_profile_tokens_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_split_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_split_from: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    terminator: PAnsiChar; out_: PPDbspecUnitList): DbspecStatus; cdecl;
  dbspec_profile_split_with: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    terminator: PAnsiChar; flags: Cardinal; out_: PPDbspecUnitList): DbspecStatus; cdecl;
  dbspec_unit_list_info: function(list: PDbspecUnitList; index: dbspec_size_t;
    out_: PDbspecUnitInfo): DbspecStatus; cdecl;
  dbspec_unit_list_changed_setting: function(list: PDbspecUnitList; index: dbspec_size_t; k: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_unit_list_find: function(list: PDbspecUnitList; offset: dbspec_size_t;
    index: Pdbspec_size_t): DbspecStatus; cdecl;
  dbspec_token_class_name: function(token_class: Int32): PAnsiChar; cdecl;
  dbspec_profile_highlight: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    terminator: PAnsiChar; out_: PPDbspecHighlightList): DbspecStatus; cdecl;
  dbspec_highlight_list_len: function(list: PDbspecHighlightList): dbspec_size_t; cdecl;
  dbspec_highlight_list_get: function(list: PDbspecHighlightList; index: dbspec_size_t;
    out_: PDbspecClassifiedToken): DbspecStatus; cdecl;
  dbspec_highlight_list_free: procedure(list: PDbspecHighlightList); cdecl;
  dbspec_profile_highlight_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_locate_error: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    error: PDbspecServerError; out_: PDbspecErrorLocation): DbspecStatus; cdecl;
  dbspec_profile_locate_error_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    error: PDbspecServerError; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_error_info: function(profile: PDbspecProfile; error: PDbspecServerError;
    out_: PPDbspecErrorInfo): DbspecStatus; cdecl;
  dbspec_error_info_get: function(info: PDbspecErrorInfo; out_: PDbspecErrorDetails): DbspecStatus; cdecl;
  dbspec_error_info_free: procedure(info: PDbspecErrorInfo); cdecl;
  dbspec_profile_error_info_json: function(profile: PDbspecProfile; error: PDbspecServerError;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_classify: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPDbspecStatementInfoList): DbspecStatus; cdecl;
  dbspec_statement_info_list_len: function(list: PDbspecStatementInfoList): dbspec_size_t; cdecl;
  dbspec_statement_info_list_get: function(list: PDbspecStatementInfoList; index: dbspec_size_t;
    out_: PDbspecStatementInfo): DbspecStatus; cdecl;
  dbspec_statement_info_list_free: procedure(list: PDbspecStatementInfoList); cdecl;
  dbspec_profile_classify_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_complete: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    offset: dbspec_size_t; out_: PPDbspecCompletion): DbspecStatus; cdecl;
  dbspec_completion_get: function(completion: PDbspecCompletion;
    out_: PDbspecCompletionInfo): DbspecStatus; cdecl;
  dbspec_completion_relation: function(completion: PDbspecCompletion; index: dbspec_size_t;
    out_: PDbspecRelation): DbspecStatus; cdecl;
  dbspec_completion_relation_column: function(completion: PDbspecCompletion; index: dbspec_size_t;
    k: dbspec_size_t; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_completion_cte: function(completion: PDbspecCompletion; index: dbspec_size_t;
    out_: PDbspecRelation): DbspecStatus; cdecl;
  dbspec_completion_cte_column: function(completion: PDbspecCompletion; index: dbspec_size_t;
    k: dbspec_size_t; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_completion_parameter: function(completion: PDbspecCompletion; index: dbspec_size_t;
    out_: PDbspecParameter): DbspecStatus; cdecl;
  dbspec_completion_parameter_value: function(completion: PDbspecCompletion; index: dbspec_size_t;
    k: dbspec_size_t; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_completion_outer_call: function(completion: PDbspecCompletion; index: dbspec_size_t;
    out_: PDbspecCall): DbspecStatus; cdecl;
  dbspec_completion_free: procedure(completion: PDbspecCompletion); cdecl;
  dbspec_profile_complete_json: function(profile: PDbspecProfile; sql: PAnsiChar; len: dbspec_size_t;
    offset: dbspec_size_t; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_functions: function(profile: PDbspecProfile;
    out_: PPDbspecFunctionList): DbspecStatus; cdecl;
  dbspec_function_list_len: function(list: PDbspecFunctionList): dbspec_size_t; cdecl;
  dbspec_function_list_get: function(list: PDbspecFunctionList; index: dbspec_size_t;
    out_: PDbspecFunction): DbspecStatus; cdecl;
  dbspec_function_list_free: procedure(list: PDbspecFunctionList); cdecl;
  dbspec_profile_functions_json: function(profile: PDbspecProfile; name: PAnsiChar;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_types: function(profile: PDbspecProfile; out_: PPDbspecTypeList): DbspecStatus; cdecl;
  dbspec_type_list_len: function(list: PDbspecTypeList): dbspec_size_t; cdecl;
  dbspec_type_list_get: function(list: PDbspecTypeList; index: dbspec_size_t;
    out_: PDbspecType): DbspecStatus; cdecl;
  dbspec_type_list_free: procedure(list: PDbspecTypeList); cdecl;
  dbspec_profile_types_json: function(profile: PDbspecProfile; out_: PPAnsiChar): DbspecStatus; cdecl;

  dbspec_profile_quote_identifier: function(profile: PDbspecProfile; name: PAnsiChar;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_profile_quote_string: function(profile: PDbspecProfile; value: PAnsiChar;
    out_: PPAnsiChar): DbspecStatus; cdecl;

  dbspec_profile_query: function(profile: PDbspecProfile; id: PAnsiChar; out_: PPDbspecQuery): DbspecStatus; cdecl;
  dbspec_query_free: procedure(query: PDbspecQuery); cdecl;
  dbspec_query_info_json: function(query: PDbspecQuery; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_query_bind: function(query: PDbspecQuery; params: PDbspecParam; count: dbspec_size_t;
    kind: DbspecPlaceholderKind; text: PAnsiChar; out_: PPDbspecBoundQuery): DbspecStatus; cdecl;
  dbspec_bound_query_sql: function(bound: PDbspecBoundQuery): PAnsiChar; cdecl;
  dbspec_bound_query_param_count: function(bound: PDbspecBoundQuery): dbspec_size_t; cdecl;
  dbspec_bound_query_param_name: function(bound: PDbspecBoundQuery; index: dbspec_size_t): PAnsiChar; cdecl;
  dbspec_bound_query_free: procedure(bound: PDbspecBoundQuery); cdecl;
  dbspec_query_render_json: function(query: PDbspecQuery; params: PDbspecParam; count: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_query_transform: function(query: PDbspecQuery; params: PDbspecParam; param_count: dbspec_size_t;
    columns: PPAnsiChar; column_count: dbspec_size_t; cells: PPAnsiChar; row_count: dbspec_size_t;
    out_: PPDbspecRows): DbspecStatus; cdecl;
  dbspec_rows_column_count: function(rows: PDbspecRows): dbspec_size_t; cdecl;
  dbspec_rows_column_name: function(rows: PDbspecRows; index: dbspec_size_t): PAnsiChar; cdecl;
  dbspec_rows_len: function(rows: PDbspecRows): dbspec_size_t; cdecl;
  dbspec_rows_get: function(rows: PDbspecRows; row, column: dbspec_size_t; out_: PDbspecCell): DbspecStatus; cdecl;
  dbspec_rows_free: procedure(rows: PDbspecRows); cdecl;
  dbspec_query_transform_json: function(query: PDbspecQuery; params: PDbspecParam; count: dbspec_size_t;
    raw_rows: PAnsiChar; out_: PPAnsiChar): DbspecStatus; cdecl;

  dbspec_profile_operation: function(profile: PDbspecProfile; id: PAnsiChar;
    out_: PPDbspecOperation): DbspecStatus; cdecl;
  dbspec_operation_free: procedure(operation: PDbspecOperation); cdecl;
  dbspec_operation_status: function(operation: PDbspecOperation; out_: PDbspecSupport): DbspecStatus; cdecl;
  dbspec_operation_method: function(operation: PDbspecOperation; out_: PDbspecOperationMethod): DbspecStatus; cdecl;
  dbspec_operation_info_json: function(operation: PDbspecOperation; out_: PPAnsiChar): DbspecStatus; cdecl;
  dbspec_operation_render: function(operation: PDbspecOperation; params: PDbspecParam; count: dbspec_size_t;
    out_: PPDbspecStatementList): DbspecStatus; cdecl;
  dbspec_statement_list_len: function(list: PDbspecStatementList): dbspec_size_t; cdecl;
  dbspec_statement_list_get: function(list: PDbspecStatementList; index: dbspec_size_t): PAnsiChar; cdecl;
  dbspec_statement_list_free: procedure(list: PDbspecStatementList); cdecl;
  dbspec_operation_render_json: function(operation: PDbspecOperation; params: PDbspecParam; count: dbspec_size_t;
    out_: PPAnsiChar): DbspecStatus; cdecl;

var
  { Library name or path. Takes precedence over DBSPEC_LIBRARY and the default name; set before loading. }
  DbSpecLibraryName: string = '';

{ Loads the library, resolves every export and checks the ABI version. Raises EDbSpecLibraryError. Does nothing
  if the library is loaded. }
procedure DbSpecLoad;

{ Like DbSpecLoad, but returns False instead of raising; the reason is in DbSpecLoadError. }
function DbSpecTryLoad: Boolean;

procedure DbSpecUnload;
function DbSpecIsLoaded: Boolean;

{ Message of the last failed load, '' if none. }
function DbSpecLoadError: string;

{ Path of the loaded library, '' when not loaded. }
function DbSpecLoadedPath: string;

implementation

uses
{$IFDEF FPC}
  DynLibs,
{$ELSE}
  {$IFDEF DBSPEC_WINDOWS}
  Winapi.Windows,
  {$ELSE}
  Posix.Dlfcn,
  {$ENDIF}
{$ENDIF}
  DbSpec.Types;

type
  TLibHandleType = {$IFDEF FPC}TLibHandle{$ELSE}NativeUInt{$ENDIF};
  TExport = record
    Name: AnsiString;
    Target: PPointer;
  end;
  TExportArray = array of TExport;

var
  GHandle: TLibHandleType = 0;
  GLoadError: string = '';
  GLoadedPath: string = '';

function OsLoad(const APath: string): TLibHandleType;
begin
{$IFDEF FPC}
  Result := LoadLibrary(APath);
{$ELSE}
  {$IFDEF DBSPEC_WINDOWS}
  Result := LoadLibrary(PChar(APath));
  {$ELSE}
  Result := NativeUInt(dlopen(MarshaledAString(UTF8String(APath)), RTLD_NOW));
  {$ENDIF}
{$ENDIF}
end;

function OsGetProc(AHandle: TLibHandleType; const AName: AnsiString): Pointer;
begin
{$IFDEF FPC}
  Result := GetProcedureAddress(AHandle, AName);
{$ELSE}
  {$IFDEF DBSPEC_WINDOWS}
  Result := GetProcAddress(HMODULE(AHandle), PAnsiChar(AName));
  {$ELSE}
  Result := dlsym(Pointer(AHandle), MarshaledAString(AName));
  {$ENDIF}
{$ENDIF}
end;

procedure OsUnload(AHandle: TLibHandleType);
begin
{$IFDEF FPC}
  UnloadLibrary(AHandle);
{$ELSE}
  {$IFDEF DBSPEC_WINDOWS}
  FreeLibrary(HMODULE(AHandle));
  {$ELSE}
  dlclose(Pointer(AHandle));
  {$ENDIF}
{$ENDIF}
end;

function ExportTable: TExportArray;

  procedure Add(const AName: AnsiString; ATarget: Pointer);
  begin
    SetLength(Result, Length(Result) + 1);
    Result[High(Result)].Name := AName;
    Result[High(Result)].Target := PPointer(ATarget);
  end;

begin
  Result := nil;
  Add('dbspec_abi_version', @@dbspec_abi_version);
  Add('dbspec_version', @@dbspec_version);
  Add('dbspec_last_error', @@dbspec_last_error);
  Add('dbspec_string_free', @@dbspec_string_free);
  Add('dbspec_specs_load_file', @@dbspec_specs_load_file);
  Add('dbspec_specs_load_bytes', @@dbspec_specs_load_bytes);
  Add('dbspec_specs_free', @@dbspec_specs_free);
  Add('dbspec_specs_format_version', @@dbspec_specs_format_version);
  Add('dbspec_specs_engine_ids_json', @@dbspec_specs_engine_ids_json);
  Add('dbspec_detection_query_count', @@dbspec_detection_query_count);
  Add('dbspec_detection_query', @@dbspec_detection_query);
  Add('dbspec_detect', @@dbspec_detect);
  Add('dbspec_profile_new', @@dbspec_profile_new);
  Add('dbspec_profile_free', @@dbspec_profile_free);
  Add('dbspec_profile_capability', @@dbspec_profile_capability);
  Add('dbspec_profile_keyword', @@dbspec_profile_keyword);
  Add('dbspec_profile_json', @@dbspec_profile_json);
  Add('dbspec_profile_with_setting', @@dbspec_profile_with_setting);
  Add('dbspec_profile_tokens', @@dbspec_profile_tokens);
  Add('dbspec_token_list_len', @@dbspec_token_list_len);
  Add('dbspec_token_list_get', @@dbspec_token_list_get);
  Add('dbspec_token_list_free', @@dbspec_token_list_free);
  Add('dbspec_profile_split', @@dbspec_profile_split);
  Add('dbspec_unit_list_len', @@dbspec_unit_list_len);
  Add('dbspec_unit_list_get', @@dbspec_unit_list_get);
  Add('dbspec_unit_list_free', @@dbspec_unit_list_free);
  Add('dbspec_profile_tokens_json', @@dbspec_profile_tokens_json);
  Add('dbspec_profile_split_json', @@dbspec_profile_split_json);
  Add('dbspec_profile_split_from', @@dbspec_profile_split_from);
  Add('dbspec_profile_split_with', @@dbspec_profile_split_with);
  Add('dbspec_unit_list_info', @@dbspec_unit_list_info);
  Add('dbspec_unit_list_changed_setting', @@dbspec_unit_list_changed_setting);
  Add('dbspec_unit_list_find', @@dbspec_unit_list_find);
  Add('dbspec_token_class_name', @@dbspec_token_class_name);
  Add('dbspec_profile_highlight', @@dbspec_profile_highlight);
  Add('dbspec_highlight_list_len', @@dbspec_highlight_list_len);
  Add('dbspec_highlight_list_get', @@dbspec_highlight_list_get);
  Add('dbspec_highlight_list_free', @@dbspec_highlight_list_free);
  Add('dbspec_profile_highlight_json', @@dbspec_profile_highlight_json);
  Add('dbspec_profile_locate_error', @@dbspec_profile_locate_error);
  Add('dbspec_profile_locate_error_json', @@dbspec_profile_locate_error_json);
  Add('dbspec_profile_error_info', @@dbspec_profile_error_info);
  Add('dbspec_error_info_get', @@dbspec_error_info_get);
  Add('dbspec_error_info_free', @@dbspec_error_info_free);
  Add('dbspec_profile_error_info_json', @@dbspec_profile_error_info_json);
  Add('dbspec_profile_classify', @@dbspec_profile_classify);
  Add('dbspec_statement_info_list_len', @@dbspec_statement_info_list_len);
  Add('dbspec_statement_info_list_get', @@dbspec_statement_info_list_get);
  Add('dbspec_statement_info_list_free', @@dbspec_statement_info_list_free);
  Add('dbspec_profile_classify_json', @@dbspec_profile_classify_json);
  Add('dbspec_profile_complete', @@dbspec_profile_complete);
  Add('dbspec_completion_get', @@dbspec_completion_get);
  Add('dbspec_completion_relation', @@dbspec_completion_relation);
  Add('dbspec_completion_relation_column', @@dbspec_completion_relation_column);
  Add('dbspec_completion_cte', @@dbspec_completion_cte);
  Add('dbspec_completion_cte_column', @@dbspec_completion_cte_column);
  Add('dbspec_completion_parameter', @@dbspec_completion_parameter);
  Add('dbspec_completion_parameter_value', @@dbspec_completion_parameter_value);
  Add('dbspec_completion_outer_call', @@dbspec_completion_outer_call);
  Add('dbspec_completion_free', @@dbspec_completion_free);
  Add('dbspec_profile_complete_json', @@dbspec_profile_complete_json);
  Add('dbspec_profile_functions', @@dbspec_profile_functions);
  Add('dbspec_function_list_len', @@dbspec_function_list_len);
  Add('dbspec_function_list_get', @@dbspec_function_list_get);
  Add('dbspec_function_list_free', @@dbspec_function_list_free);
  Add('dbspec_profile_functions_json', @@dbspec_profile_functions_json);
  Add('dbspec_profile_types', @@dbspec_profile_types);
  Add('dbspec_type_list_len', @@dbspec_type_list_len);
  Add('dbspec_type_list_get', @@dbspec_type_list_get);
  Add('dbspec_type_list_free', @@dbspec_type_list_free);
  Add('dbspec_profile_types_json', @@dbspec_profile_types_json);
  Add('dbspec_profile_quote_identifier', @@dbspec_profile_quote_identifier);
  Add('dbspec_profile_quote_string', @@dbspec_profile_quote_string);
  Add('dbspec_profile_query', @@dbspec_profile_query);
  Add('dbspec_query_free', @@dbspec_query_free);
  Add('dbspec_query_info_json', @@dbspec_query_info_json);
  Add('dbspec_query_bind', @@dbspec_query_bind);
  Add('dbspec_bound_query_sql', @@dbspec_bound_query_sql);
  Add('dbspec_bound_query_param_count', @@dbspec_bound_query_param_count);
  Add('dbspec_bound_query_param_name', @@dbspec_bound_query_param_name);
  Add('dbspec_bound_query_free', @@dbspec_bound_query_free);
  Add('dbspec_query_render_json', @@dbspec_query_render_json);
  Add('dbspec_query_transform', @@dbspec_query_transform);
  Add('dbspec_rows_column_count', @@dbspec_rows_column_count);
  Add('dbspec_rows_column_name', @@dbspec_rows_column_name);
  Add('dbspec_rows_len', @@dbspec_rows_len);
  Add('dbspec_rows_get', @@dbspec_rows_get);
  Add('dbspec_rows_free', @@dbspec_rows_free);
  Add('dbspec_query_transform_json', @@dbspec_query_transform_json);
  Add('dbspec_profile_operation', @@dbspec_profile_operation);
  Add('dbspec_operation_free', @@dbspec_operation_free);
  Add('dbspec_operation_status', @@dbspec_operation_status);
  Add('dbspec_operation_method', @@dbspec_operation_method);
  Add('dbspec_operation_info_json', @@dbspec_operation_info_json);
  Add('dbspec_operation_render', @@dbspec_operation_render);
  Add('dbspec_statement_list_len', @@dbspec_statement_list_len);
  Add('dbspec_statement_list_get', @@dbspec_statement_list_get);
  Add('dbspec_statement_list_free', @@dbspec_statement_list_free);
  Add('dbspec_operation_render_json', @@dbspec_operation_render_json);
end;

procedure ClearExports;
var
  E: TExport;
begin
  for E in ExportTable do
    E.Target^ := nil;
end;

function Candidates: TDbStringArray;

  procedure Add(const S: string);
  begin
    SetLength(Result, Length(Result) + 1);
    Result[High(Result)] := S;
  end;

var
  Env: string;
begin
  Result := nil;
  if DbSpecLibraryName <> '' then
  begin
    Add(DbSpecLibraryName);  // an explicit choice is never replaced silently
    Exit;
  end;
  Env := GetEnvironmentVariable(DBSPEC_LIBRARY_ENV_VAR);
  if Env <> '' then
  begin
    Add(Env);
    Exit;
  end;
  Add(ExtractFilePath(ParamStr(0)) + DBSPEC_DEFAULT_LIBRARY);
{$IFDEF DBSPEC_MACOS}
  // an application bundle: the program is in Contents/MacOS, its libraries in Contents/Frameworks
  Add(ExtractFilePath(ParamStr(0)) + '../Frameworks/' + DBSPEC_DEFAULT_LIBRARY);
{$ENDIF}
  Add(DBSPEC_DEFAULT_LIBRARY);
end;

function Fail(const AMessage: string): Boolean;
begin
  GLoadError := AMessage;
  Result := False;
end;

function DbSpecTryLoad: Boolean;
var
  Path, Tried, Missing: string;
  Handle: TLibHandleType;
  E: TExport;
  P: Pointer;
  Abi: UInt32;
begin
  if GHandle <> 0 then
    Exit(True);
  Handle := 0;
  Tried := '';
  for Path in Candidates do
  begin
    Handle := OsLoad(Path);
    if Handle <> 0 then
    begin
      GLoadedPath := Path;
      Break;
    end;
    if Tried <> '' then
      Tried := Tried + ', ';
    Tried := Tried + Path;
  end;
  if Handle = 0 then
    Exit(Fail('libdbspec not found (tried ' + Tried + ')'));

  Missing := '';
  for E in ExportTable do
  begin
    P := OsGetProc(Handle, E.Name);
    if P = nil then
    begin
      if Missing <> '' then
        Missing := Missing + ', ';
      Missing := Missing + string(E.Name);
    end;
    E.Target^ := P;
  end;
  if Missing <> '' then
  begin
    ClearExports;
    OsUnload(Handle);
    GLoadedPath := '';
    Exit(Fail('libdbspec at ' + Path + ' lacks ' + Missing));
  end;

  Abi := dbspec_abi_version();
  if (Abi shr 16 <> DBSPEC_ABI_VERSION_MAJOR) or (Abi and $FFFF < DBSPEC_ABI_VERSION_MINOR) then
  begin
    ClearExports;
    OsUnload(Handle);
    GLoadedPath := '';
    Exit(Fail(Format('libdbspec at %s has ABI %d.%d; this binding needs %d.%d or a later minor',
      [Path, Abi shr 16, Abi and $FFFF, DBSPEC_ABI_VERSION_MAJOR, DBSPEC_ABI_VERSION_MINOR])));
  end;

  GHandle := Handle;
  GLoadError := '';
  Result := True;
end;

procedure DbSpecLoad;
begin
  if not DbSpecTryLoad then
    raise EDbSpecLibraryError.CreateStatus(DBSPEC_STATUS_LIBRARY, GLoadError);
end;

procedure DbSpecUnload;
begin
  if GHandle = 0 then
    Exit;
  ClearExports;
  OsUnload(GHandle);
  GHandle := 0;
  GLoadedPath := '';
end;

function DbSpecIsLoaded: Boolean;
begin
  Result := GHandle <> 0;
end;

function DbSpecLoadError: string;
begin
  Result := GLoadError;
end;

function DbSpecLoadedPath: string;
begin
  Result := GLoadedPath;
end;

end.
