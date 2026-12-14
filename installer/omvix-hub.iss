#ifndef AppVersion
  #define AppVersion "0.9.0"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef SetupCompression
  #define SetupCompression "lzma2/ultra64"
#endif
#define DashPos Pos("-", AppVersion)
#if DashPos > 0
  #define NumericAppVersion Copy(AppVersion, 1, DashPos - 1)
#else
  #define NumericAppVersion AppVersion
#endif

[Setup]
AppId={{9E3A6C84-4D2B-4F8E-9C1A-7B5E2D4A8F10}
AppName=Omvix Hub
AppVersion={#AppVersion}
AppVerName=Omvix Hub v{#AppVersion}
AppPublisher=Borab55
AppPublisherURL=https://github.com/Borab55/omvix-hub
AppSupportURL=https://github.com/Borab55/omvix-hub/issues
AppUpdatesURL=https://github.com/Borab55/omvix-hub/releases
DefaultDirName={autopf}\OmvixHub
DisableDirPage=yes
UsePreviousAppDir=no
DefaultGroupName=Omvix Hub
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=OmvixHub-v{#AppVersion}-Setup
Compression={#SetupCompression}
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\omvix-hub.exe
UninstallDisplayName=Omvix Hub
CloseApplications=yes
CloseApplicationsFilter=omvix-hub.exe,omvix-cli.exe
RestartApplications=no
VersionInfoVersion={#NumericAppVersion}.0
VersionInfoProductName=Omvix Hub
#ifdef UseSignTool
SignTool=omvix_sign $f
SignedUninstaller=yes
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"

[CustomMessages]
english.TaskAutostartAdmin=Start with Windows as Administrator (no UAC prompt)
turkish.TaskAutostartAdmin=Windows ile yönetici olarak başlat (UAC onayı sormadan)
english.UninstallPurgeUserDataPrompt=Do you also want to delete saved settings, profiles, and logs (%APPDATA%\OmvixHub & %LOCALAPPDATA%\OmvixHub)?
turkish.UninstallPurgeUserDataPrompt=Kayıtlı ayarlarınızı, profillerinizi ve log dosyalarınızı da silmek istiyor musunuz (%APPDATA%\OmvixHub ve %LOCALAPPDATA%\OmvixHub)?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "autostart"; Description: "{cm:TaskAutostartAdmin}"; Flags: unchecked

[Files]
Source: "{#BinDir}\omvix-hub.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\omvix-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Omvix Hub"; Filename: "{app}\omvix-hub.exe"
Name: "{group}\{cm:UninstallProgram,Omvix Hub}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Omvix Hub"; Filename: "{app}\omvix-hub.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\omvix-hub.exe"; Parameters: "--register-autostart"; Flags: runhidden waituntilterminated; Tasks: autostart
Filename: "{app}\omvix-hub.exe"; Description: "{cm:LaunchProgram,Omvix Hub}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\omvix-hub.exe"; Parameters: "{code:GetUninstallCleanupParams}"; Flags: runhidden waituntilterminated; RunOnceId: "OmvixUninstallCleanup"

[UninstallDelete]
Type: files; Name: "{app}\omvix-hub.exe.old*"
Type: files; Name: "{app}\omvix-battery-svc.exe"
Type: filesandordirs; Name: "{app}\pawnio"
Type: filesandordirs; Name: "{app}\.update_staging"

[Code]
var
  ServiceWasRunning: Boolean;
  PurgeUserData: Boolean;

procedure StopRunningGuiInstances();
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM omvix-hub.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  if ResultCode <> 128 then
  begin
    Sleep(1200);
    Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM omvix-hub.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Sleep(300);
  end;
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM omvix-cli.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
  Attempt: Integer;
  SvcStopped: Boolean;
  SvcExe, SelectedDir, ExpectedDir: String;
begin
  SelectedDir := RemoveBackslashUnlessRoot(ExpandConstant('{app}'));
  ExpectedDir := RemoveBackslashUnlessRoot(ExpandConstant('{autopf}\OmvixHub'));
  if CompareText(SelectedDir, ExpectedDir) <> 0 then
  begin
    Result := 'Omvix Hub installer must install strictly to ' + ExpectedDir + ' (custom /DIR overrides are not permitted).';
    Exit;
  end;

  ServiceWasRunning := False;
  StopRunningGuiInstances();

  SvcExe := ExpandConstant('{app}\omvix-battery-svc.exe');
  if FileExists(SvcExe) then
  begin
    SvcStopped := False;
    if Exec(ExpandConstant('{sys}\sc.exe'), 'stop OmvixBatteryService', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    begin
      if (ResultCode = 0) or (ResultCode = 1061) then
        ServiceWasRunning := True;
      if (ResultCode = 1062) or (ResultCode = 1060) then
        SvcStopped := True;
    end;
    if not SvcStopped then
    begin
      for Attempt := 1 to 20 do
      begin
        Sleep(500);
        if Exec(ExpandConstant('{sys}\sc.exe'), 'stop OmvixBatteryService', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
        begin
          if (ResultCode = 1062) or (ResultCode = 1060) then
          begin
            SvcStopped := True;
            Break;
          end;
        end;
      end;
    end;
    if not SvcStopped then
    begin
      Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM omvix-battery-svc.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
      Sleep(300);
    end;
  end;

  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
  Attempt: Integer;
  Copied: Boolean;
  MainExe, SvcExe: String;
begin
  if CurStep = ssPostInstall then
  begin
    MainExe := ExpandConstant('{app}\omvix-hub.exe');
    SvcExe := ExpandConstant('{app}\omvix-battery-svc.exe');
    if (ServiceWasRunning or FileExists(SvcExe)) and FileExists(MainExe) then
    begin
      Copied := False;
      for Attempt := 1 to 5 do
      begin
        if FileCopy(MainExe, SvcExe, False) then
        begin
          Copied := True;
          Break;
        end;
        Sleep(400);
      end;
      if not Copied then
        Log('Failed to overwrite omvix-battery-svc.exe after 5 attempts');
      if ServiceWasRunning and (Copied or FileExists(SvcExe)) then
        Exec(ExpandConstant('{sys}\sc.exe'), 'start OmvixBatteryService', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRunningGuiInstances();

    PurgeUserData := False;
    if ExpandConstant('{param:PURGEUSERDATA|0}') = '1' then
    begin
      PurgeUserData := True;
    end
    else if not UninstallSilent() then
    begin
      PurgeUserData := (SuppressibleMsgBox(ExpandConstant('{cm:UninstallPurgeUserDataPrompt}'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES);
    end;
  end;
end;

function GetUninstallCleanupParams(Param: String): String;
begin
  if PurgeUserData then
    Result := '--uninstall-cleanup --purge-user-data'
  else
    Result := '--uninstall-cleanup';
end;
