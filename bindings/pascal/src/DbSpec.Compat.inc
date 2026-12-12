// libdbspec Pascal binding - compiler and platform conditionals.
// SPDX-License-Identifier: MPL-2.0
//
// Include this file as the first directive of every unit: {$I DbSpec.Compat.inc}
// All differences between Free Pascal and Delphi live here and in DbSpec.Strings.

{$IFDEF FPC}
  {$MODE DELPHI}
  {$H+}
  // Records that mirror C structs use the platform's C layout.
  {$PACKRECORDS C}
{$ELSE}
  // Delphi: natural alignment matches the C layout on Win32 and Win64. Unverified on other targets.
  {$ALIGN 8}
{$ENDIF}

{$IFDEF MSWINDOWS}{$DEFINE DBSPEC_WINDOWS}{$ENDIF}
{$IFDEF FPC}
  {$IFDEF DARWIN}{$DEFINE DBSPEC_MACOS}{$ENDIF}
{$ELSE}
  {$IFDEF MACOS}{$DEFINE DBSPEC_MACOS}{$ENDIF}
{$ENDIF}

// String encoding: on Free Pascal outside Windows a "string" holds UTF-8 (as in Lazarus) and is copied
// unchanged; elsewhere it is converted through UnicodeString.
{$IFDEF FPC}
  {$IFNDEF DBSPEC_WINDOWS}
    {$DEFINE DBSPEC_STRING_IS_UTF8}
  {$ENDIF}
{$ENDIF}
