; WarMon Windows Installer Script (Inno Setup 6)
; Per-user install under {localappdata}\Programs\WarMon (no UAC elevation required)

#define MyAppName "WarMon"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "WarMon"
#define MyAppExeName "warmon.exe"

[Setup]
AppId={{8F9D4A6B-4E9C-4E18-A72E-6E3B7B9C1042}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\..\target\installer
OutputBaseFilename=WarMon-{#MyAppVersion}-Setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "..\..\target\release\warmon.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\ort\onnxruntime.dll"; DestDir: "{app}\assets\ocr-assets\ort"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\ort\onnxruntime_providers_shared.dll"; DestDir: "{app}\assets\ocr-assets\ort"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\models\en_PP-OCRv3_det_infer.onnx"; DestDir: "{app}\assets\ocr-assets\models"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\models\en_PP-OCRv4_mobile_rec.onnx"; DestDir: "{app}\assets\ocr-assets\models"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\models\en_PP-OCRv4_mobile_rec.yml"; DestDir: "{app}\assets\ocr-assets\models"; Flags: ignoreversion
Source: "..\..\.cache\ocr-assets\manifest.json"; DestDir: "{app}\assets\ocr-assets"; Flags: ignoreversion
Source: "..\..\.cache\seed\seed-baseline.zst"; DestDir: "{app}\assets\seed"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
