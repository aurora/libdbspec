{ libdbspec Pascal binding - UTF-8 conversion.
  SPDX-License-Identifier: MPL-2.0

  The C ABI exchanges UTF-8, NUL-terminated strings. This is the only unit that converts between Pascal strings
  and C strings. }
unit DbSpec.Strings;

{$I DbSpec.Compat.inc}

interface

{ S as UTF-8. With Free Pascal outside Windows S is taken to hold UTF-8 already. PAnsiChar(Result) stays valid as
  long as the result variable lives. }
function ToUtf8(const S: string): UTF8String;

{ A NUL-terminated UTF-8 C string as a Pascal string; nil gives ''. }
function FromUtf8(P: PAnsiChar): string; overload;

{ Len bytes of UTF-8 at P as a Pascal string. }
function FromUtf8(P: PAnsiChar; Len: NativeUInt): string; overload;

type
  { Turns byte offsets into a UTF-8 text into indexes (0-based) of the string FromUtf8 makes of it: bytes where
    string holds UTF-8, UTF-16 code units in Delphi. Offsets must be at character boundaries; asking in increasing
    order costs one pass over the text. }
  TDbIndexer = record
    Text: PAnsiChar;
    LastByte, LastIndex: NativeUInt;
  end;

procedure InitIndexer(out X: TDbIndexer; const U: UTF8String);
function IndexOf(var X: TDbIndexer; ByteOffset: NativeUInt): NativeUInt;

implementation

uses
  SysUtils;

function ToUtf8(const S: string): UTF8String;
begin
{$IFDEF DBSPEC_STRING_IS_UTF8}
  SetString(Result, PAnsiChar(Pointer(S)), Length(S));
{$ELSE}
  Result := UTF8Encode(UnicodeString(S));
{$ENDIF}
end;

function FromUtf8(P: PAnsiChar; Len: NativeUInt): string;
{$IFNDEF DBSPEC_STRING_IS_UTF8}
var
  Raw: UTF8String;
{$ENDIF}
begin
  if (P = nil) or (Len = 0) then
    Exit('');
{$IFDEF DBSPEC_STRING_IS_UTF8}
  SetString(Result, P, Len);
{$ELSE}
  SetString(Raw, P, Len);
  Result := string(UTF8Decode(Raw));
{$ENDIF}
end;

procedure InitIndexer(out X: TDbIndexer; const U: UTF8String);
begin
  X.Text := PAnsiChar(U);
  X.LastByte := 0;
  X.LastIndex := 0;
end;

function IndexOf(var X: TDbIndexer; ByteOffset: NativeUInt): NativeUInt;
begin
{$IFDEF DBSPEC_STRING_IS_UTF8}
  Result := ByteOffset;
{$ELSE}
  if ByteOffset < X.LastByte then
  begin
    X.LastByte := 0;
    X.LastIndex := 0;
  end;
  Inc(X.LastIndex, Length(FromUtf8(X.Text + X.LastByte, ByteOffset - X.LastByte)));
  X.LastByte := ByteOffset;
  Result := X.LastIndex;
{$ENDIF}
end;

function FromUtf8(P: PAnsiChar): string;
begin
  if P = nil then
    Exit('');
  Result := FromUtf8(P, StrLen(P));
end;

end.
