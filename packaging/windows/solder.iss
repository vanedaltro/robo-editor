; The Windows installer. Built with: iscc /DVersion=0.1.0 /DBin=C:\programs /DOut=C:\out solder.iss
[Setup]
AppId={{8E0C3F52-5F0B-4B7E-9A43-2D0E6B1C7A10}
AppName=Solder
AppVersion={#Version}
AppPublisher=Solder
AppPublisherURL=https://vanedaltro.github.io/robo-editor/
DefaultDirName={autopf}\Solder
DefaultGroupName=Solder
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
; Without administrator rights it goes into the user's own folder.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\solder.ico
UninstallDisplayIcon={app}\solder.exe
WizardStyle=modern
ChangesEnvironment=yes
OutputDir={#Out}
OutputBaseFilename=solder-{#Version}-windows-x64-setup

[Tasks]
Name: desktopicon; Description: "Put an icon on the desktop"
Name: path; Description: "Add solder-cli to the PATH, for use in terminals"; Flags: unchecked

[Files]
Source: "{#Bin}\solder.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\solder-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"
Source: "..\..\THIRD-PARTY.md"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\Solder"; Filename: "{app}\solder.exe"
Name: "{autodesktop}\Solder"; Filename: "{app}\solder.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "{code:EnvKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: path; Check: NotOnPath

[Run]
Filename: "{app}\solder.exe"; Description: "Start Solder"; Flags: nowait postinstall skipifsilent

[Code]
function EnvKey(Param: String): String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function NotOnPath: Boolean;
var
  Path: String;
begin
  Result := not RegQueryStringValue(HKA, EnvKey(''), 'Path', Path) or (Pos(';' + ExpandConstant('{app}') + ';', ';' + Path + ';') = 0);
end;
