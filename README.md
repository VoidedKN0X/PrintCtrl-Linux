# PrintCtrl for Linux phones

[![Tests](https://github.com/VoidedKN0X/PrintCtrl-Linux/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/VoidedKN0X/PrintCtrl-Linux/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/VoidedKN0X/PrintCtrl-Linux?label=release)](https://github.com/VoidedKN0X/PrintCtrl-Linux/releases/latest) [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

A native GTK4/libadwaita version of [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl), the
companion app for self-hosted [Bambuddy](https://github.com/maziggy/bambuddy) (Bambu Lab print
management) and [Spoolman](https://github.com/Donkie/Spoolman) (filament inventory) servers, for
Linux phones (postmarketOS/Alpine, Phosh). Written in Rust against the Bambuddy and Spoolman APIs,
with the Ctrl series look of the Android app. No Android runtime, no emulation, no web view.
PrintCtrl talks only to your servers, never to the printers directly, and has no telemetry.

## Screenshots

<p><img src="data/screenshots/1-printers.png" width="200" alt="Your printers at a glance"> <img src="data/screenshots/2-archive.png" width="200" alt="The print archive"> <img src="data/screenshots/3-spools.png" width="200" alt="Spools from Spoolman"></p>

## Features

Everything PrintCtrl for Android does, on a Linux phone:

- **Printers:** a card per printer with state, progress, layers, time left and the clock time it'll
  be done, live over Bambuddy's WebSocket, plus nozzle and bed temperature graphs for the last 15
  minutes.
- **Live camera** through Bambuddy's shared stream, with full screen, pinch to zoom and saving a
  picture to Pictures/PrintCtrl.
- **Controls:** pause, resume, stop, print speed, light, fans, heater targets, home and jog, load and
  unload filament, skip parts, and "plate cleared" for Bambuddy's queue, asking first where the
  Android app does.
- **AMS and AMS lite** slots with filament colour, material, what's left and the linked spool;
  **AMS drying** (presets per material, stage, target, time left, stop, a notification when done) and
  **scheduled drying** for an AMS 2 Pro or AMS HT.
- **Printer messages (HMS)** with Bambu's explanation, **Obico AI failure detection**,
  **maintenance**, **smart plug**, **SD card files** (downloaded to Downloads/PrintCtrl), firmware
  updates, temperature and AMS humidity **charts** from an hour to a week, and **pressure advance
  (K-factor) profiles**.
- **Queue:** reorder, schedule, start and remove jobs; print library files with plate and AMS slot
  mapping, several copies and a large plate preview; slice on the server; open a 3MF, G-code or STL
  with PrintCtrl to print it (uploaded only after you confirm).
- **Library:** folders, upload, renaming, moving and deleting files, model source links, and
  Bambuddy's trash. **Review queue:** approve or discard waiting print files.
- **Projects** with progress, prints, files, parts list, costs and timeline.
- **Archive:** searchable print history with filters, results, timelapses, print again, favourites,
  notes and tags, marking a print good or failed with photos of the result, deleting, and
  **statistics** (filament per material, cost per month in your currency).
- **Spools:** your Spoolman inventory, or Bambuddy's own spool inventory without Spoolman, with
  search, filters, live weights, low-stock warnings, weigh-in and adjustments, editing, archiving or
  deleting spools, filaments and manufacturers, SpoolmanDB lookup, **QR label scanning** (camera or a
  picture), putting a spool in an AMS slot, and each spool's usage history.
- **Notifications:** a progress notification with Pause/Stop while printing, a camera picture after the
  first layer, and alerts (print finished, failed, paused, errors, drying done, low stock) from
  PrintCtrl's own background checks or instantly through your own **ntfy** server, with the checks as a
  fallback. With alerts on, PrintCtrl keeps running with the window closed and starts at login; turn
  **Run in the background** off and it ends with its window (alerts only while it is open). With
  [NtfyCtrl](https://github.com/VoidedKN0X/NtfyCtrl-Linux) installed and switched on, PrintCtrl doesn't
  keep running for this: NtfyCtrl's small service wakes it for each push or check. It then only keeps
  running while a print is followed by the progress notification or a drying cycle waits for its end.
- **Two addresses per server**, picked on the You page; **self-signed certificates** trusted per
  server by fingerprint; plain HTTP only after a warning; redirects to other servers refused.
- **App lock** with its own PIN and optional fingerprint unlock (fprintd); API keys and logins are
  encrypted with a key in the keyring (gnome-keyring), and with the PIN while locked. "Forgot PIN?" asks for the phone's own
  password and erases everything PrintCtrl keeps here, the lock last.
- **Back up and restore** settings and servers to a file (never API keys or passwords).
- **Ctrl Tonal look**, as in PrintCtrl for Android: every screen built from deep tones of one
  colour family (soft light ones in light mode), cards and settings lists as solid rounded blocks one
  tone above the background with icons in small tiles, the glowing progress ring for a running print,
  and the floating pill tab bar (see-through in the bar tone over a blur of what scrolls under it; the selected tab on a soft accent pill
  with its name). System, Light, Dark and Pure black themes. **Colour from wallpaper** (on by default)
  takes the tones from the phone's accent colour, otherwise from PrintCtrl's teal; **Reduce
  transparency** makes the tab bar solid. System fonts only.
- **Short vibrations** when you switch tabs, flip a switch or type your PIN; a firmer one after a wrong
  PIN. They follow the phone's own feedback setting (feedbackd): on silent nothing vibrates. The app has
  no switch of its own for them.
- **A hidden easter egg**: keep a printer's page open while a print finishes and the oven goes "Ding!".
- English, Dutch, French and German following the phone's language.

### Instant alerts through ntfy

Under Settings › Notifications pick **Instantly, through ntfy**, enter your ntfy server, and copy
the push address PrintCtrl shows into a webhook notification provider in Bambuddy. PrintCtrl listens
on its own random topic; nothing goes through any other service.

## Install on your phone (postmarketOS / Alpine, aarch64)

**With apk (recommended).** Add the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk) to the phone once (three commands, in its README), then:

```sh
sudo apk add printctrl
```

It installs in `/usr` with everything it needs, and updates with the rest of the system (`sudo apk upgrade`, or GNOME Software's updates).

**Or by hand, from a release:**

Download `PrintCtrl-Linux-<version>-aarch64-alpine.tar.gz` from the
[latest release](https://github.com/VoidedKN0X/PrintCtrl-Linux/releases/latest), then on the phone:

```sh
sudo apk add gtk4.0 libadwaita gnome-keyring gst-plugins-base gst-plugins-good gst-plugins-rs-gtk4 gst-plugin-pipewire gst-libav
tar xzf PrintCtrl-Linux-*-aarch64-alpine.tar.gz && cd PrintCtrl-Linux-*-aarch64-alpine
sh install.sh
```

Open PrintCtrl and pick **Bambuddy** or **Spoolman** (either one is enough; add the other later from
the You page). For Bambuddy, create an API key under Settings › API Keys (turn on Read Status, and
Control Printer to pause, resume and stop prints) and scan the QR code Bambuddy shows, or type the
address and key. Fingerprint unlock needs `fprintd`.

## Built by GitHub

**Built by GitHub, not on a personal computer.** Releases are built by [GitHub Actions](.github/workflows/ci.yml)
from the code in this repository, natively on aarch64 in Alpine edge, after the tests pass; the job that
builds has no secrets and the job that publishes runs none of the app's code.

**Check a download.** Compare `sha256sum PrintCtrl-Linux-<version>-aarch64-alpine.tar.gz` with the SHA-256 in
the release notes, and check where it was built with the [GitHub CLI](https://cli.github.com/):
`gh attestation verify PrintCtrl-Linux-<version>-aarch64-alpine.tar.gz -R VoidedKN0X/PrintCtrl-Linux --signer-workflow VoidedKN0X/ctrl-apk/.github/workflows/app-release.yml`
(the release workflow is shared by all Ctrl apps and lives in the Ctrl apk repository).

## Privacy

PrintCtrl has no server of its own and no analytics. It only talks to:

- **the Bambuddy and Spoolman servers you add**, never the printers directly
- **your ntfy server**, only when you turn on push

The links on the You page and the links you tap open in your browser.

## Security

Found a security problem? Please don't open a public issue: [report it privately](https://github.com/VoidedKN0X/PrintCtrl-Linux/security/advisories/new). [SECURITY.md](SECURITY.md) says what counts, which versions get fixes and how releases are built and protected.

## Not possible on Phosh

**Hide in screenshots** and **Hide in recent apps** (apps can't hide
themselves from screenshots or the app switcher there; the switches are kept for exported settings
files), hiding other apps' floating windows over confirmations, the Android battery-optimisation
and ColorOS background advice (Linux has no per-app battery limits; PrintCtrl keeps running in the
background instead), Live Updates, notification channels and the notification permission prompt,
hiding names on the lock screen as Android decides it (PrintCtrl hides printer and job names in
notifications while the app lock is on),
**NFC spool tags** (no NFC stack for apps on Phosh; the tag buttons are hidden as on phones without
NFC), the tablet and foldable layouts' Android window classes (the GTK layout adapts by itself), and
the Android Keystore (keys live in the keyring instead). **Colour from wallpaper**: Phosh
offers apps no wallpaper colours (Material You), so PrintCtrl works its tones out from the accent colour
chosen in the phone's settings (libadwaita's system accent) the same way Android does from its own
colour. **The app icon** is the Android one on its dark tile: a desktop icon can't switch tiles with
the theme, and Phosh has no themed (monochrome) icons. On Android the ntfy app receives
pushes; here PrintCtrl subscribes to your ntfy server itself. Pictures go to Pictures/PrintCtrl and
downloads to Downloads/PrintCtrl instead of the gallery, and "share to PrintCtrl" is "open with
PrintCtrl".

## Development

Building from source and testing: [DEVELOPMENT.md](DEVELOPMENT.md).

## Support the project

PrintCtrl is free and open source. If it's useful to you, you can support development on [GitHub Sponsors](https://github.com/sponsors/VoidedKN0X). Bugs and ideas are welcome in the [issue tracker](https://github.com/VoidedKN0X/PrintCtrl-Linux/issues). Starring the repo helps too.

## The Ctrl series

Native apps for self-hosted services and everyday tools, all with the same design. Most of them exist for Android and for Linux phones (postmarketOS / Phosh). The Android apps install from their Releases page or the [CtrlF-Droid](https://github.com/VoidedKN0X/CtrlF-Droid) F-Droid repo, the Linux apps with apk from the [Ctrl apk repository](https://github.com/VoidedKN0X/ctrl-apk).

| App | What it's for | Android | Linux |
| --- | --- | --- | --- |
| AdCtrl | Control your AdGuard Home DNS server | [AdCtrl](https://github.com/VoidedKN0X/AdCtrl) | [AdCtrl-Linux](https://github.com/VoidedKN0X/AdCtrl-Linux) |
| ArrCtrl | Radarr, Sonarr, Prowlarr, Bazarr, qBittorrent, autobrr and Cleanuparr in one app | [ArrCtrl](https://github.com/VoidedKN0X/ArrCtrl) | [ArrCtrl-Linux](https://github.com/VoidedKN0X/ArrCtrl-Linux) |
| AskCtrl | Chat with Claude, OpenAI and your own AI servers, with your own keys | [AskCtrl](https://github.com/VoidedKN0X/AskCtrl) | [AskCtrl-Linux](https://github.com/VoidedKN0X/AskCtrl-Linux) |
| AuthCtrl | Offline two-factor authenticator with an encrypted vault | [AuthCtrl](https://github.com/VoidedKN0X/AuthCtrl) | [AuthCtrl-Linux](https://github.com/VoidedKN0X/AuthCtrl-Linux) |
| BeamCtrl | TV remote for phones with an IR blaster | [BeamCtrl](https://github.com/VoidedKN0X/BeamCtrl) | – |
| BinCtrl | Waste collection calendar for Belgium, with reminders | [BinCtrl](https://github.com/VoidedKN0X/BinCtrl) | [BinCtrl-Linux](https://github.com/VoidedKN0X/BinCtrl-Linux) |
| CallCtrl | Phone app: dialer, call history and in-call screen | [CallCtrl](https://github.com/VoidedKN0X/CallCtrl) | – |
| CameraCtrl | Private camera with RAW (DNG) on every lens | [CameraCtrl](https://github.com/VoidedKN0X/CameraCtrl) | [CameraCtrl-Linux](https://github.com/VoidedKN0X/CameraCtrl-Linux) |
| ChatCtrl | Matrix chat client for matrix.org and self-hosted Synapse | [ChatCtrl](https://github.com/VoidedKN0X/ChatCtrl) | [ChatCtrl-Linux](https://github.com/VoidedKN0X/ChatCtrl-Linux) |
| ClockCtrl | Alarms, timers, stopwatch and world clock | [ClockCtrl](https://github.com/VoidedKN0X/ClockCtrl) | [ClockCtrl-Linux](https://github.com/VoidedKN0X/ClockCtrl-Linux) |
| ContactCtrl | Contacts: browse, edit, import and export | [ContactCtrl](https://github.com/VoidedKN0X/ContactCtrl) | – |
| CordCtrl | Unofficial, native Discord client | [CordCtrl](https://github.com/VoidedKN0X/CordCtrl) | [CordCtrl-Linux](https://github.com/VoidedKN0X/CordCtrl-Linux) |
| CraftyCtrl | Manage Minecraft servers on Crafty Controller | [CraftyCtrl](https://github.com/VoidedKN0X/CraftyCtrl) | [CraftyCtrl-Linux](https://github.com/VoidedKN0X/CraftyCtrl-Linux) |
| DateCtrl | Calendar for the calendars on your phone and your accounts | [DateCtrl](https://github.com/VoidedKN0X/DateCtrl) | [DateCtrl-Linux](https://github.com/VoidedKN0X/DateCtrl-Linux) |
| DiagCtrl | Offline phone tests and reports | [DiagCtrl](https://github.com/VoidedKN0X/DiagCtrl) | – |
| DocCtrl | Private, offline viewer for PDFs, e-books and comics | [DocCtrl](https://github.com/VoidedKN0X/DocCtrl) | [DocCtrl-Linux](https://github.com/VoidedKN0X/DocCtrl-Linux) |
| FilesCtrl | File manager with NFS, SMB, SFTP, FTP and WebDAV | [FilesCtrl](https://github.com/VoidedKN0X/FilesCtrl) | [FilesCtrl-Linux](https://github.com/VoidedKN0X/FilesCtrl-Linux) |
| FluxCtrl | Native Fluxer chat client with voice and video calls | [FluxCtrl](https://github.com/VoidedKN0X/FluxCtrl) | [FluxCtrl-Linux](https://github.com/VoidedKN0X/FluxCtrl-Linux) |
| FrigateCtrl | Watch and review your Frigate NVR cameras | [FrigateCtrl](https://github.com/VoidedKN0X/FrigateCtrl) | [FrigateCtrl-Linux](https://github.com/VoidedKN0X/FrigateCtrl-Linux) |
| GalleryCtrl | Private, offline gallery with an encrypted vault | [GalleryCtrl](https://github.com/VoidedKN0X/GalleryCtrl) | [GalleryCtrl-Linux](https://github.com/VoidedKN0X/GalleryCtrl-Linux) |
| HomeCtrl | Native app for your Home Assistant | [HomeCtrl](https://github.com/VoidedKN0X/HomeCtrl) | [HomeCtrl-Linux](https://github.com/VoidedKN0X/HomeCtrl-Linux) |
| ImmichCtrl | Photos and backup for your Immich server | [ImmichCtrl](https://github.com/VoidedKN0X/ImmichCtrl) | [ImmichCtrl-Linux](https://github.com/VoidedKN0X/ImmichCtrl-Linux) |
| JellyCtrl | Movies, shows, music and Live TV from Jellyfin | [JellyCtrl](https://github.com/VoidedKN0X/JellyCtrl) | [JellyCtrl-Linux](https://github.com/VoidedKN0X/JellyCtrl-Linux) |
| LijnCtrl | Live De Lijn bus and tram departures | [LijnCtrl](https://github.com/VoidedKN0X/LijnCtrl) | [LijnCtrl-Linux](https://github.com/VoidedKN0X/LijnCtrl-Linux) |
| LinkCtrl | Connect your phone and computer (KDE Connect) | [LinkCtrl](https://github.com/VoidedKN0X/LinkCtrl) | [LinkCtrl-Linux](https://github.com/VoidedKN0X/LinkCtrl-Linux) |
| LumenCtrl | Private, offline photo and video editor | [LumenCtrl](https://github.com/VoidedKN0X/LumenCtrl) | [LumenCtrl-Linux](https://github.com/VoidedKN0X/LumenCtrl-Linux) |
| MailCtrl | Email for Gmail and Proton Mail | [MailCtrl](https://github.com/VoidedKN0X/MailCtrl) | [MailCtrl-Linux](https://github.com/VoidedKN0X/MailCtrl-Linux) |
| MapsCtrl | Private, offline maps and navigation | [MapsCtrl](https://github.com/VoidedKN0X/MapsCtrl) | [MapsCtrl-Linux](https://github.com/VoidedKN0X/MapsCtrl-Linux) |
| MemoCtrl | Notes on your Memos server | [MemoCtrl](https://github.com/VoidedKN0X/MemoCtrl) | [MemoCtrl-Linux](https://github.com/VoidedKN0X/MemoCtrl-Linux) |
| NaviCtrl | Music player for Navidrome servers | [NaviCtrl](https://github.com/VoidedKN0X/NaviCtrl) | [NaviCtrl-Linux](https://github.com/VoidedKN0X/NaviCtrl-Linux) |
| NtfyCtrl | Shared ntfy push service for the Ctrl apps, with topics and history | – | [NtfyCtrl-Linux](https://github.com/VoidedKN0X/NtfyCtrl-Linux) |
| PaperCtrl | Scan and browse documents on Paperless-ngx | [PaperCtrl](https://github.com/VoidedKN0X/PaperCtrl) | [PaperCtrl-Linux](https://github.com/VoidedKN0X/PaperCtrl-Linux) |
| **PrintCtrl** (this app) | Bambu Lab printers through Bambuddy, and Spoolman spools | [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl) | [PrintCtrl-Linux](https://github.com/VoidedKN0X/PrintCtrl-Linux) |
| ProxCtrl | Manage your Proxmox VE server | [ProxCtrl](https://github.com/VoidedKN0X/ProxCtrl) | [ProxCtrl-Linux](https://github.com/VoidedKN0X/ProxCtrl-Linux) |
| RecorderCtrl | Private, offline voice recorder | [RecorderCtrl](https://github.com/VoidedKN0X/RecorderCtrl) | [RecorderCtrl-Linux](https://github.com/VoidedKN0X/RecorderCtrl-Linux) |
| ReelCtrl | Video and music player for the files on your phone and network streams | [ReelCtrl](https://github.com/VoidedKN0X/ReelCtrl) | [ReelCtrl-Linux](https://github.com/VoidedKN0X/ReelCtrl-Linux) |
| RideCtrl | Offline maintenance, fuel and mod log for your vehicles | [RideCtrl](https://github.com/VoidedKN0X/RideCtrl) | [RideCtrl-Linux](https://github.com/VoidedKN0X/RideCtrl-Linux) |
| SeerrCtrl | Request movies and shows on Seerr / Jellyseerr | [SeerrCtrl](https://github.com/VoidedKN0X/SeerrCtrl) | [SeerrCtrl-Linux](https://github.com/VoidedKN0X/SeerrCtrl-Linux) |
| SendCtrl | Send files and text to nearby devices with LocalSend | [SendCtrl](https://github.com/VoidedKN0X/SendCtrl) | [SendCtrl-Linux](https://github.com/VoidedKN0X/SendCtrl-Linux) |
| ShutterCtrl | Remote control and photo transfer for Canon cameras | [ShutterCtrl](https://github.com/VoidedKN0X/ShutterCtrl) | – |
| SkyCtrl | Weather, air quality, pollen and warnings for your places | [SkyCtrl](https://github.com/VoidedKN0X/SkyCtrl) | [SkyCtrl-Linux](https://github.com/VoidedKN0X/SkyCtrl-Linux) |
| SoundCtrl | JBL headphones and speakers, without the account | [SoundCtrl](https://github.com/VoidedKN0X/SoundCtrl) | – |
| SumCtrl | Offline calculator, unit converter and work tools | [SumCtrl](https://github.com/VoidedKN0X/SumCtrl) | [SumCtrl-Linux](https://github.com/VoidedKN0X/SumCtrl-Linux) |
| SynapseCtrl | Administer your Matrix Synapse server | [SynapseCtrl](https://github.com/VoidedKN0X/SynapseCtrl) | [SynapseCtrl-Linux](https://github.com/VoidedKN0X/SynapseCtrl-Linux) |
| TalkCtrl | Cardo intercom settings, radio and updates | [TalkCtrl](https://github.com/VoidedKN0X/TalkCtrl) | – |
| TapoCtrl | Tapo plugs, bulbs and cameras on your home network | [TapoCtrl](https://github.com/VoidedKN0X/TapoCtrl) | [TapoCtrl-Linux](https://github.com/VoidedKN0X/TapoCtrl-Linux) |
| TextCtrl | Private SMS and MMS messaging | [TextCtrl](https://github.com/VoidedKN0X/TextCtrl) | – |
| TrueCtrl | Monitor and manage your TrueNAS server | [TrueCtrl](https://github.com/VoidedKN0X/TrueCtrl) | [TrueCtrl-Linux](https://github.com/VoidedKN0X/TrueCtrl-Linux) |
| TubeCtrl | YouTube without ads, with SponsorBlock, Return YouTube Dislike and DeArrow | [TubeCtrl](https://github.com/VoidedKN0X/TubeCtrl) | [TubeCtrl-Linux](https://github.com/VoidedKN0X/TubeCtrl-Linux) |
| VaultCtrl | Bitwarden and Vaultwarden password manager | [VaultCtrl](https://github.com/VoidedKN0X/VaultCtrl) | [VaultCtrl-Linux](https://github.com/VoidedKN0X/VaultCtrl-Linux) |
| WakeCtrl | Keep the screen awake, per app or while charging | [WakeCtrl](https://github.com/VoidedKN0X/WakeCtrl) | – |
| WrtCtrl | Manage your OpenWrt router | [WrtCtrl](https://github.com/VoidedKN0X/WrtCtrl) | [WrtCtrl-Linux](https://github.com/VoidedKN0X/WrtCtrl-Linux) |

## License

GPL-3.0-only, like PrintCtrl.
