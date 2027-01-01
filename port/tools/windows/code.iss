; RSCode's user and system installers, from upstream build/win32/code.iss.
; Built by port/tools/windows/user-setup for one packaged architecture.
#if InstallTarget == "system"
  #define SetupName "SystemSetup"
  #define PathFlags "; Flags: preservestringtype"
  #define AppId Arch == "arm64" ? "{{96309A7C-9550-4B14-A754-BD1BA9B82DC8}" : "{{CD9DBE94-3332-47DC-BB79-B1254C595EE0}"
  #define EnvKey "System\CurrentControlSet\Control\Session Manager\Environment"
  #define OwnershipKey "Software\" + NameShort + "\SystemSetup"
#else
  #define SetupName "UserSetup"
  #define PathFlags ""
  #define AppId Arch == "arm64" ? "{{F8F0DCDE-7FF8-4EA7-ACCD-EC89BD74389B}" : "{{E0BD6F48-F8CA-41CD-B30A-442D302CE819}"
  #define EnvKey "Environment"
#endif
#define RegValueName NameShort
#define ProtocolKey "Software\Classes\" + UrlProtocol

[Setup]
AppId={#AppId}
AppName={#NameLong}
AppVerName={#NameLong} {#Version}
AppPublisher={#NameLong}
AppPublisherURL=https://github.com/rokartur/rscode
AppSupportURL=https://github.com/rokartur/rscode/issues
AppUpdatesURL=https://github.com/rokartur/rscode/releases
DefaultGroupName={#NameLong}
AllowNoIcons=yes
OutputDir={#OutputDir}
OutputBaseFilename={#NameShort}{#SetupName}-{#Arch}-{#Version}
Compression=lzma2
SolidCompression=yes
SetupIconFile={#RepoDir}\port\AppIcon.ico
UninstallDisplayIcon={app}\{#ApplicationName}.exe
#if InstallTarget == "system"
UninstallDisplayName={#NameLong} {#Version} (All Users)
#endif
ChangesEnvironment=true
ChangesAssociations=true
MinVersion=10.0
SourceDir={#SourceDir}
AppVersion={#Version}
VersionInfoVersion={#RawVersion}
ArchitecturesAllowed={#Arch == "arm64" ? "arm64" : "x64compatible and not arm64"}
ArchitecturesInstallIn64BitMode={#Arch == "arm64" ? "arm64" : "x64compatible"}
WizardStyle=modern
WizardImageFile={#RepoDir}\port\assets\wizard.bmp
WizardSmallImageFile={#RepoDir}\port\assets\wizard-small.bmp
WizardImageStretch=yes
DisableWelcomePage=no
CloseApplications=force
DefaultDirName={autopf}\{#NameLong}
PrivilegesRequired={#InstallTarget == "system" ? "admin" : "lowest"}
LicenseFile={#RepoDir}\LICENSE.txt

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl,{#Upstream}\build\win32\i18n\messages.en.isl"

#if InstallTarget == "user"
[UninstallDelete]
Type: filesandordirs; Name: "{app}\bin"
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addcontextmenufiles"; Description: "{cm:AddContextMenuFiles,{#NameShort}}"; GroupDescription: "{cm:Other}"; Flags: unchecked
Name: "addcontextmenufolders"; Description: "{cm:AddContextMenuFolders,{#NameShort}}"; GroupDescription: "{cm:Other}"; Flags: unchecked
Name: "associatewithfiles"; Description: "{cm:AssociateWithFiles,{#NameShort}}"; GroupDescription: "{cm:Other}"
Name: "addtopath"; Description: "{cm:AddToPath}"; GroupDescription: "{cm:Other}"
#if InstallTarget == "user"
Name: "runcode"; Description: "{cm:RunAfter,{#NameShort}}"; GroupDescription: "{cm:Other}"; Check: WizardSilent
#endif

[Files]
Source: "*"; Excludes: "\resources\app\product.json"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#ProductFile}"; DestDir: "{app}\resources\app"; Flags: ignoreversion

[Icons]
Name: "{group}\{#NameLong}"; Filename: "{app}\{#ApplicationName}.exe"
Name: "{autodesktop}\{#NameLong}"; Filename: "{app}\{#ApplicationName}.exe"; Tasks: desktopicon

#if InstallTarget == "user"
[Run]
Filename: "{app}\{#ApplicationName}.exe"; Description: "{cm:LaunchProgram,{#NameLong}}"; Tasks: runcode; Flags: nowait postinstall; Check: WizardSilent
Filename: "{app}\{#ApplicationName}.exe"; Description: "{cm:LaunchProgram,{#NameLong}}"; Flags: nowait postinstall; Check: not WizardSilent
#endif

[Registry]
Root: HKA; Subkey: "Software\Classes\*\shell\{#RegValueName}"; ValueType: expandsz; ValueName: ""; ValueData: "{cm:OpenWithCodeContextMenu,{#NameShort}}"; Tasks: addcontextmenufiles; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\*\shell\{#RegValueName}"; ValueType: expandsz; ValueName: "Icon"; ValueData: "{app}\{#ApplicationName}.exe"; Tasks: addcontextmenufiles
Root: HKA; Subkey: "Software\Classes\*\shell\{#RegValueName}\command"; ValueType: expandsz; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: addcontextmenufiles
Root: HKA; Subkey: "Software\Classes\directory\shell\{#RegValueName}"; ValueType: expandsz; ValueName: ""; ValueData: "{cm:OpenWithCodeContextMenu,{#NameShort}}"; Tasks: addcontextmenufolders; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\directory\shell\{#RegValueName}"; ValueType: expandsz; ValueName: "Icon"; ValueData: "{app}\{#ApplicationName}.exe"; Tasks: addcontextmenufolders
Root: HKA; Subkey: "Software\Classes\directory\shell\{#RegValueName}\command"; ValueType: expandsz; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%V"""; Tasks: addcontextmenufolders
Root: HKA; Subkey: "Software\Classes\directory\background\shell\{#RegValueName}"; ValueType: expandsz; ValueName: ""; ValueData: "{cm:OpenWithCodeContextMenu,{#NameShort}}"; Tasks: addcontextmenufolders; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\directory\background\shell\{#RegValueName}"; ValueType: expandsz; ValueName: "Icon"; ValueData: "{app}\{#ApplicationName}.exe"; Tasks: addcontextmenufolders
Root: HKA; Subkey: "Software\Classes\directory\background\shell\{#RegValueName}\command"; ValueType: expandsz; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%V"""; Tasks: addcontextmenufolders
Root: HKA; Subkey: "Software\Classes\Drive\shell\{#RegValueName}"; ValueType: expandsz; ValueName: ""; ValueData: "{cm:OpenWithCodeContextMenu,{#NameShort}}"; Tasks: addcontextmenufolders; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Drive\shell\{#RegValueName}"; ValueType: expandsz; ValueName: "Icon"; ValueData: "{app}\{#ApplicationName}.exe"; Tasks: addcontextmenufolders
Root: HKA; Subkey: "Software\Classes\Drive\shell\{#RegValueName}\command"; ValueType: expandsz; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%V"""; Tasks: addcontextmenufolders

Root: HKA; Subkey: "Software\Classes\.ascx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ascx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ascx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ascx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,ASCX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ascx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\xml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ascx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ascx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.asp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.asp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.asp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.asp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,ASP}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.asp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.asp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.asp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.aspx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.aspx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.aspx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.aspx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,ASPX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.aspx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.aspx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.aspx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bash"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bash}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_login\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_login\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bash_login"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_login"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bash Login}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_login\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_login\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_login\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_logout\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_logout\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bash_logout"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_logout"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bash Logout}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_logout\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_logout\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_logout\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bash_profile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bash_profile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_profile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bash Profile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_profile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_profile\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_profile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bashrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bashrc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bashrc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bashrc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bash RC}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bashrc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bashrc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bashrc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bib\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bib\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bib"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bib"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,BibTeX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bib\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bib\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bib\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bowerrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bowerrc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bowerrc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bowerrc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Bower RC}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bowerrc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\bower.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bowerrc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bowerrc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.c++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.c++\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.c++"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c++"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c++\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c++\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.c\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.c\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.c"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\c.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cfg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cfg\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cfg"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cfg"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Configuration}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cfg\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cfg\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cfg\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cjs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cjs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cjs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JavaScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cjs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\javascript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cjs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cjs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.clj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.clj\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.clj"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clj"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Clojure}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clj\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clj\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clj\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cljs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cljs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cljs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,ClojureScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cljx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cljx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cljx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CLJX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.clojure\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.clojure\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.clojure"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clojure"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Clojure}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clojure\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clojure\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clojure\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cls\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cls\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cls"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cls"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,LaTeX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cls\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cls\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cls\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.code-workspace\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.code-workspace\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.code-workspace"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.code-workspace"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Code Workspace}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.code-workspace\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\code.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.code-workspace\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.code-workspace\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cmake\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cmake\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cmake"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmake"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CMake}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmake\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmake\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmake\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.coffee\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.coffee\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.coffee"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.coffee"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CoffeeScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.coffee\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.coffee\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.coffee\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.config\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.config\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.config"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.config"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Configuration}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.config\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.config\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.config\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.containerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.containerfile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.containerfile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.containerfile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Containerfile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.containerfile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.containerfile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cpp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cpp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cpp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cpp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cpp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cpp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C#}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\csharp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cshtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cshtml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cshtml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cshtml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CSHTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cshtml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cshtml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cshtml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csproj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csproj\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.csproj"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csproj"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C# Project}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csproj\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\xml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csproj\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csproj\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.css\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.css\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.css"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.css"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CSS}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.css\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\css.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.css\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.css\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.csv"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csv"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Comma Separated Values}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csv\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csv\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csv\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.csx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.csx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C# Script}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\csharp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ctp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ctp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ctp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ctp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,CakePHP Template}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ctp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ctp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ctp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cxx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cxx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cxx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cxx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cxx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cxx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dart\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dart\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.dart"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dart"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Dart}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dart\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dart\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dart\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.diff\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.diff\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.diff"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.diff"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Diff}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.diff\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.diff\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.diff\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dockerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dockerfile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.dockerfile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dockerfile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Dockerfile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dockerfile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dockerfile\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dockerfile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dot\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dot\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.dot"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dot"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Dot}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dot\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dot\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dot\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dtd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dtd\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.dtd"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dtd"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Document Type Definition}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dtd\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\xml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dtd\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dtd\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.editorconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.editorconfig\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.editorconfig"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.editorconfig"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Editor Config}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.editorconfig\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.editorconfig\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.editorconfig\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.edn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.edn\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.edn"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.edn"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Extensible Data Notation}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.edn\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.edn\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.edn\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.erb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.erb\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.erb"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erb"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Ruby}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erb\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\ruby.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erb\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erb\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.eyaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.eyaml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.eyaml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyaml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Hiera Eyaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyaml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\yaml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyaml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyaml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.eyml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.eyml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.eyml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Hiera Eyaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\yaml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.fs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,F#}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsi\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.fsi"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsi"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,F# Signature}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsi\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsi\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsi\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsscript\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsscript\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.fsscript"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsscript"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,F# Script}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsscript\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsscript\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsscript\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fsx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.fsx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,F# Script}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gemspec\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gemspec\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.gemspec"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gemspec"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Gemspec}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gemspec\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\ruby.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gemspec\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gemspec\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitattributes\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitattributes\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.gitattributes"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Git Attributes}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes"; ValueType: string; ValueName: "AlwaysShowExt"; ValueData: ""; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitconfig\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.gitconfig"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Git Config}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig"; ValueType: string; ValueName: "AlwaysShowExt"; ValueData: ""; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gitignore\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.gitignore"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Git Ignore}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore"; ValueType: string; ValueName: "AlwaysShowExt"; ValueData: ""; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.go\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.go\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.go"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.go"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Go}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.go\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\go.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.go\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.go\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gradle\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.gradle\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.gradle"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gradle"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Gradle}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gradle\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gradle\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gradle\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.groovy\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.groovy\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.groovy"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.groovy"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Groovy}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.groovy\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.groovy\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.groovy\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.h\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.h\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.h"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C Header}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\c.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.handlebars\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.handlebars\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.handlebars"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.handlebars"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Handlebars}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.handlebars\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.handlebars\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.handlebars\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hbs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hbs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.hbs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hbs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Handlebars}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hbs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hbs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hbs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.h++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.h++\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.h++"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h++"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++ Header}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h++\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h++\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hh\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.hh"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hh"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++ Header}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hh\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hh\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hh\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hpp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.hpp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hpp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++ Header}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hpp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hpp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hpp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.htm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.htm\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.htm"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.htm"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,HTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.htm\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.htm\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.htm\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.html\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.html\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.html"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.html"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,HTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.html\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.html\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.html\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hxx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.hxx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hxx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,C++ Header}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hxx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\cpp.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hxx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hxx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ini\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ini\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ini"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ini"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,INI}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ini\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\config.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ini\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ini\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ipynb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ipynb\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ipynb"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ipynb"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Jupyter}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ipynb\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\python.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ipynb\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ipynb\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jade\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jade\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jade"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jade"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Jade}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jade\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\jade.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jade\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jade\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jav\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jav\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jav"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jav"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Java}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jav\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\java.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jav\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jav\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.java\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.java\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.java"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.java"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Java}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.java\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\java.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.java\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.java\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.js\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.js\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.js"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.js"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JavaScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.js\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\javascript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.js\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.js\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jsx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jsx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JavaScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\react.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jscsrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jscsrc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jscsrc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jscsrc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JSCS RC}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jscsrc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\javascript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jscsrc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jscsrc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jshintrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jshintrc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jshintrc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshintrc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JSHint RC}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshintrc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\javascript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshintrc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshintrc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jshtm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jshtm\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jshtm"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshtm"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JavaScript HTML Template}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshtm\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshtm\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshtm\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.json"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.json"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JSON}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.json\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\json.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.json\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.json\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jsp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jsp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jsp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Java Server Pages}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.less\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.less\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.less"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.less"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,LESS}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.less\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\less.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.less\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.less\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.log"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.log"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Log file}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.log\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.log\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.log\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.lua\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.lua\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.lua"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.lua"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Lua}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.lua\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.lua\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.lua\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.m\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.m\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.m"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.m"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Objective C}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.m\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.m\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.m\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.makefile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.makefile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.makefile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.makefile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Makefile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.makefile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.makefile\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.makefile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.markdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.markdown"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.markdown\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.markdown\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.markdown\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.md"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.md"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.md\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.md\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.md\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdoc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdoc\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mdoc"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdoc"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,MDoc}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdoc\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdoc\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdoc\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdown\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mdown"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdown"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdown\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdown\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdown\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdtext\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdtext\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mdtext"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtext"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtext\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtext\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtext\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdtxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdtxt\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mdtxt"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtxt"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtxt\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtxt\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtxt\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdwn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mdwn\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mdwn"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdwn"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdwn\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdwn\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdwn\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mk\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mk\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mk"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mk"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Makefile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mk\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mk\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mk\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mkd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mkd\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mkd"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkd"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkd\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkd\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkd\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mkdn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mkdn\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mkdn"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkdn"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Markdown}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkdn\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\markdown.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkdn\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkdn\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,OCaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mli\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mli\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mli"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mli"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,OCaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mli\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mli\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mli\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mjs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mjs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mjs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,JavaScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mjs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\javascript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mjs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mjs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.npmignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.npmignore\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.npmignore"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,NPM Ignore}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore"; ValueType: string; ValueName: "AlwaysShowExt"; ValueData: ""; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.php"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.php"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,PHP}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.php\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\php.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.php\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.php\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.phtml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.phtml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,PHP HTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.phtml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.phtml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.phtml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pl\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pl"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pl6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pl6\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pl6"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl6"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl 6}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl6\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl6\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl6\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.plist\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.plist\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.plist"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.plist"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Properties file}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.plist\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.plist\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.plist\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pm\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pm"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl Module}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pm6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pm6\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pm6"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm6"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl 6 Module}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm6\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm6\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm6\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pod\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pod\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pod"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pod"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl POD}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pod\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pod\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pod\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pp\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pp"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pp"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pp\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pp\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pp\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.profile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.profile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.profile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Profile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.profile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.profile\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.profile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.properties\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.properties\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.properties"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.properties"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Properties}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.properties\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.properties\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.properties\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ps1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ps1\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ps1"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ps1"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,PowerShell}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ps1\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\powershell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ps1\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ps1\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psd1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psd1\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.psd1"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psd1"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,PowerShell Module Manifest}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psd1\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\powershell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psd1\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psd1\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psgi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psgi\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.psgi"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psgi"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl CGI}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psgi\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psgi\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psgi\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psm1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.psm1\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.psm1"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psm1"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,PowerShell Module}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psm1\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\powershell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psm1\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psm1\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.py\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.py\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.py"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.py"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Python}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.py\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\python.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.py\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.py\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pyi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pyi\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pyi"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyi"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Python}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyi\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\python.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyi\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyi\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.r\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.r\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.r"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.r"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,R}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.r\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.r\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.r\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rb\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rb"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rb"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Ruby}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rb\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\ruby.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rb\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rb\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rhistory\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rhistory\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rhistory"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rhistory"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,R History}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rhistory\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rhistory\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rhistory\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rprofile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rprofile\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rprofile"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rprofile"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,R Profile}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rprofile\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rprofile\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rprofile\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Rust}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rst\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rst\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rst"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rst"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Restructured Text}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rst\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rst\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rst\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.rt\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.rt"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rt"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Rich Text}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rt\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rt\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rt\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sass\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sass\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.sass"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sass"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Sass}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sass\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\sass.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sass\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sass\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.scss\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.scss\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.scss"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scss"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Sass}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scss\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\sass.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scss\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scss\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sh\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.sh"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sh"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,SH}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sh\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sh\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sh\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.shtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.shtml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.shtml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.shtml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,SHTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.shtml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.shtml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.shtml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sql\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sql\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.sql"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sql"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,SQL}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sql\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\sql.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sql\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sql\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.svg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.svg\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.svg"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.svg"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,SVG}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.svg\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.svg\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.svg\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.t\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.t\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.t"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.t"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Perl}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.t\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.t\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.t\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.tex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.tex\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.tex"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tex"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,LaTeX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tex\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tex\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tex\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ts\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ts"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ts"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,TypeScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ts\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\typescript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ts\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ts\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.toml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.toml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.toml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.toml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Toml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.toml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.toml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.toml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.tsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.tsx\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.tsx"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tsx"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,TypeScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tsx\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\react.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tsx\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tsx\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.txt"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.txt"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Text}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.txt\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.txt\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.txt\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.vb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.vb\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.vb"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vb"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Visual Basic}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vb\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vb\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vb\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.vue\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.vue\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.vue"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vue"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,VUE}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vue\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\vue.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vue\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vue\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxi\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.wxi"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxi"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,WiX Include}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxi\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxi\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxi\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxl\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.wxl"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxl"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,WiX Localization}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxl\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxl\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxl\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.wxs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.wxs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,WiX}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xaml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.xaml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xaml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,XAML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xaml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\xml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xaml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xaml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xhtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xhtml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.xhtml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xhtml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,HTML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xhtml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\html.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xhtml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xhtml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.xml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.xml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,XML}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\xml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.yaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.yaml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.yaml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yaml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Yaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yaml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\yaml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yaml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yaml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.yml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.yml\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.yml"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yml"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Yaml}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yml\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\yaml.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yml\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yml\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.zsh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.zsh\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.zsh"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zsh"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,ZSH}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zsh\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zsh\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zsh\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles
; Programming types upstream does not register, same OpenWithProgids shape.

Root: HKA; Subkey: "Software\Classes\.bat\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.bat\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.bat"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bat"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Batch}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bat\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bat\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bat\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.cmd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cmd\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cmd"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmd"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Batch}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmd\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmd\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmd\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.cts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.cts\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.cts"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cts"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,TypeScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cts\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\typescript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cts\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cts\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.dxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.dxt\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.dxt"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dxt"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,DXT}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dxt\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dxt\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dxt\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.ex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.ex\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.ex"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ex"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Elixir}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ex\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ex\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ex\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.exs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.exs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.exs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.exs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Elixir}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.exs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.exs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.exs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.erl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.erl\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.erl"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erl"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Erlang}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erl\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erl\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erl\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.fish\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.fish\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.fish"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fish"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Fish}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fish\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\shell.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fish\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fish\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.hs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.hs\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.hs"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hs"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Haskell}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hs\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hs\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hs\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.jl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.jl\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.jl"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jl"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Julia}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jl\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jl\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jl\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.kt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.kt\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.kt"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kt"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Kotlin}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kt\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kt\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kt\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.kts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.kts\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.kts"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kts"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Kotlin}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kts\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kts\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kts\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.mts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.mts\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.mts"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mts"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,TypeScript}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mts\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\typescript.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mts\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mts\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.nim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.nim\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.nim"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.nim"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Nim}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.nim\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.nim\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.nim\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.pyw\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.pyw\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.pyw"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyw"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Python}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyw\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\python.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyw\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyw\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.scala\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.scala\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.scala"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scala"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Scala}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scala\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scala\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scala\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.sol\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.sol\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.sol"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sol"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Solidity}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sol\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sol\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sol\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.swift\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.swift\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.swift"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.swift"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Swift}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.swift\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.swift\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.swift\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.vim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.vim\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.vim"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vim"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Vim}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vim\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vim\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vim\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles


Root: HKA; Subkey: "Software\Classes\.zig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue uninsdeletevalue; Tasks: associatewithfiles

Root: HKA; Subkey: "Software\Classes\.zig\OpenWithProgids"; ValueType: string; ValueName: "{#RegValueName}.zig"; ValueData: ""; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zig"; ValueType: string; ValueName: ""; ValueData: "{cm:SourceFile,Zig}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zig\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\resources\app\resources\win32\default.ico"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zig\shell\open"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\{#ApplicationName}.exe"""; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zig\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#ApplicationName}.exe"" ""%1"""; Tasks: associatewithfiles

; Default Programs registration: RegisteredApplications and Capabilities\FileAssociations make
; Default apps list RSCode for the same extensions OpenWithProgids offers in Open with.
; Nothing writes UserChoice or an extension key default value, so the default stays the user choice.
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#RegValueName}"; ValueData: "Software\{#RegValueName}\Capabilities"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#NameLong}"; Flags: uninsdeletekey; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "{#NameLong} code editor"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: "{app}\{#ApplicationName}.exe,0"; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ascx"; ValueData: "{#RegValueName}.ascx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".asp"; ValueData: "{#RegValueName}.asp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".aspx"; ValueData: "{#RegValueName}.aspx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bash"; ValueData: "{#RegValueName}.bash"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bash_login"; ValueData: "{#RegValueName}.bash_login"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bash_logout"; ValueData: "{#RegValueName}.bash_logout"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bash_profile"; ValueData: "{#RegValueName}.bash_profile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bashrc"; ValueData: "{#RegValueName}.bashrc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bib"; ValueData: "{#RegValueName}.bib"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bowerrc"; ValueData: "{#RegValueName}.bowerrc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".c++"; ValueData: "{#RegValueName}.c++"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".c"; ValueData: "{#RegValueName}.c"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cc"; ValueData: "{#RegValueName}.cc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cfg"; ValueData: "{#RegValueName}.cfg"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cjs"; ValueData: "{#RegValueName}.cjs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".clj"; ValueData: "{#RegValueName}.clj"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cljs"; ValueData: "{#RegValueName}.cljs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cljx"; ValueData: "{#RegValueName}.cljx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".clojure"; ValueData: "{#RegValueName}.clojure"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cls"; ValueData: "{#RegValueName}.cls"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".code-workspace"; ValueData: "{#RegValueName}.code-workspace"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cmake"; ValueData: "{#RegValueName}.cmake"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".coffee"; ValueData: "{#RegValueName}.coffee"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".config"; ValueData: "{#RegValueName}.config"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".containerfile"; ValueData: "{#RegValueName}.containerfile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cpp"; ValueData: "{#RegValueName}.cpp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cs"; ValueData: "{#RegValueName}.cs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cshtml"; ValueData: "{#RegValueName}.cshtml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".csproj"; ValueData: "{#RegValueName}.csproj"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".css"; ValueData: "{#RegValueName}.css"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".csv"; ValueData: "{#RegValueName}.csv"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".csx"; ValueData: "{#RegValueName}.csx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ctp"; ValueData: "{#RegValueName}.ctp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cxx"; ValueData: "{#RegValueName}.cxx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dart"; ValueData: "{#RegValueName}.dart"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".diff"; ValueData: "{#RegValueName}.diff"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dockerfile"; ValueData: "{#RegValueName}.dockerfile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dot"; ValueData: "{#RegValueName}.dot"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dtd"; ValueData: "{#RegValueName}.dtd"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".editorconfig"; ValueData: "{#RegValueName}.editorconfig"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".edn"; ValueData: "{#RegValueName}.edn"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".erb"; ValueData: "{#RegValueName}.erb"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".eyaml"; ValueData: "{#RegValueName}.eyaml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".eyml"; ValueData: "{#RegValueName}.eyml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".fs"; ValueData: "{#RegValueName}.fs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".fsi"; ValueData: "{#RegValueName}.fsi"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".fsscript"; ValueData: "{#RegValueName}.fsscript"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".fsx"; ValueData: "{#RegValueName}.fsx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gemspec"; ValueData: "{#RegValueName}.gemspec"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gitattributes"; ValueData: "{#RegValueName}.gitattributes"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gitconfig"; ValueData: "{#RegValueName}.gitconfig"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gitignore"; ValueData: "{#RegValueName}.gitignore"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".go"; ValueData: "{#RegValueName}.go"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".gradle"; ValueData: "{#RegValueName}.gradle"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".groovy"; ValueData: "{#RegValueName}.groovy"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".h"; ValueData: "{#RegValueName}.h"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".handlebars"; ValueData: "{#RegValueName}.handlebars"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".hbs"; ValueData: "{#RegValueName}.hbs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".h++"; ValueData: "{#RegValueName}.h++"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".hh"; ValueData: "{#RegValueName}.hh"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".hpp"; ValueData: "{#RegValueName}.hpp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".htm"; ValueData: "{#RegValueName}.htm"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".html"; ValueData: "{#RegValueName}.html"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".hxx"; ValueData: "{#RegValueName}.hxx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ini"; ValueData: "{#RegValueName}.ini"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ipynb"; ValueData: "{#RegValueName}.ipynb"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jade"; ValueData: "{#RegValueName}.jade"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jav"; ValueData: "{#RegValueName}.jav"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".java"; ValueData: "{#RegValueName}.java"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".js"; ValueData: "{#RegValueName}.js"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jsx"; ValueData: "{#RegValueName}.jsx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jscsrc"; ValueData: "{#RegValueName}.jscsrc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jshintrc"; ValueData: "{#RegValueName}.jshintrc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jshtm"; ValueData: "{#RegValueName}.jshtm"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".json"; ValueData: "{#RegValueName}.json"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jsp"; ValueData: "{#RegValueName}.jsp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".less"; ValueData: "{#RegValueName}.less"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".log"; ValueData: "{#RegValueName}.log"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".lua"; ValueData: "{#RegValueName}.lua"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".m"; ValueData: "{#RegValueName}.m"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".makefile"; ValueData: "{#RegValueName}.makefile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".markdown"; ValueData: "{#RegValueName}.markdown"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".md"; ValueData: "{#RegValueName}.md"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdoc"; ValueData: "{#RegValueName}.mdoc"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdown"; ValueData: "{#RegValueName}.mdown"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdtext"; ValueData: "{#RegValueName}.mdtext"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdtxt"; ValueData: "{#RegValueName}.mdtxt"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mdwn"; ValueData: "{#RegValueName}.mdwn"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mk"; ValueData: "{#RegValueName}.mk"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mkd"; ValueData: "{#RegValueName}.mkd"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mkdn"; ValueData: "{#RegValueName}.mkdn"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ml"; ValueData: "{#RegValueName}.ml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mli"; ValueData: "{#RegValueName}.mli"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mjs"; ValueData: "{#RegValueName}.mjs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".npmignore"; ValueData: "{#RegValueName}.npmignore"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".php"; ValueData: "{#RegValueName}.php"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".phtml"; ValueData: "{#RegValueName}.phtml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pl"; ValueData: "{#RegValueName}.pl"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pl6"; ValueData: "{#RegValueName}.pl6"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".plist"; ValueData: "{#RegValueName}.plist"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pm"; ValueData: "{#RegValueName}.pm"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pm6"; ValueData: "{#RegValueName}.pm6"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pod"; ValueData: "{#RegValueName}.pod"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pp"; ValueData: "{#RegValueName}.pp"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".profile"; ValueData: "{#RegValueName}.profile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".properties"; ValueData: "{#RegValueName}.properties"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ps1"; ValueData: "{#RegValueName}.ps1"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".psd1"; ValueData: "{#RegValueName}.psd1"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".psgi"; ValueData: "{#RegValueName}.psgi"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".psm1"; ValueData: "{#RegValueName}.psm1"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".py"; ValueData: "{#RegValueName}.py"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pyi"; ValueData: "{#RegValueName}.pyi"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".r"; ValueData: "{#RegValueName}.r"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rb"; ValueData: "{#RegValueName}.rb"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rhistory"; ValueData: "{#RegValueName}.rhistory"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rprofile"; ValueData: "{#RegValueName}.rprofile"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rs"; ValueData: "{#RegValueName}.rs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rst"; ValueData: "{#RegValueName}.rst"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".rt"; ValueData: "{#RegValueName}.rt"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".sass"; ValueData: "{#RegValueName}.sass"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".scss"; ValueData: "{#RegValueName}.scss"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".sh"; ValueData: "{#RegValueName}.sh"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".shtml"; ValueData: "{#RegValueName}.shtml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".sql"; ValueData: "{#RegValueName}.sql"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".svg"; ValueData: "{#RegValueName}.svg"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".t"; ValueData: "{#RegValueName}.t"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tex"; ValueData: "{#RegValueName}.tex"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ts"; ValueData: "{#RegValueName}.ts"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".toml"; ValueData: "{#RegValueName}.toml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".tsx"; ValueData: "{#RegValueName}.tsx"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".txt"; ValueData: "{#RegValueName}.txt"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".vb"; ValueData: "{#RegValueName}.vb"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".vue"; ValueData: "{#RegValueName}.vue"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".wxi"; ValueData: "{#RegValueName}.wxi"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".wxl"; ValueData: "{#RegValueName}.wxl"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".wxs"; ValueData: "{#RegValueName}.wxs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xaml"; ValueData: "{#RegValueName}.xaml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xhtml"; ValueData: "{#RegValueName}.xhtml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".xml"; ValueData: "{#RegValueName}.xml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".yaml"; ValueData: "{#RegValueName}.yaml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".yml"; ValueData: "{#RegValueName}.yml"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".zsh"; ValueData: "{#RegValueName}.zsh"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".bat"; ValueData: "{#RegValueName}.bat"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cmd"; ValueData: "{#RegValueName}.cmd"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cts"; ValueData: "{#RegValueName}.cts"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".dxt"; ValueData: "{#RegValueName}.dxt"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".ex"; ValueData: "{#RegValueName}.ex"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".exs"; ValueData: "{#RegValueName}.exs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".erl"; ValueData: "{#RegValueName}.erl"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".fish"; ValueData: "{#RegValueName}.fish"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".hs"; ValueData: "{#RegValueName}.hs"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".jl"; ValueData: "{#RegValueName}.jl"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".kt"; ValueData: "{#RegValueName}.kt"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".kts"; ValueData: "{#RegValueName}.kts"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".mts"; ValueData: "{#RegValueName}.mts"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".nim"; ValueData: "{#RegValueName}.nim"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pyw"; ValueData: "{#RegValueName}.pyw"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".scala"; ValueData: "{#RegValueName}.scala"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".sol"; ValueData: "{#RegValueName}.sol"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".swift"; ValueData: "{#RegValueName}.swift"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".vim"; ValueData: "{#RegValueName}.vim"; Flags: uninsdeletevalue; Tasks: associatewithfiles
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities\FileAssociations"; ValueType: string; ValueName: ".zig"; ValueData: "{#RegValueName}.zig"; Flags: uninsdeletevalue; Tasks: associatewithfiles

; Rerunning this scope with the task cleared withdraws its registrations. Every row is HKA,
; this install hive only (HKCU for user, HKLM for system), so a surviving registration
; owned by the other scope stays in place. Check, not Tasks: a Tasks row would be skipped
; exactly when the task is cleared.
Root: HKA; Subkey: "Software\RegisteredApplications"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\{#RegValueName}\Capabilities"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ascx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ascx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ascx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ascx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.asp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.asp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.asp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.asp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.aspx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.aspx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.aspx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.aspx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bash"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_login\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bash_login"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_login\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_login"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_logout\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bash_logout"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_logout\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_logout"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bash_profile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bash_profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bash_profile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bashrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bashrc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bashrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bashrc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bib\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bib"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bib\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bib"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bowerrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bowerrc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bowerrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bowerrc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.c++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.c++"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.c++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c++"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.c\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.c"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.c\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.c"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cfg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cfg"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cfg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cfg"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cjs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cjs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.clj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.clj"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.clj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clj"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cljs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cljs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cljs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cljx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cljx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cljx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cljx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.clojure\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.clojure"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.clojure\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.clojure"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cls\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cls"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cls\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cls"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.code-workspace\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.code-workspace"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.code-workspace\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.code-workspace"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cmake\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cmake"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cmake\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmake"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.coffee\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.coffee"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.coffee\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.coffee"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.config\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.config"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.config\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.config"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.containerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.containerfile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.containerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.containerfile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cpp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cpp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cshtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cshtml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cshtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cshtml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csproj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.csproj"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csproj\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csproj"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.css\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.css"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.css\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.css"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.csv"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csv\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csv"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.csx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.csx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.csx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ctp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ctp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ctp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ctp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cxx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cxx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dart\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.dart"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dart\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dart"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.diff\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.diff"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.diff\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.diff"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dockerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.dockerfile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dockerfile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dockerfile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dot\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.dot"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dot\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dot"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dtd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.dtd"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dtd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dtd"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.editorconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.editorconfig"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.editorconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.editorconfig"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.edn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.edn"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.edn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.edn"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.erb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.erb"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.erb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erb"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.eyaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.eyaml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.eyaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyaml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.eyml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.eyml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.eyml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.eyml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.fs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.fsi"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsi"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsscript\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.fsscript"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsscript\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsscript"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.fsx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fsx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gemspec\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.gemspec"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gemspec\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gemspec"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitattributes\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.gitattributes"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitattributes\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitattributes"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.gitconfig"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitconfig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitconfig"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.gitignore"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gitignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gitignore"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.go\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.go"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.go\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.go"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gradle\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.gradle"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.gradle\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.gradle"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.groovy\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.groovy"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.groovy\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.groovy"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.h\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.h"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.h\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.handlebars\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.handlebars"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.handlebars\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.handlebars"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hbs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.hbs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hbs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hbs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.h++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.h++"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.h++\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.h++"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.hh"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hh"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.hpp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hpp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hpp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.htm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.htm"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.htm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.htm"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.html\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.html"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.html\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.html"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.hxx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hxx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hxx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ini\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ini"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ini\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ini"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ipynb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ipynb"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ipynb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ipynb"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jade\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jade"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jade\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jade"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jav\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jav"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jav\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jav"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.java\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.java"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.java\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.java"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.js\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.js"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.js\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.js"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jsx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jscsrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jscsrc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jscsrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jscsrc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jshintrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jshintrc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jshintrc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshintrc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jshtm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jshtm"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jshtm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jshtm"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.json"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.json\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.json"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jsp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jsp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jsp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jsp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.less\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.less"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.less\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.less"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.log"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.log\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.log"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.lua\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.lua"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.lua\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.lua"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.m\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.m"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.m\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.m"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.makefile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.makefile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.makefile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.makefile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.markdown"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.markdown"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.md"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.md"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdoc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mdoc"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdoc\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdoc"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mdown"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdown\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdown"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdtext\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mdtext"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdtext\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtext"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdtxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mdtxt"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdtxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdtxt"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdwn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mdwn"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mdwn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mdwn"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mk\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mk"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mk\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mk"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mkd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mkd"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mkd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkd"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mkdn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mkdn"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mkdn\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mkdn"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mli\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mli"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mli\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mli"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mjs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mjs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mjs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.npmignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.npmignore"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.npmignore\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.npmignore"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.php"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.php\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.php"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.phtml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.phtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.phtml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pl"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pl6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pl6"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pl6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pl6"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.plist\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.plist"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.plist\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.plist"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pm"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pm\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pm6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pm6"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pm6\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pm6"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pod\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pod"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pod\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pod"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pp"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pp\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pp"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.profile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.profile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.profile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.properties\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.properties"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.properties\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.properties"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ps1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ps1"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ps1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ps1"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psd1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.psd1"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psd1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psd1"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psgi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.psgi"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psgi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psgi"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psm1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.psm1"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.psm1\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.psm1"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.py\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.py"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.py\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.py"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pyi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pyi"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pyi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyi"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.r\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.r"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.r\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.r"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rb"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rb"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rhistory\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rhistory"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rhistory\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rhistory"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rprofile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rprofile"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rprofile\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rprofile"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rst\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rst"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rst\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rst"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.rt"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.rt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.rt"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sass\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.sass"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sass\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sass"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.scss\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.scss"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.scss\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scss"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.sh"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sh"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.shtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.shtml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.shtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.shtml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sql\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.sql"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sql\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sql"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.svg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.svg"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.svg\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.svg"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.t\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.t"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.t\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.t"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.tex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.tex"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.tex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tex"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ts"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ts"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.toml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.toml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.toml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.toml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.tsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.tsx"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.tsx\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.tsx"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.txt"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.txt"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.vb"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vb\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vb"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vue\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.vue"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vue\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vue"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.wxi"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxi\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxi"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.wxl"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxl"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.wxs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.wxs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.wxs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.xaml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xaml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xhtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.xhtml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xhtml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xhtml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.xml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.xml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.xml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.yaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.yaml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.yaml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yaml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.yml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.yml"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.yml\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.yml"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.zsh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.zsh"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.zsh\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zsh"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bat\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.bat"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.bat\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.bat"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cmd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cmd"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cmd\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cmd"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.cts"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.cts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.cts"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.dxt"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.dxt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.dxt"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.ex"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.ex\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.ex"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.exs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.exs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.exs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.exs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.erl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.erl"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.erl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.erl"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fish\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.fish"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.fish\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.fish"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.hs"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.hs\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.hs"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.jl"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.jl\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.jl"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.kt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.kt"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.kt\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kt"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.kts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.kts"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.kts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.kts"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.mts"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.mts\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.mts"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.nim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.nim"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.nim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.nim"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pyw\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.pyw"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.pyw\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.pyw"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.scala\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.scala"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.scala\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.scala"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sol\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.sol"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.sol\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.sol"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.swift\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.swift"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.swift\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.swift"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.vim"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.vim\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.vim"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.zig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}.zig"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\.zig\OpenWithProgids"; ValueType: none; ValueName: "{#RegValueName}"; Flags: deletevalue; Check: WithdrawFileAssociations
Root: HKA; Subkey: "Software\Classes\{#RegValueName}.zig"; ValueType: none; Flags: deletekey; Check: WithdrawFileAssociations

#if InstallTarget == "system"
; Remember the appended text, including whether we added its separator.
Root: HKA; Subkey: "{#OwnershipKey}"; ValueType: string; ValueName: "PathSuffix"; ValueData: "{code:RecordedSuffix|{app}\bin}"; Flags: uninsdeletevalue uninsdeletekeyifempty; Tasks: addtopath; Check: NeedsAddToPath(ExpandConstant('{app}\bin'))
#endif
Root: HKA; Subkey: "{#EnvKey}"; ValueType: expandsz; ValueName: "Path"; ValueData: "{code:AddToPath|{app}\bin}"; Tasks: addtopath; Check: NeedsAddToPath(ExpandConstant('{app}\bin')){#PathFlags}
; App Paths: the Run dialog and Explorer's address bar find the app by name.
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#ApplicationName}.exe"; ValueType: string; ValueName: ""; ValueData: "{app}\{#ApplicationName}.exe"; Flags: uninsdeletekey
; electronUrlListener.ts setAsDefaultProtocolClient. Uninstall checks ownership in RemoveProtocolRegistration.
Root: HKA; Subkey: "{#ProtocolKey}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: "{code:ProtocolCommand}"; Check: MayRegisterProtocol
Root: HKA; Subkey: "{#ProtocolKey}"; ValueType: string; ValueName: ""; ValueData: "URL:{#UrlProtocol}"; Flags: createvalueifdoesntexist; Check: OwnsProtocol
Root: HKA; Subkey: "{#ProtocolKey}"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Flags: createvalueifdoesntexist; Check: OwnsProtocol

[Code]
function ProtocolCommand(Param: String): String;
begin
  Result := ExpandConstant('"{app}\{#ApplicationName}.exe" --open-url -- "%1"');
end;

function OwnsProtocol: Boolean;
var
  Current: String;
begin
  Result := RegQueryStringValue(HKA, '{#ProtocolKey}\shell\open\command', '', Current) and
            (Current = ProtocolCommand(''));
end;

function MayRegisterProtocol: Boolean;
begin
  // A silent upgrade must leave a replacement handler in this scope alone.
  Result := not RegKeyExists(HKA, '{#ProtocolKey}') or OwnsProtocol;
end;

procedure RemoveProtocolRegistration;
var
  Current: String;
begin
  // Another installation can take over this scheme in the same scope.
  if not OwnsProtocol then exit;
  if not RegDeleteValue(HKA, '{#ProtocolKey}\shell\open\command', '') then exit;
  if RegQueryStringValue(HKA, '{#ProtocolKey}', '', Current) and (Current = 'URL:{#UrlProtocol}') then
    RegDeleteValue(HKA, '{#ProtocolKey}', '');
  if RegQueryStringValue(HKA, '{#ProtocolKey}', 'URL Protocol', Current) and (Current = '') then
    RegDeleteValue(HKA, '{#ProtocolKey}', 'URL Protocol');
  RegDeleteKeyIfEmpty(HKA, '{#ProtocolKey}\shell\open\command');
  RegDeleteKeyIfEmpty(HKA, '{#ProtocolKey}\shell\open');
  RegDeleteKeyIfEmpty(HKA, '{#ProtocolKey}\shell');
  RegDeleteKeyIfEmpty(HKA, '{#ProtocolKey}');
end;

function WithdrawFileAssociations: Boolean;
begin
  Result := not WizardIsTaskSelected('associatewithfiles');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Manifest: String;
  Product: AnsiString;
  Size: Integer;
begin
  Result := '';
  // Read the chosen destination so aliases of an occupied folder see the same manifest.
  Manifest := ExpandConstant('{app}\resources\app\product.json');
  if not FileExists(Manifest) and not FileExists(ExpandConstant('{app}\{#ApplicationName}.exe')) and
    not FileExists(ExpandConstant('{app}\unins000.dat')) then exit;
  // Both setup versions write the target as a top-level field, including legacy UserSetup.
  if FileSize(Manifest, Size) and (Size <= 65536) then
    if LoadStringFromFile(Manifest, Product) and
      (Pos(#10#9 + '"target": "{#InstallTarget}"', Product) > 0) then exit;
  Result := 'Choose a separate folder. This folder already contains a different or unrecognized RSCode installation.';
end;

#if InstallTarget == "system"
function PathSuffix(Existing, Entry: String): String;
begin
  Result := Entry;
  if (Existing <> '') and (Existing[Length(Existing)] <> ';') then Result := ';' + Entry;
end;

function RecordedSuffix(Entry: String): String;
var
  Existing: String;
begin
  RegQueryStringValue(HKA, '{#EnvKey}', 'Path', Existing);
  Result := PathSuffix(Existing, Entry);
end;
#else
// https://stackoverflow.com/a/23838239/261019
procedure Explode(var Dest: TArrayOfString; Text: String; Separator: String);
var
  i, p: Integer;
begin
  i := 0;
  repeat
    SetArrayLength(Dest, i+1);
    p := Pos(Separator,Text);
    if p > 0 then begin
      Dest[i] := Copy(Text, 1, p-1);
      Text := Copy(Text, p + Length(Separator), Length(Text));
      i := i + 1;
    end else begin
      Dest[i] := Text;
      Text := '';
    end;
  until Length(Text)=0;
end;
#endif

function NeedsAddToPath(VSCode: string): boolean;
var
  OrigPath: string;
begin
  if not RegQueryStringValue(HKA, '{#EnvKey}', 'Path', OrigPath)
  then begin
    Result := {#InstallTarget == "user" ? "True" : "False"};
    exit;
  end;
#if InstallTarget == "system"
  if Pos(';', VSCode) > 0 then begin Result := False; exit; end;
  VSCode := Lowercase(VSCode);
  OrigPath := Lowercase(OrigPath);
#endif
  Result := Pos(';' + VSCode + ';', ';' + OrigPath + ';') = 0;
end;

function AddToPath(VSCode: string): string;
var
  OrigPath: string;
begin
  RegQueryStringValue(HKA, '{#EnvKey}', 'Path', OrigPath);

#if InstallTarget == "system"
  Result := OrigPath + PathSuffix(OrigPath, VSCode);
#else
  if (Length(OrigPath) > 0) and (OrigPath[Length(OrigPath)] = ';') then
    Result := OrigPath + VSCode
  else
    Result := OrigPath + ';' + VSCode
#endif
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path: string;
  VSCodePath: string;
#if InstallTarget == "system"
  Suffix: String;
#else
  Parts: TArrayOfString;
  NewPath: String;
#endif
  i: Integer;
begin
  if CurUninstallStep <> usUninstall then begin
    exit;
  end;
  RemoveProtocolRegistration;
  if not RegQueryStringValue(HKA, '{#EnvKey}', 'Path', Path)
  then begin
    exit;
  end;
  VSCodePath := ExpandConstant('{app}\bin');
#if InstallTarget == "system"
  if not RegQueryStringValue(HKA, '{#OwnershipKey}', 'PathSuffix', Suffix) then exit;
  if (Suffix <> VSCodePath) and (Suffix <> ';' + VSCodePath) then exit;
  Path := ';' + Path + ';';
  i := Pos(';' + Lowercase(VSCodePath) + ';', Lowercase(Path));
  if i = 0 then exit;
  if i + Length(VSCodePath) + 1 < Length(Path) then
    Delete(Path, i + 1, Length(VSCodePath) + 1)
  else // The final component can be removed without losing any original separators.
    Delete(Path, i + 1 - (Length(Suffix) - Length(VSCodePath)), Length(Suffix));
  // RegWriteStringValue keeps REG_EXPAND_SZ when it already exists.
  RegWriteStringValue(HKA, '{#EnvKey}', 'Path', Copy(Path, 2, Length(Path) - 2));
#else
  NewPath := '';
  Explode(Parts, Path, ';');
  for i:=0 to GetArrayLength(Parts)-1 do begin
    if CompareText(Parts[i], VSCodePath) <> 0 then begin
      NewPath := NewPath + Parts[i];

      if i < GetArrayLength(Parts) - 1 then begin
        NewPath := NewPath + ';';
      end;
    end;
  end;
  RegWriteExpandStringValue(HKA, '{#EnvKey}', 'Path', NewPath);
#endif
end;
