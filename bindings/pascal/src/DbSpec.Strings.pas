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

function FromUtf8(P: PAnsiChar): string;
begin
  if P = nil then
    Exit('');
  Result := FromUtf8(P, StrLen(P));
end;

end.
