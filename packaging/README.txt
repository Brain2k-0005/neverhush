NEVERHUSH, TEST VERSION
=======================

A lightweight music player for your Spotify Premium account. With Permaplay
there is always music on your PC. Neverhush is a private project and is not
affiliated with Spotify.

This guide in Deutsch, Español and Français: see the website you got it from.


WHAT YOU NEED

- Spotify Premium. It does not work without it.
- Internet. The music streams live, nothing plays offline.
- Spotify on your phone or PC, on the same Wi-Fi. Only for the setup.
- About five minutes, then Neverhush reads your playlists once.
- Windows 10 or 11, a Mac with an Apple chip (M1 or newer) and macOS 13 or
  later, or Linux on a regular PC (x86_64). Macs with an Intel chip don't
  work, because Spotify doesn't offer the player for them.


STARTING ON WINDOWS

1. Double-click Neverhush-Setup.exe. If your browser asks, keep the file.
2. Windows may say "Windows protected your PC". That is because the test
   version has no paid certificate. If you got the file from the official
   page, click "More info" and then "Run anyway".
3. The installer guides you through the rest. It needs no administrator rights.
4. If the firewall asks about Soloist, allow private networks. Otherwise
   Spotify can't find the player.


STARTING ON A MAC

1. Open Neverhush-Mac.dmg and drag Neverhush into the "Applications" folder.
2. Double-click Neverhush. The Mac blocks the first launch, because the test
   version is not registered with Apple.
3. If you got the file from the official page: System Settings, "Privacy &
   Security", scroll down and choose "Open Anyway" next to Neverhush.
4. If the Mac asks about devices on the local network, allow it. Otherwise
   Spotify can't find the player.


STARTING ON LINUX

Ubuntu and Debian: double-click Neverhush-Linux.deb and choose "Install", or
  sudo apt install ./Neverhush-Linux.deb
Other systems: unpack Neverhush-Linux.tar.gz and run ./Neverhush/install.sh to
add it to your app menu, or start ./Neverhush/neverhush directly.
PipeWire works best, PulseAudio is fine too. Spotify's player needs a recent
system such as Ubuntu 24.04, Debian 13 or Fedora 40.


SETUP

On first launch an assistant guides you through everything:
1. Download the player. It comes straight from Spotify.
2. Get your own Soloist key in the Spotify portal and paste it.
3. In Spotify on your phone or PC, pick "Neverhush" as the device.
4. Optional: create a free app ID, so that your playlists, Liked Songs and
   the search show up.

The key and the app ID are yours alone. Don't send them to anyone, not even
the developer, and don't show them in screenshots.


NOT YET AVAILABLE ON MAC AND LINUX

- Mac: Permaplay can't tell whether another program is making sound. You
  choose the output device in the System Settings.
- Linux: keys that work everywhere need X11, they don't work on Wayland.


UPDATES

On Windows, Neverhush updates itself: it downloads new versions in the
background and installs them when you quit. On Mac and Linux it tells you when
there is a new one, then install it over the old one as before. You can switch
this off in the settings under "About Neverhush".


SOMETHING ISN'T WORKING?

Settings, "About Neverhush", "Copy report". Send the text to the person who
gave you Neverhush and add what you were doing. It contains no songs, account
or keys. If Neverhush doesn't start at all, a photo is enough.


REMOVING IT

Windows: Settings, "Apps", Neverhush, "Uninstall". It also asks whether to
delete your settings. Mac: quit Neverhush and move it to the Trash. Linux:
sudo apt remove neverhush, or delete the unpacked folder.
Everything Neverhush has saved is in the folder ".neverhush" in your home
folder. You delete the key and the app ID in the Spotify portal,
and the access at spotify.com/account/apps.
