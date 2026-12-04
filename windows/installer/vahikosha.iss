; VahikoshaSetup.exe: sets up Vahikosha on a Windows PC with no command windows.
;
;   * Tally sync (always): the VahikoshaConnector service and the Vahikosha Sync tray app.
;   * Host Vahikosha on this PC (optional): the VahikoshaServer service and the Cloudflare
;     internet link (Cloudflared service). An existing hand-made server is moved in, data kept.
;
; Every part runs as a Windows service that starts with Windows, before anyone logs in, and
; keeps running when the Vahikosha Sync window or icon is closed. It never writes into Tally:
; entries go to Tally only when an Owner or Accountant presses "Push to Tally" in Vahikosha.
;
; Built by .github/workflows/windows-installer.yml:
;   iscc /DAppVersion=0.1.0 /DSourceDir=<folder with the built files> vahikosha.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist-windows"
#endif
#define DefaultAddress "https://app.vahikosha.space"

[Setup]
AppId={{6B0F3C1E-6A57-4C1B-9E0D-6A2C2B1D9A51}
AppName=Vahikosha
AppVersion={#AppVersion}
AppVerName=Vahikosha {#AppVersion}
AppPublisher=Vahikosha
AppPublisherURL={#DefaultAddress}
DefaultDirName={autopf}\Vahikosha
DefaultGroupName=Vahikosha
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=output
OutputBaseFilename=VahikoshaSetup-{#AppVersion}
SetupIconFile=assets\vahikosha.ico
UninstallDisplayIcon={app}\vahikosha-sync.exe
UninstallDisplayName=Vahikosha
WizardStyle=modern
WizardImageFile=assets\wizard-large.bmp
WizardSmallImageFile=assets\wizard-small.bmp
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Vahikosha
VersionInfoDescription=Vahikosha setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Messages]
SetupWindowTitle=Vahikosha setup
WelcomeLabel2=This sets up Vahikosha Sync on this PC. It sends Tally data to Vahikosha and runs in the background, starting with Windows.%n%nVahikosha never writes into Tally by itself. Entries go to Tally only when an Owner or Accountant presses "Push to Tally".

[Types]
Name: "tally"; Description: "Tally PC (Tally sync only)"
Name: "host"; Description: "Tally PC that also hosts Vahikosha (server and internet link)"

[Components]
Name: "sync"; Description: "Tally sync and the Vahikosha Sync icon"; Types: tally host; Flags: fixed
Name: "host"; Description: "Host Vahikosha on this PC (server and internet link)"; Types: host

[Tasks]
Name: "desktopicon"; Description: "Put a Vahikosha Sync icon on the Desktop"; GroupDescription: "Icons:"

[Dirs]
Name: "{commonappdata}\Vahikosha"
Name: "{commonappdata}\Vahikosha\setup-logs"

[Files]
Source: "{#SourceDir}\vahikosha-sync.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: sync
Source: "{#SourceDir}\vahikosha-connector.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: sync
Source: "tidy-old-files.ps1"; DestDir: "{app}\setup"; Flags: ignoreversion; Components: sync
Source: "{#SourceDir}\vahikosha-server.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: host
Source: "{#SourceDir}\cloudflared.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: host
Source: "{#SourceDir}\web\*"; DestDir: "{app}\web"; Flags: ignoreversion recursesubdirs createallsubdirs; Components: host
Source: "move-old-server.ps1"; DestDir: "{app}\setup"; Flags: ignoreversion; Components: host

[InstallDelete]
; Old web app files from an earlier version (the folder is replaced as a whole).
Type: filesandordirs; Name: "{app}\web"; Components: host

[Icons]
Name: "{group}\Vahikosha Sync"; Filename: "{app}\vahikosha-sync.exe"
Name: "{group}\Open Vahikosha"; Filename: "{code:GetAddress}"; IconFilename: "{app}\vahikosha-sync.exe"
Name: "{autodesktop}\Vahikosha Sync"; Filename: "{app}\vahikosha-sync.exe"; Tasks: desktopicon

[Registry]
; The tray icon starts for everyone who logs in to this PC (just the icon; the services run anyway).
Root: HKLM; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Vahikosha Sync"; ValueData: """{app}\vahikosha-sync.exe"" --background"; Flags: uninsdeletevalue
Root: HKLM; Subkey: "Software\Vahikosha"; Flags: uninsdeletekeyifempty
Root: HKLM; Subkey: "Software\Vahikosha"; ValueType: string; ValueName: "Address"; ValueData: "{code:GetAddress}"

[Run]
Filename: "{app}\vahikosha-sync.exe"; Description: "Open Vahikosha now"; Flags: postinstall nowait skipifsilent runasoriginaluser

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM vahikosha-sync.exe"; Flags: runhidden; RunOnceId: "KillTray"
Filename: "{app}\vahikosha-connector.exe"; Parameters: "uninstall"; Flags: runhidden; RunOnceId: "RemoveConnector"
Filename: "{sys}\sc.exe"; Parameters: "stop VahikoshaServer"; Flags: runhidden; RunOnceId: "StopServer"
Filename: "{sys}\sc.exe"; Parameters: "delete VahikoshaServer"; Flags: runhidden; RunOnceId: "RemoveServer"

[Code]
const
  ServerData = '{commonappdata}\Vahikosha\Server';
var
  AddressPage: TInputQueryWizardPage;
  HostPage: TWizardPage;
  HostPreselected: Boolean;
  TokenEdit: TNewEdit;
  MoveCheck: TNewCheckBox;
  HadTunnel, HadOldServer, HadServerService: Boolean;
  SetupCode, Notes: String;

{ ---------- small helpers ---------- }

function RunHidden(const Exe, Params: String): Integer;
var
  Code: Integer;
begin
  if not Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Code := -1;
  Log(Format('ran %s %s -> %d', [Exe, Params, Code]));
  Result := Code;
end;

function Sc(const Params: String): Integer;
begin
  Result := RunHidden(ExpandConstant('{sys}\sc.exe'), Params);
end;

function ServiceExists(const Name: String): Boolean;
begin
  Result := Sc('query ' + Name) = 0;
end;

function PowerShell(const Script, Args: String): Integer;
begin
  Result := RunHidden(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + Script + '" ' + Args);
end;

function Quote(const S: String): String;
begin
  Result := '"' + S + '"';
end;

function GetAddress(Param: String): String;
begin
  if AddressPage <> nil then
    Result := Trim(AddressPage.Values[0])
  else
    Result := '{#DefaultAddress}';
  if Result = '' then
    Result := '{#DefaultAddress}';
end;

procedure AddNote(const S: String);
begin
  if Notes <> '' then
    Notes := Notes + #13#10#13#10;
  Notes := Notes + S;
end;

{ ---------- wizard pages ---------- }

procedure InitializeWizard;
var
  Info: TNewStaticText;
  Saved: String;
begin
  HadTunnel := ServiceExists('Cloudflared');
  HadServerService := ServiceExists('VahikoshaServer');
  HadOldServer := RunHidden(ExpandConstant('{sys}\schtasks.exe'), '/Query /TN "Vahikosha Server"') = 0;

  AddressPage := CreateInputQueryPage(wpSelectComponents,
    'Vahikosha address',
    'Where this PC sends Tally data.',
    'Keep this as it is unless you were given a different address. You can change it later in Vahikosha Sync.');
  AddressPage.Add('Vahikosha address:', False);
  if not RegQueryStringValue(HKLM, 'Software\Vahikosha', 'Address', Saved) then
    Saved := '{#DefaultAddress}';
  AddressPage.Values[0] := ExpandConstant('{param:ADDRESS|' + Saved + '}');

  HostPage := CreateCustomPage(AddressPage.ID,
    'Host Vahikosha on this PC',
    'The server and the internet link.');
  Info := TNewStaticText.Create(HostPage);
  Info.Parent := HostPage.Surface;
  Info.WordWrap := True;
  Info.Width := HostPage.SurfaceWidth;
  if HadTunnel then
    Info.Caption := 'The internet link (Cloudflare) on this PC is already set up. It will be kept exactly as it is.'
  else
    Info.Caption := 'Paste the tunnel token from the Cloudflare dashboard (Zero Trust, Networks, Tunnels, your tunnel, "Install connector": the long text after "service install"). Leave it empty to set the internet link up later.';
  TokenEdit := TNewEdit.Create(HostPage);
  TokenEdit.Parent := HostPage.Surface;
  TokenEdit.Top := Info.Top + ScaleY(64);
  TokenEdit.Width := HostPage.SurfaceWidth;
  TokenEdit.Visible := not HadTunnel;
  MoveCheck := TNewCheckBox.Create(HostPage);
  MoveCheck.Parent := HostPage.Surface;
  MoveCheck.Top := TokenEdit.Top + ScaleY(40);
  MoveCheck.Width := HostPage.SurfaceWidth;
  MoveCheck.Height := ScaleY(36);
  MoveCheck.Caption := 'Move the Vahikosha server already running on this PC into the new setup (its data is copied, and the old folder is kept as a backup)';
  MoveCheck.Checked := True;
  MoveCheck.Visible := HadOldServer;

end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = HostPage.ID) and not WizardIsComponentSelected('host');
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  A: String;
begin
  Result := True;
  if CurPageID = AddressPage.ID then
  begin
    A := Lowercase(GetAddress(''));
    if (Pos('https://', A) <> 1) and (Pos('http://127.0.0.1', A) <> 1) then
    begin
      MsgBox('The address must start with https:// (for example {#DefaultAddress}).', mbError, MB_OK);
      Result := False;
    end;
  end;
end;

{ ---------- install ---------- }

procedure StopEverything;
begin
  RunHidden(ExpandConstant('{sys}\taskkill.exe'), '/F /IM vahikosha-sync.exe');
  if ServiceExists('VahikoshaConnector') then
    Sc('stop VahikoshaConnector');
  if ServiceExists('VahikoshaServer') then
    Sc('stop VahikoshaServer');
  { A connector started by hand (the old .cmd) holds the sync page's port. }
  RunHidden(ExpandConstant('{sys}\taskkill.exe'), '/F /IM vahikosha-connector.exe');
  Sleep(1500);
end;

procedure SetUpConnector;
var
  Exe: String;
begin
  Exe := ExpandConstant('{app}\vahikosha-connector.exe');
  RunHidden(Exe, 'set-address ' + Quote(GetAddress('')));
  if ServiceExists('VahikoshaConnector') then
  begin
    { Point the existing service at this copy of the program, then start it. }
    Sc('config VahikoshaConnector binPath= "\"' + Exe + '\" service" start= auto');
    Sc('start VahikoshaConnector');
  end
  else if RunHidden(Exe, 'install') <> 0 then
    AddNote('Tally sync could not be set up as a service. Run this setup again, or restart the PC and try again.');
end;

procedure SetUpServer;
var
  Exe, Data, BinPath, LogFile, CodeFile, S: String;
  Text: AnsiString;
  Code: Integer;
begin
  Exe := ExpandConstant('{app}\vahikosha-server.exe');
  Data := ExpandConstant(ServerData);
  ForceDirectories(Data);
  { sc.exe wants the inner quotes written as \" inside one quoted value. }
  BinPath := '"\"' + Exe + '\" service --web \"' + ExpandConstant('{app}\web') +
    '\" --data-dir \"' + Data + '\" --listen 127.0.0.1:8480"';
  { Its own low-privilege account (NT SERVICE\VahikoshaServer); starts at boot; restarts if it stops. }
  if ServiceExists('VahikoshaServer') then
    Sc('config VahikoshaServer binPath= ' + BinPath + ' start= delayed-auto obj= "NT SERVICE\VahikoshaServer"')
  else
    Sc('create VahikoshaServer binPath= ' + BinPath +
      ' start= delayed-auto obj= "NT SERVICE\VahikoshaServer" DisplayName= "Vahikosha Server"');
  Sc('description VahikoshaServer "Vahikosha server for this business (web app and API on 127.0.0.1:8480)."');
  Sc('failure VahikoshaServer reset= 86400 actions= restart/5000/restart/30000/restart/60000');
  { Only Windows itself, administrators and the server's own account may read the data. }
  RunHidden(ExpandConstant('{sys}\icacls.exe'), Quote(Data) +
    ' /inheritance:r /grant:r *S-1-5-18:(OI)(CI)F *S-1-5-32-544:(OI)(CI)F "NT SERVICE\VahikoshaServer:(OI)(CI)M"');

  if HadOldServer and not MoveCheck.Checked then
  begin
    AddNote('The server already running on this PC was left as it is, so the new server was installed but not started (both cannot run at once). Run this setup again and tick "Move the Vahikosha server" when you are ready.');
    Exit;
  end;
  if HadOldServer and MoveCheck.Checked then
  begin
    LogFile := ExpandConstant('{commonappdata}\Vahikosha\setup-logs\move-old-server-') +
      GetDateTimeString('yyyymmdd-hhnnss', #0, #0) + '.log';
    Code := PowerShell(ExpandConstant('{app}\setup\move-old-server.ps1'),
      '-ServerExe ' + Quote(Exe) + ' -NewDataDir ' + Quote(Data) + ' -LogFile ' + Quote(LogFile));
    if Code = 0 then
      AddNote('Your existing Vahikosha data was moved into the new setup. The old folder was kept as a backup.')
    else if Code = 1 then
    begin
      AddNote('Moving the existing server did not work, so it was left running exactly as before. Nothing was lost. Details: ' + LogFile);
      Exit;
    end
    else if Code = 10 then
    begin
      { Never start an empty new server beside the old one: it would make a fresh database and
        then fail, because the old server still holds the port. }
      AddNote('Setup could not find the data of the server already running on this PC, so it was left running and the new server was not started. Nothing was lost. Details: ' + LogFile);
      Exit;
    end;
  end;

  if not FileExists(Data + '\db\office.vkdb') then
  begin
    { A brand-new server: make the one-time setup code now so it can be shown on the last page. }
    CodeFile := ExpandConstant('{tmp}\setup-code.txt');
    RunHidden(ExpandConstant('{cmd}'), '/C "' + Quote(Exe) + ' setup-code --data-dir ' + Quote(Data) +
      ' > ' + Quote(CodeFile) + '"');
    if LoadStringFromFile(CodeFile, Text) then
    begin
      S := String(Text);
      if Pos('Setup code: ', S) = 1 then
      begin
        SetupCode := Trim(Copy(S, 13, 11));
        AddNote('This is a new Vahikosha. Open ' + GetAddress('') + ', choose "Set up Vahikosha" and type this one-time setup code: ' + SetupCode);
      end;
    end;
  end;
  Sc('start VahikoshaServer');
end;

procedure SetUpTunnel;
var
  Token: String;
begin
  if HadTunnel then
  begin
    Sc('start Cloudflared');
    Exit;
  end;
  Token := Trim(TokenEdit.Text);
  if Token = '' then
  begin
    AddNote('The internet link was not set up (no tunnel token). Run this setup again with the token when you are ready.');
    Exit;
  end;
  if RunHidden(ExpandConstant('{app}\cloudflared.exe'), 'service install ' + Token) = 0 then
    RegWriteStringValue(HKLM, 'Software\Vahikosha', 'InstalledCloudflared', '1')
  else
    AddNote('The internet link could not be set up. Check the tunnel token and run this setup again.');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
    StopEverything
  else if CurStep = ssPostInstall then
  begin
    WizardForm.StatusLabel.Caption := 'Starting Tally sync...';
    SetUpConnector;
    if WizardIsComponentSelected('host') then
    begin
      WizardForm.StatusLabel.Caption := 'Starting the Vahikosha server...';
      SetUpServer;
      WizardForm.StatusLabel.Caption := 'Starting the internet link...';
      SetUpTunnel;
    end;
    PowerShell(ExpandConstant('{app}\setup\tidy-old-files.ps1'),
      '-KeepIn ' + Quote(ExpandConstant('{commonappdata}\Vahikosha\old-setup\desktop-files')));
  end;
end;

procedure CurPageChanged(CurPageID: Integer);
var
  T: String;
begin
  { A PC that already runs the server, the tunnel or the old log-on task gets "hosts Vahikosha"
    picked. Done when the page shows (the list is not ready yet in InitializeWizard). }
  if (CurPageID = wpSelectComponents) and not HostPreselected then
  begin
    HostPreselected := True;
    if HadOldServer or HadServerService or HadTunnel then
    begin
      WizardForm.TypesCombo.ItemIndex := 1;
      WizardForm.TypesCombo.OnChange(WizardForm.TypesCombo);
      WizardSelectComponents('host');
    end;
  end;
  if CurPageID = wpFinished then
  begin
    T := 'Vahikosha Sync is installed. It runs in the background and starts with Windows, even when its window and icon are closed.' + #13#10#13#10 +
      'To link this PC: right-click the Vahikosha icon by the clock, choose Tally Sync settings, then type the link code from Vahikosha (Tally, then "Link the Tally PC").';
    if Notes <> '' then
      T := T + #13#10#13#10 + Notes;
    WizardForm.FinishedLabel.Caption := T;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Mine: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    { Remove the internet link only if this setup put it there; data folders are always kept. }
    if RegQueryStringValue(HKLM, 'Software\Vahikosha', 'InstalledCloudflared', Mine) and (Mine = '1') then
    begin
      RunHidden(ExpandConstant('{app}\cloudflared.exe'), 'service uninstall');
      RegDeleteValue(HKLM, 'Software\Vahikosha', 'InstalledCloudflared');
    end;
  end;
end;
