program DbSpecTests;

{$I ../src/DbSpec.Compat.inc}

uses
  {$IFDEF UNIX}cthreads,{$ENDIF}
  Classes, consoletestrunner, TestDbSpec;

var
  App: TTestRunner;

begin
  App := TTestRunner.Create(nil);
  try
    App.Initialize;
    App.Title := 'libdbspec Pascal binding tests';
    App.Run;
  finally
    App.Free;
  end;
end.
