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

var
  OllamaPage: TInputOptionWizardPage;
  ToolsPage: TInputOptionWizardPage;
  // Which tool each box stands for. Tools already installed get no box.
  ToolBoxes: array of Integer;

function OnPath(Name: String): Boolean;
begin
  Result := (FileSearch(Name + '.exe', GetEnv('PATH')) <> '') or (FileSearch(Name + '.cmd', GetEnv('PATH')) <> '');
end;

function ToolName(Tool: Integer): String;
begin
  case Tool of
    0: Result := 'Claude Code (Claude)';
    1: Result := 'Codex CLI (ChatGPT)';
    2: Result := 'Grok Build (Grok)';
    3: Result := 'Antigravity CLI (Gemini)';
  end;
end;

// Each company's own install command, the same ones Hive Mind uses.
function ToolScript(Tool: Integer): String;
begin
  case Tool of
    0: Result := 'irm https://claude.ai/install.ps1 | iex';
    1: Result := 'irm https://chatgpt.com/codex/install.ps1 | iex';
    2: Result := 'irm https://x.ai/cli/unified/install.ps1 | iex';
    3: Result := 'irm https://antigravity.google/cli/install.ps1 | iex';
  end;
end;

function ToolInstalled(Tool: Integer): Boolean;
begin
  case Tool of
    0: Result := OnPath('claude') or FileExists(ExpandConstant('{%USERPROFILE}\.local\bin\claude.exe'))
         or FileExists(ExpandConstant('{userappdata}\npm\claude.cmd'));
    1: Result := OnPath('codex') or FileExists(ExpandConstant('{localappdata}\Programs\OpenAI\Codex\bin\codex.exe'))
         or FileExists(ExpandConstant('{userappdata}\npm\codex.cmd'));
    2: Result := OnPath('grok') or FileExists(ExpandConstant('{%USERPROFILE}\.grok\bin\grok.exe'));
    3: Result := OnPath('agy') or FileExists(ExpandConstant('{localappdata}\agy\bin\agy.exe'));
  end;
end;

function OllamaInstalled: Boolean;
begin
  Result := FileExists(ExpandConstant('{localappdata}\Programs\Ollama\ollama.exe'))
    or (FileSearch('ollama.exe', GetEnv('PATH')) <> '');
end;

procedure InitializeWizard;
var
  Tool: Integer;
begin
  OllamaPage := CreateInputOptionPage(wpSelectDir, 'Local models',
    'Do you want to install Ollama too?',
    'Ollama runs AI models on your own computer, free and private. It is recommended but not required. '
    + 'Saying yes downloads it from ollama.com with Windows Package Manager and accepts its licence.',
    True, False);
  OllamaPage.Add('Yes, install Ollama (recommended)');
  OllamaPage.Add('No, not now');
  OllamaPage.SelectedValueIndex := 1;

  ToolsPage := CreateInputOptionPage(OllamaPage.ID, 'AI tools',
    'Which cloud AI tools do you want?',
    'Tick the ones you have an account for. Each is installed with its company''s own installer, '
    + 'which downloads it from that company. You sign in later, inside Hive Mind. You can tick none.',
    False, False);
  for Tool := 0 to 3 do
    if not ToolInstalled(Tool) then
    begin
      SetArrayLength(ToolBoxes, GetArrayLength(ToolBoxes) + 1);
      ToolBoxes[GetArrayLength(ToolBoxes) - 1] := Tool;
      ToolsPage.Add(ToolName(Tool));
    end;
end;

// Updates run silently and must never install anything else.
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := ((PageID = OllamaPage.ID) and (WizardSilent or OllamaInstalled))
    or ((PageID = ToolsPage.ID) and (WizardSilent or (GetArrayLength(ToolBoxes) = 0)));
end;

procedure InstallTools;
var
  Box, Tool, Code: Integer;
  Shell, Failed: String;
begin
  // The 64-bit PowerShell: some of these installers refuse to run in the 32-bit one.
  Shell := ExpandConstant('{win}\Sysnative\WindowsPowerShell\v1.0\powershell.exe');
  if not FileExists(Shell) then
    Shell := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  Failed := '';
  for Box := 0 to GetArrayLength(ToolBoxes) - 1 do
    if ToolsPage.Values[Box] then
    begin
      Tool := ToolBoxes[Box];
      WizardForm.StatusLabel.Caption := 'Installing ' + ToolName(Tool) + '. This can take a few minutes...';
      // Without that variable Codex's installer stops to ask questions.
      if not (Exec(Shell, '-NoLogo -NoProfile -ExecutionPolicy Bypass -Command "$env:CODEX_NON_INTERACTIVE=1; '
          + ToolScript(Tool) + '"', '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code) and (Code = 0)) then
        Failed := Failed + #13#10 + ToolName(Tool);
    end;
  if Failed <> '' then
    MsgBox('These could not be installed:' + Failed + #13#10#13#10
      + 'Hive Mind is installed. You can try again in Settings > AI Connectors.', mbInformation, MB_OK);
end;

procedure InstallOllama;
var
  Code: Integer;
  Installed: Boolean;
begin
  if OllamaInstalled or (OllamaPage.SelectedValueIndex <> 0) then
    Exit;
  WizardForm.StatusLabel.Caption := 'Installing Ollama. This can take several minutes...';
  Installed := Exec(ExpandConstant('{localappdata}\Microsoft\WindowsApps\winget.exe'),
    'install --id Ollama.Ollama --exact --source winget --accept-package-agreements --accept-source-agreements',
    '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code) and (Code = 0);
  if not Installed then
    if MsgBox('Ollama could not be installed automatically. Hive Mind is installed and works without it.'
      + #13#10#13#10 + 'Open the Ollama download page?', mbConfirmation, MB_YESNO) = IDYES then
      ShellExec('open', 'https://ollama.com/download/windows', '', '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep <> ssPostInstall) or WizardSilent then
    Exit;
  InstallOllama;
  InstallTools;
end;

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
