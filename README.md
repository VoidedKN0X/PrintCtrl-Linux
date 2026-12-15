# PrintCtrl for Linux phones

A native GTK4/libadwaita version of [PrintCtrl](https://github.com/VoidedKN0X/PrintCtrl), the
companion app for self-hosted [Bambuddy](https://github.com/maziggy/bambuddy) (Bambu Lab print
management) and [Spoolman](https://github.com/Donkie/Spoolman) (filament inventory) servers, for
Linux phones (postmarketOS/Alpine, Phosh). Written in Rust against the Bambuddy and Spoolman APIs,
with the Ctrl series look of the Android app. No Android runtime, no emulation, no web view.
PrintCtrl talks only to your servers, never to the printers directly, and has no telemetry.

## Install on your phone (postmarketOS / Alpine, aarch64)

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
- **Notifications:** a progress notification with Pause/Stop while printing, a camera picture after
  the first layer, and alerts (print finished, failed, paused, errors, drying done, low stock) from
  PrintCtrl's own background checks or instantly through your own **ntfy** server, with the checks
  as a fallback. With alerts on, PrintCtrl keeps running with the window closed and starts at login.
- **Two addresses per server**, picked on the You page; **self-signed certificates** trusted per
  server by fingerprint; plain HTTP only after a warning; redirects to other servers refused.
- **App lock** with its own PIN and optional fingerprint unlock (fprintd); API keys and logins are
  encrypted with a key in the keyring (gnome-keyring), and with the PIN while locked.
- **Back up and restore** settings and servers to a file (never API keys or passwords).
- **Ctrl Tonal look**, as in PrintCtrl 1.17 for Android: every screen built from deep tones of one
  colour family (soft light ones in light mode), cards and settings lists as solid rounded blocks one
  tone above the background with icons in small tiles, the glowing progress ring for a running print,
  and the floating pill tab bar (see-through in the bar tone over a blur of what scrolls under it; the selected tab on a soft accent pill
  with its name). System, Light, Dark and Pure black themes. **Colour from wallpaper** (on by default)
  takes the tones from the phone's accent colour, otherwise from PrintCtrl's teal; **Reduce
  transparency** makes the tab bar solid. Switches and tabs tick through feedbackd. System fonts only.
- **A hidden easter egg**: keep a printer's page open while a print finishes and the oven goes "Ding!".
- English, Dutch, French and German following the phone's language.

### Instant alerts through ntfy

Under Settings › Notifications pick **Instantly, through ntfy**, enter your ntfy server, and copy
the push address PrintCtrl shows into a webhook notification provider in Bambuddy. PrintCtrl listens
on its own random topic; nothing goes through any other service.

## Build

```sh
scripts/make-sysroot.sh                          # once: the phone's libraries (Alpine aarch64)
scripts/build-phone.sh --release                 # cross-build for the phone
PHONE=user@172.16.42.1 scripts/install-phone.sh  # build and install into the phone's ~/.local
scripts/make-release.sh                          # the release tarball
cargo build                                      # a quick check on a computer
```

Translations come from the Android app's strings: `python3 -I scripts/i18n.py table . <PrintCtrl>/app/src/main/res`
(with `data/i18n/manual-*.json` for the Linux-only wording). The app icon comes from the Android
launcher layers: `python3 -I scripts/make-icon.py <PrintCtrl>/app/src/main/res/ data/icons/com.vknxworks.PrintCtrl.png night`.

Testing hooks: `PRINTCTRL_TEST=1` (a separate instance with its own app id and keyring items),
`PRINTCTRL_SEED`, `PRINTCTRL_TAB`, `PRINTCTRL_PAGE`, `PRINTCTRL_SCROLL`, `PRINTCTRL_WIDTHS` and
`PRINTCTRL_EGG=1` (plays the easter egg). In builds with the `testhooks` feature, `PRINTCTRL_TEST_FRAMES=<seconds>` scrolls the open tab's list for 4 s after that many seconds and prints the frame times; `CTRL_BLUR=0` turns the blur off and `CTRL_BLUR_RADIUS=<dp>` changes its radius (44 dp, as on Android).

License: GPL-3.0-only, like PrintCtrl.

Not possible on Phosh: **Hide in screenshots** and **Hide in recent apps** (apps can't hide
themselves from screenshots or the app switcher there; the switches are kept for exported settings
files), hiding other apps' floating windows over confirmations, the Android battery-optimisation
and ColorOS background advice (Linux has no per-app battery limits; PrintCtrl keeps running in the
background instead), Live Updates, notification channels and the notification permission prompt,
hiding names on the lock screen as Android decides it (PrintCtrl hides printer and job names in
notifications while the app lock is on), confirming "Forgot PIN?" with the phone's screen lock,
**NFC spool tags** (no NFC stack for apps on Phosh; the tag buttons are hidden as on phones without
NFC), the tablet and foldable layouts' Android window classes (the GTK layout adapts by itself), and
the Android Keystore/StrongBox (keys live in the keyring instead). **Colour from wallpaper**: Phosh
offers apps no wallpaper colours (Material You), so PrintCtrl works its tones out from the accent colour
chosen in the phone's settings (libadwaita's system accent) the same way Android does from its own
colour. **The app icon** is the Android one on its dark tile: a desktop icon can't switch tiles with
the theme, and Phosh has no themed (monochrome) icons. On Android the ntfy app receives
pushes; here PrintCtrl subscribes to your ntfy server itself. Pictures go to Pictures/PrintCtrl and
downloads to Downloads/PrintCtrl instead of the gallery, and "share to PrintCtrl" is "open with
PrintCtrl".
