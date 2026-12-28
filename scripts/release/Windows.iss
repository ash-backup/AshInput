[Setup]
AppId={{B5E87084-DC2E-4F89-AE88-1767095C98C2}
AppName=Ash输入法
AppVersion={#BuildVersion}
VersionInfoDescription=Ash输入法
VersionInfoVersion={#BuildVersion}
LicenseFile={#CandidateDirectory}\LICENSE
DefaultDirName={autopf}\PinyinInput\Release
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
PrivilegesRequired=admin
ArchitecturesAllowed=x64os or x86os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
SetupMutex=PinyinInputSetup,Global\PinyinInputSetup
CloseApplications=no
RestartApplications=no
#ifdef EngineUpdate
Uninstallable=no
OutputBaseFilename=AshInput-{#BuildVersion}-Engine-Update
#else
UninstallLogMode=append
UninstallDisplayIcon={app}\{#BuildVersion}\{code:NativeDirectory}\pinyin-settings.exe
OutputBaseFilename=AshInput-{#BuildVersion}-Windows-Setup
#endif
Compression=lzma2
SolidCompression=yes
TouchDate=2000-01-01
TouchTime=00:00

[Files]
Source: "{#CandidateDirectory}\x86_64-pc-windows-msvc\pinyin-engine-worker.exe"; DestDir: "{app}\x64"; DestName: "pinyin-engine-worker-v1-{#BuildVersion}.exe"; Flags: onlyifdoesntexist touch; Check: Is64BitInstallMode
Source: "{#CandidateDirectory}\i686-pc-windows-msvc\pinyin-engine-worker.exe"; DestDir: "{app}\x86"; DestName: "pinyin-engine-worker-v1-{#BuildVersion}.exe"; Flags: onlyifdoesntexist touch
#ifndef EngineUpdate
Source: "{#CandidateDirectory}\x86_64-pc-windows-msvc\pinyin_tsf.dll"; DestDir: "{app}\{#BuildVersion}\x64"; Flags: onlyifdoesntexist touch; Check: Is64BitInstallMode
Source: "{#CandidateDirectory}\x86_64-pc-windows-msvc\pinyin-settings.exe"; DestDir: "{app}\{#BuildVersion}\x64"; Flags: onlyifdoesntexist touch; Check: Is64BitInstallMode
Source: "{#CandidateDirectory}\i686-pc-windows-msvc\pinyin_tsf.dll"; DestDir: "{app}\{#BuildVersion}\x86"; Flags: onlyifdoesntexist touch
Source: "{#CandidateDirectory}\i686-pc-windows-msvc\pinyin-settings.exe"; DestDir: "{app}\{#BuildVersion}\x86"; Flags: onlyifdoesntexist touch
Source: "{#CandidateDirectory}\data\*"; DestDir: "{app}\{#BuildVersion}\data"; Flags: ignoreversion recursesubdirs touch
Source: "{#CandidateDirectory}\licenses\*"; DestDir: "{app}\{#BuildVersion}\licenses"; Flags: ignoreversion recursesubdirs touch
Source: "{#CandidateDirectory}\LICENSE"; DestDir: "{app}\{#BuildVersion}"; Flags: ignoreversion touch
Source: "{#CandidateDirectory}\source-files.sha256"; DestDir: "{app}\{#BuildVersion}"; Flags: ignoreversion touch
Source: "{#CandidateDirectory}\artifacts.sha256"; DestDir: "{app}\{#BuildVersion}"; Flags: ignoreversion touch
Source: "{#CandidateDirectory}\build-config.json"; DestDir: "{app}\{#BuildVersion}"; Flags: ignoreversion touch

[Icons]
Name: "{commonprograms}\Ash输入法设置"; Filename: "{app}\{#BuildVersion}\{code:NativeDirectory}\pinyin-settings.exe"

[InstallDelete]
Type: files; Name: "{commonprograms}\PinyinInput Settings.lnk"

[Registry]
Root: HKLM32; Subkey: "SOFTWARE\PinyinInput\Engine"; ValueType: string; ValueName: "Root"; ValueData: "{app}"; Flags: uninsdeletekey; AfterInstall: ActivateRelease

[UninstallDelete]
Type: files; Name: "{app}\x86\pinyin-engine-worker-v1-*.exe"
Type: files; Name: "{app}\x64\pinyin-engine-worker-v1-*.exe"; Check: Is64BitInstallMode
#endif

[Code]
const
  TipClassKey = 'SOFTWARE\Classes\CLSID\{F5DFA1B0-B81B-4262-A889-376B19C90620}\InprocServer32';
  SetupKey = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{B5E87084-DC2E-4F89-AE88-1767095C98C2}_is1';
  EngineKey = 'SOFTWARE\PinyinInput\Engine';
  EngineFile = 'pinyin-engine-worker-v1-{#BuildVersion}.exe';

function NativeDirectory(Param: String): String;
begin
  if Is64BitInstallMode then Result := 'x64' else Result := 'x86';
end;

function RegisteredServer(Root: Integer): String;
begin
  if not RegQueryStringValue(Root, TipClassKey, '', Result) then
    Result := '';
end;

function IsLocalInstallFile(Path: String): Boolean;
var
  ProgramFiles: String;
  Entry: TFindRec;
begin
  Result := False;
  if not FileExists(Path) then exit;
  ProgramFiles := ExpandConstant('{autopf}');
  { Reject redirected files and directories below Program Files before loading code. }
  while Length(Path) > Length(ProgramFiles) do begin
    if not FindFirst(Path, Entry) then exit;
    try
      if (Entry.Attributes and FILE_ATTRIBUTE_REPARSE_POINT) <> 0 then exit;
    finally
      FindClose(Entry);
    end;
    Path := ExtractFileDir(Path);
  end;
  Result := CompareText(Path, ProgramFiles) = 0;
end;

function IsReleaseServer(Current, Architecture: String): Boolean;
var
  Root, Suffix, Version: String;
  PackedVersion: Int64;
begin
  Root := ExpandConstant('{app}\');
  Suffix := '\' + Architecture + '\pinyin_tsf.dll';
  { Before 0.1.7 the DLL lived directly under Release\<arch>. }
  Result := CompareText(Current, ExpandConstant('{app}') + Suffix) = 0;
  if Result then exit;
  Version := ExtractFileName(ExtractFileDir(ExtractFileDir(Current)));
  Result := (Version <> '') and (Pos('\', Version) = 0) and
    StrToVersion(Version, PackedVersion) and
    (CompareText(Current, Root + Version + Suffix) = 0);
end;

procedure VerifyBinary(Path, Expected: String);
begin
  if not IsLocalInstallFile(Path) or
     (CompareText(GetSHA256OfFile(Path), Expected) <> 0) then
    RaiseException('Missing, redirected or mismatched AshInput file: ' + Path);
end;

procedure VerifyWorkers;
begin
  VerifyBinary(ExpandConstant('{app}\x86\') + EngineFile,
    '{#GetSHA256OfFile(CandidateDirectory + "\i686-pc-windows-msvc\pinyin-engine-worker.exe")}');
  if Is64BitInstallMode then
    VerifyBinary(ExpandConstant('{app}\x64\') + EngineFile,
      '{#GetSHA256OfFile(CandidateDirectory + "\x86_64-pc-windows-msvc\pinyin-engine-worker.exe")}');
end;

procedure ActivateEngine;
begin
  if not RegWriteStringValue(HKLM32, EngineKey, 'ActiveV1', '{#BuildVersion}') then
    RaiseException('Could not activate the AshInput engine.');
end;

#ifndef EngineUpdate
var
  Previous32, Previous64: String;

function NewServer(Architecture: String): String;
begin
  Result := ExpandConstant('{app}\{#BuildVersion}\') + Architecture + '\pinyin_tsf.dll';
end;

function CheckServer(Root: Integer; Architecture: String; var Previous: String): String;
var
  DebugDll: String;
begin
  Result := '';
  Previous := RegisteredServer(Root);
  if (Previous = '') or IsReleaseServer(Previous, Architecture) then exit;
  DebugDll := ExpandConstant('{autopf}\PinyinInput\Debug\') + Architecture + '\pinyin_tsf.dll';
  if (CompareText(Previous, DebugDll) <> 0) or not IsLocalInstallFile(DebugDll) then
    Result := 'Unexpected AshInput registration: ' + Previous +
      '. Unregister that build from its original location first.';
end;

procedure SwitchServer(Root: Integer; Is64Bit: Boolean; Architecture, Previous: String);
var
  Dll: String;
begin
  Dll := NewServer(Architecture);
  if CompareText(RegisteredServer(Root), Previous) <> 0 then
    RaiseException('AshInput registration changed during installation.');
  { The DLL refuses to take ownership from another path. Redirect just our
    validated COM class without ever removing the shared language profile. }
  if (Previous <> '') and (CompareText(Previous, Dll) <> 0) then
    if not RegWriteStringValue(Root, TipClassKey, '', Dll) then
      RaiseException('Cannot switch AshInput registration to ' + Dll);
  RegisterServer(Is64Bit, Dll, True);
  if CompareText(RegisteredServer(Root), Dll) <> 0 then
    RaiseException('Could not verify AshInput registration: ' + Dll);
  Log('Activated AshInput TSF: ' + Dll);
end;

procedure RestoreServer(Root: Integer; Is64Bit: Boolean; Architecture, Previous: String);
var
  Dll: String;
begin
  Dll := NewServer(Architecture);
  if CompareText(RegisteredServer(Root), Dll) <> 0 then exit;
  if Previous <> '' then begin
    if not RegWriteStringValue(Root, TipClassKey, '', Previous) then
      Log('Failed to restore ' + Previous);
  end else if not UnregisterServer(Is64Bit, Dll, True) then
    Log('Failed to roll back ' + Dll);
end;

procedure ActivateRelease;
begin
  VerifyWorkers;
  VerifyBinary(NewServer('x86'),
    '{#GetSHA256OfFile(CandidateDirectory + "\i686-pc-windows-msvc\pinyin_tsf.dll")}');
  VerifyBinary(ExpandConstant('{app}\{#BuildVersion}\x86\pinyin-settings.exe'),
    '{#GetSHA256OfFile(CandidateDirectory + "\i686-pc-windows-msvc\pinyin-settings.exe")}');
  if Is64BitInstallMode then begin
    VerifyBinary(NewServer('x64'),
      '{#GetSHA256OfFile(CandidateDirectory + "\x86_64-pc-windows-msvc\pinyin_tsf.dll")}');
    VerifyBinary(ExpandConstant('{app}\{#BuildVersion}\x64\pinyin-settings.exe'),
      '{#GetSHA256OfFile(CandidateDirectory + "\x86_64-pc-windows-msvc\pinyin-settings.exe")}');
  end;
  try
    SwitchServer(HKLM32, False, 'x86', Previous32);
    if Is64BitInstallMode then
      SwitchServer(HKLM64, True, 'x64', Previous64);
    ActivateEngine;
  except
    if Is64BitInstallMode then
      RestoreServer(HKLM64, True, 'x64', Previous64);
    RestoreServer(HKLM32, False, 'x86', Previous32);
    RaiseException(GetExceptionMessage);
  end;
end;

procedure RemoveServer(Root: Integer; Is64Bit: Boolean; Architecture: String);
var
  Dll: String;
begin
  Dll := NewServer(Architecture);
  if (CompareText(RegisteredServer(Root), Dll) = 0) and IsLocalInstallFile(Dll) then
    if not UnregisterServer(Is64Bit, Dll, True) then
      Log('Failed to unregister ' + Dll);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step <> usUninstall then exit;
  RemoveServer(HKLM32, False, 'x86');
  if Is64BitInstallMode then RemoveServer(HKLM64, True, 'x64');
end;
#endif

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Root, ExistingVersion: String;
  #ifdef EngineUpdate
  InstalledRoot: String;
  #endif
  ExistingPacked, BuildPacked: Int64;
begin
  Result := '';
  Root := ExpandConstant('{autopf}\PinyinInput\Release');
  if CompareText(Root, ExpandConstant('{app}')) <> 0 then begin
    Result := 'Setup installs into ' + Root + '. Remove the /DIR override and try again.';
    exit;
  end;
  StrToVersion('{#BuildVersion}', BuildPacked);
  #ifdef EngineUpdate
  Result := 'Install a hot-update-capable AshInput Windows Setup before applying an engine update.';
  if not RegKeyExists(HKLM, SetupKey) then exit;
  if not RegQueryStringValue(HKLM32, EngineKey, 'Root', InstalledRoot) or
    (CompareText(InstalledRoot, Root) <> 0) then exit;
  if (not IsReleaseServer(RegisteredServer(HKLM32), 'x86')) or
    not IsLocalInstallFile(RegisteredServer(HKLM32)) then exit;
  if Is64BitInstallMode then
    if (not IsReleaseServer(RegisteredServer(HKLM64), 'x64')) or
      not IsLocalInstallFile(RegisteredServer(HKLM64)) then exit;
  if not RegQueryStringValue(HKLM32, EngineKey, 'ActiveV1', ExistingVersion) or
    not StrToVersion(ExistingVersion, ExistingPacked) then exit;
  if ComparePackedVersion(ExistingPacked, BuildPacked) >= 0 then begin
    Result := 'This engine update must be newer than the active AshInput engine (' + ExistingVersion + ').';
    exit;
  end;
  Result := '';
  #else
  if RegQueryStringValue(HKLM32, EngineKey, 'ActiveV1', ExistingVersion) then
    if StrToVersion(ExistingVersion, ExistingPacked) then
      if ComparePackedVersion(ExistingPacked, BuildPacked) > 0 then begin
        Result := 'A newer AshInput engine is installed (' + ExistingVersion + ').';
        exit;
      end;
  if RegQueryStringValue(HKLM, SetupKey, 'DisplayVersion', ExistingVersion) then
    if StrToVersion(ExistingVersion, ExistingPacked) then begin
      if ComparePackedVersion(ExistingPacked, BuildPacked) > 0 then begin
        Result := 'A newer AshInput version is installed (' + ExistingVersion + ').';
        exit;
      end;
    end;
  Result := CheckServer(HKLM32, 'x86', Previous32);
  if (Result = '') and Is64BitInstallMode then
    Result := CheckServer(HKLM64, 'x64', Previous64);
  #endif
end;

#ifdef EngineUpdate
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then exit;
  VerifyWorkers;
  ActivateEngine;
end;
#endif
