[Setup]
AppId=HiveMind.Desktop
AppName=Hive Mind
AppVersion=0.1.0-beta
DefaultDirName={localappdata}\Programs\Hive-Mind
PrivilegesRequired=lowest
WizardStyle=modern
OutputDir=..\dist
OutputBaseFilename=Hive-Mind-Setup
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
SetupIconFile=hive-mind.ico
UninstallDisplayIcon={app}\Hive Mind.exe

; Earlier versions used a hyphen. Remove those so only one entry is left.
[InstallDelete]
Type: files; Name: "{app}\Hive-Mind.exe"
Type: files; Name: "{autoprograms}\Hive-Mind.lnk"

[Files]
Source: "..\target\release\hive-mind-gui.exe"; DestDir: "{app}"; DestName: "Hive Mind.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Hive Mind"; Filename: "{app}\Hive Mind.exe"; Parameters: "--installed"

[Run]
Filename: "{app}\Hive Mind.exe"; Parameters: "--installed"; Description: "Open Hive Mind"; Flags: nowait postinstall skipifsilent

Filename: "{app}\Hive Mind.exe"; Parameters: "--installed --updated"; Flags: nowait; Check: IsAutomaticUpdate

[Code]
function OpenProcess(Access: LongWord; InheritHandle: Boolean; ProcessId: LongWord): LongWord;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: LongWord; Milliseconds: LongWord): LongWord;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: LongWord): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function InitializeSetup: Boolean;
var
  ProcessId: Integer;
  ProcessHandle: LongWord;
begin
  Result := True;
  ProcessId := StrToIntDef(ExpandConstant('{param:HIVEWAITPID|0}'), 0);
  if ProcessId <= 0 then
    Exit;

  ProcessHandle := OpenProcess($00100000, False, ProcessId);
  if ProcessHandle = 0 then
    Exit;

  try
    Result := WaitForSingleObject(ProcessHandle, 15000) = 0;
  finally
    CloseHandle(ProcessHandle);
  end;

  if not Result then
    Log('Hive-Mind is still running. The update did not replace any files.');
end;

function IsAutomaticUpdate: Boolean;
var
  Index: Integer;
begin
  Result := False;
  for Index := 1 to ParamCount do
    if CompareText(ParamStr(Index), '/HIVEAUTO') = 0 then
    begin
      Result := True;
      Exit;
    end;
end;
