; Instalador de Editor PDF (Inno Setup 6).
;   cargo build --release --target x86_64-pc-windows-msvc
;   ISCC.exe instalador\editor-pdf.iss
#define Nombre "Editor PDF"
#define Exe "editor_pdf.exe"
#define Binario "..\target\x86_64-pc-windows-msvc\release\" + Exe
#define Version "0.1.0"

[Setup]
AppId={{7C0B4E52-3D0A-4C57-9E0B-5A1F6D2E8B34}
AppName={#Nombre}
AppVersion={#Version}
AppPublisher=Blescker
AppPublisherURL=https://github.com/Blescker/pdfEditor
VersionInfoVersion={#Version}
DefaultDirName={autopf}\{#Nombre}
; La carpeta se pregunta siempre, también al actualizar.
DisableDirPage=no
DisableProgramGroupPage=yes
AllowNoIcons=yes
; Sin administrador por defecto; se puede elegir instalar para todos.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\icono-app\icono.ico
UninstallDisplayIcon={app}\{#Exe}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
OutputDir=..\target\instalador
OutputBaseFilename=EditorPDF-{#Version}-instalador

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "escritorio"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#Binario}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\fuentes\LICENCIA-*.txt"; DestDir: "{app}\licencias"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Nombre}"; Filename: "{app}\{#Exe}"
Name: "{autodesktop}\{#Nombre}"; Filename: "{app}\{#Exe}"; Tasks: escritorio

[Run]
Filename: "{app}\{#Exe}"; Description: "{cm:LaunchProgram,{#Nombre}}"; Flags: nowait postinstall skipifsilent
