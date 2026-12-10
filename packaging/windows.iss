[Setup]
AppId=HiveMind.Desktop
AppName=Hive-Mind
AppVersion=0.1.0-beta
DefaultDirName={localappdata}\Programs\Hive-Mind
PrivilegesRequired=lowest
WizardStyle=modern
OutputDir=..\dist
OutputBaseFilename=Hive-Mind-Setup
Compression=lzma2
SolidCompression=yes
CloseApplications=yes

[Files]
Source: "..\target\release\hive-mind-gui.exe"; DestDir: "{app}"; DestName: "Hive-Mind.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Hive-Mind"; Filename: "{app}\Hive-Mind.exe"; Parameters: "--installed"

[Run]
Filename: "{app}\Hive-Mind.exe"; Parameters: "--installed"; Description: "Open Hive-Mind"; Flags: nowait postinstall skipifsilent

Filename: "{app}\Hive-Mind.exe"; Parameters: "--installed --updated"; Flags: nowait; Check: IsAutomaticUpdate

[Code]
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
