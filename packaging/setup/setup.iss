; The Windows installer. Built by the workflow "Installers" from the folder pack\Neverhush:
;   ISCC /DVersion=0.2.0 packaging\setup\setup.iss
; Installs for the current account only, so Windows never asks for administrator rights.
[Setup]
AppId={{6F0B0C0E-6C1B-4B7E-9E53-6E6576657268}
AppName=Neverhush
AppVersion={#Version}
AppVerName=Neverhush {#Version}
AppPublisher=Neverhush
AppPublisherURL=https://neverhush.com
VersionInfoVersion={#Version}
SourceDir=..\..
OutputDir=.
OutputBaseFilename=Neverhush-Setup
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Neverhush
UninstallDisplayIcon={app}\Neverhush.exe
UninstallDisplayName=Neverhush
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=no
; Running copies are ended in PrepareToInstall, because closing the window only hides Neverhush.
CloseApplications=no
ShowLanguageDialog=auto
SetupIconFile=ui\icons\app.ico
WizardStyle=modern dark
WizardImageFile=packaging\setup\side.png
WizardSmallImageFile=packaging\setup\small.png

[Languages]
Name: en; MessagesFile: "compiler:Default.isl"; LicenseFile: "pack\terms\en.txt"; InfoBeforeFile: "packaging\setup\en-before.txt"; InfoAfterFile: "packaging\setup\en-after.txt"
Name: de; MessagesFile: "compiler:Languages\German.isl"; LicenseFile: "pack\terms\de.txt"; InfoBeforeFile: "packaging\setup\de-before.txt"; InfoAfterFile: "packaging\setup\de-after.txt"
Name: es; MessagesFile: "compiler:Languages\Spanish.isl"; LicenseFile: "pack\terms\es.txt"; InfoBeforeFile: "packaging\setup\es-before.txt"; InfoAfterFile: "packaging\setup\es-after.txt"
Name: fr; MessagesFile: "compiler:Languages\French.isl"; LicenseFile: "pack\terms\fr.txt"; InfoBeforeFile: "packaging\setup\fr-before.txt"; InfoAfterFile: "packaging\setup\fr-after.txt"

[Messages]
en.WelcomeLabel1=Music that doesn't stop
en.WelcomeLabel2=This installs Neverhush, a lightweight music player for your Spotify Premium account.%n%nNeverhush is a private project and is not affiliated with Spotify. This is a test version.
en.WizardInfoBefore=What you need
en.InfoBeforeLabel=Have these ready and the setup goes quickly.
en.InfoBeforeClickLabel=
en.WizardLicense=Privacy and terms
en.LicenseLabel=In short: Neverhush has no server of its own and collects nothing.
en.LicenseLabel3=Please read this. To continue, you need to accept the terms.
en.WizardSelectTasks=One more thing
en.SelectTasksDesc=Then the installation starts.
en.SelectTasksLabel2=Would you like anything else?
en.WizardInfoAfter=What happens next
en.InfoAfterLabel=Almost done.
en.InfoAfterClickLabel=
en.FinishedHeadingLabel=Neverhush is ready
en.FinishedLabel=You'll find Neverhush in the Start menu.
en.FinishedLabelNoIcons=You'll find Neverhush in the Start menu.
en.ClickFinish=
de.WelcomeLabel1=Musik, die nicht aufhört
de.WelcomeLabel2=Hiermit installierst du Neverhush, einen schlanken Musikplayer für dein Spotify-Premium-Konto.%n%nNeverhush ist ein privates Projekt und gehört nicht zu Spotify. Das hier ist eine Testversion.
de.WizardInfoBefore=Das brauchst du
de.InfoBeforeLabel=Leg es bereit, dann geht die Einrichtung schnell.
de.InfoBeforeClickLabel=
de.WizardLicense=Datenschutz und Bedingungen
de.LicenseLabel=Kurz gesagt: Neverhush hat keinen eigenen Server und sammelt nichts.
de.LicenseLabel3=Bitte lies das durch. Um fortzufahren, musst du die Bedingungen akzeptieren.
de.LicenseAccepted=Ich &akzeptiere die Bedingungen
de.LicenseNotAccepted=Ich &lehne die Bedingungen ab
de.WizardInfoAfter=So geht es weiter
de.InfoAfterLabel=Fast fertig.
de.InfoAfterClickLabel=
de.WizardSelectTasks=Noch eine Kleinigkeit
de.SelectTasksDesc=Danach geht die Installation los.
de.SelectTasksLabel2=Möchtest du noch etwas dazu?
de.FinishedHeadingLabel=Neverhush ist bereit
de.FinishedLabel=Du findest Neverhush im Startmenü.
de.FinishedLabelNoIcons=Du findest Neverhush im Startmenü.
de.ClickFinish=
de.ExitSetupMessage=Neverhush ist noch nicht installiert. Möchtest du wirklich abbrechen?
de.UninstallStatusLabel=Einen Moment, %1 wird entfernt.
de.UninstalledAll=%1 ist entfernt.
de.ConfirmUninstall=Möchtest du %1 wirklich entfernen?
es.WelcomeLabel1=Música que no se detiene
es.WelcomeLabel2=Vas a instalar Neverhush, un reproductor de música ligero para tu cuenta de Spotify Premium.%n%nNeverhush es un proyecto privado y no está afiliado a Spotify. Esta es una versión de prueba.
es.WizardInfoBefore=Lo que necesitas
es.InfoBeforeLabel=Tenlo a mano y la configuración será rápida.
es.InfoBeforeClickLabel=
es.WizardLicense=Privacidad y condiciones
es.LicenseLabel=En resumen: Neverhush no tiene servidor propio y no recopila nada.
es.LicenseLabel3=Léelo, por favor. Para continuar tienes que aceptar las condiciones.
es.WizardInfoAfter=Qué pasa ahora
es.InfoAfterLabel=Ya casi está.
es.InfoAfterClickLabel=
es.WizardSelectTasks=Una cosa más
es.SelectTasksDesc=Después empieza la instalación.
es.SelectTasksLabel2=¿Quieres añadir algo más?
es.FinishedHeadingLabel=Neverhush está listo
es.FinishedLabel=Encontrarás Neverhush en el menú Inicio.
es.FinishedLabelNoIcons=Encontrarás Neverhush en el menú Inicio.
es.ClickFinish=
es.ExitSetupMessage=Neverhush aún no está instalado. ¿Seguro que quieres cancelar?
es.UninstallStatusLabel=Un momento, se está quitando %1.
es.UninstalledAll=%1 se ha quitado.
es.ConfirmUninstall=¿Seguro que quieres quitar %1?
fr.WelcomeLabel1=La musique qui ne s'arrête pas
fr.WelcomeLabel2=Tu vas installer Neverhush, un lecteur de musique léger pour ton compte Spotify Premium.%n%nNeverhush est un projet privé, sans lien avec Spotify. Ceci est une version de test.
fr.WizardInfoBefore=Ce qu'il te faut
fr.InfoBeforeLabel=Prépare tout ça et la configuration ira vite.
fr.InfoBeforeClickLabel=
fr.WizardLicense=Confidentialité et conditions
fr.LicenseLabel=En bref : Neverhush n'a pas de serveur et ne collecte rien.
fr.LicenseLabel3=Lis ceci, s'il te plaît. Pour continuer, tu dois accepter les conditions.
fr.WizardInfoAfter=Et maintenant ?
fr.InfoAfterLabel=C'est presque fini.
fr.InfoAfterClickLabel=
fr.WizardSelectTasks=Encore une chose
fr.SelectTasksDesc=Ensuite, l'installation commence.
fr.SelectTasksLabel2=Veux-tu ajouter autre chose ?
fr.FinishedHeadingLabel=Neverhush est prêt
fr.FinishedLabel=Tu trouveras Neverhush dans le menu Démarrer.
fr.FinishedLabelNoIcons=Tu trouveras Neverhush dans le menu Démarrer.
fr.ClickFinish=
fr.ExitSetupMessage=Neverhush n'est pas encore installé. Veux-tu vraiment annuler ?
fr.UninstallStatusLabel=Un instant, %1 est en cours de suppression.
fr.UninstalledAll=%1 a été supprimé.
fr.ConfirmUninstall=Veux-tu vraiment supprimer %1 ?

[CustomMessages]
en.Desktop=Icon on the desktop
de.Desktop=Symbol auf dem Desktop
es.Desktop=Icono en el escritorio
fr.Desktop=Icône sur le bureau
en.Start=Start Neverhush
de.Start=Neverhush starten
es.Start=Iniciar Neverhush
fr.Start=Démarrer Neverhush
en.Forget=Delete your settings, recap and logins too?%n%nChoose "No" if you want to install Neverhush again later.
de.Forget=Auch deine Einstellungen, den Rückblick und die Anmeldungen löschen?%n%nWähle „Nein“, wenn du Neverhush später wieder installieren möchtest.
es.Forget=¿Eliminar también tus ajustes, el resumen y los inicios de sesión?%n%nElige «No» si quieres volver a instalar Neverhush más adelante.
fr.Forget=Supprimer aussi tes réglages, le récap et les connexions ?%n%nChoisis « Non » si tu veux réinstaller Neverhush plus tard.

[Tasks]
Name: desktop; Description: "{cm:Desktop}"; Flags: unchecked

[Files]
Source: "pack\Neverhush\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Neverhush"; Filename: "{app}\Neverhush.exe"
Name: "{autodesktop}\Neverhush"; Filename: "{app}\Neverhush.exe"; Tasks: desktop

[Run]
Filename: "{app}\Neverhush.exe"; Description: "{cm:Start}"; Flags: nowait postinstall skipifsilent
; Neverhush updates itself without a visible installer. If it was running or asked for it, it opens again afterwards.
Filename: "{app}\Neverhush.exe"; Flags: nowait skipifnotsilent; Check: OpenAgain

[Code]
var
  WasRunning: Boolean;

function OpenAgain: Boolean;
begin
  Result := WasRunning or (ExpandConstant('{param:OPEN|0}') = '1');
end;

procedure EndNeverhush;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/f /im Neverhush.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // The player ends together with Neverhush, but needs a moment to let go of its files.
  WasRunning := Code = 0;
  if WasRunning then Sleep(1000);
end;

// There is no summary page, so the last page before the installation says what the button does.
procedure CurPageChanged(Page: Integer);
begin
  if Page = wpSelectTasks then WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  EndNeverhush;
  Result := '';
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Home: String;
begin
  if Step = usUninstall then EndNeverhush;
  if (Step = usPostUninstall) and not UninstallSilent then begin
    Home := GetEnv('USERPROFILE');
    if (Home <> '') and DirExists(Home + '\.neverhush') then
      if MsgBox(CustomMessage('Forget'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Home + '\.neverhush', True, True, True);
  end;
end;
