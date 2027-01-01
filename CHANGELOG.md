# Changelog

What changed in each release of PrintCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/PrintCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.PrintCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.38 (2027-01-02)

**Fixed**

- With the phone on its side and the keyboard open there is only a low strip left for the app. The field you type in now stays in sight there in more cases, also with very large text
- Fans: a finger that goes up or down over the slider scrolls the page. Before, the printer got a new speed from it. The sliders for drying and the delay do the same
- A page can be scrolled with a finger that starts on a text that can be marked, such as a serial number
- The search fields have a name for screen readers
- Start time of a print: a number that can't be is now marked, and the app says what it can be. Before, the old number was kept without a word
- A finger that goes up or down over a number field scrolls the page and leaves the number alone. A tap on the field opens the on-screen keyboard
- When an ntfy server sends the app on to another server, that one is no longer told the address the app came from
- A newer library for the connection with the phone's keyring, where the app keeps its keys

Tested on a PC with the phone's system and a made-up printer: all pages, a fan set by tap and by drag, a finger that scrolls past it, right and wrong start times; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.37 with a PIN, a wrong and the right PIN, five starts while locked. Not tried: a real printer.

## v1.0.37 (2027-01-01)

**Fixed:** **The price of a spool stays exact.** The price per kg is shown with two decimals, and changing something else of a spool saved it rounded like that. Now the price is only sent when you change it.

- A search or filter in the archive that finds nothing says "No prints match" instead of "No prints yet" or an empty page.
- The fingerprint of a certificate is shown in groups of four, so that it's easier to compare.
- In a window of 360 pixels wide with the largest text, the right edge of the tabs is no longer cut off.
- Long messages are no longer cut off at the top and bottom in a narrow window or with very large text.

Tested on a PC in the phone's system against a stand-in that follows Bambuddy's published source, not with a real Bambuddy or printer.

## v1.0.36 (2027-01-01)

**The list of spools is up to date when you come back to it.** After you edited, archived or deleted a spool on its own page, the list asks the server again and keeps its place. Before, it could still show the old state.

**Typing a time in the print queue.** A text that is no time leaves the time as it was; before, it became 0.

**Smaller things.** A photo of a print opens under the title "Photo", and the small lines below a name are no longer drawn bold inside some buttons.

**Settings saved for the first time are always kept.** Rarely, a file that was read at the very moment it was first saved counted as unreadable until the next start. That was found in a test, never seen in the app.

Seen on a PC with the phone's system: a list of 108 spools, scrolled far down, a spool opened and one deleted; 24 pages in German and French on a screen of 360 points, also with larger text; starting with the app lock's file cut short, missing and damaged: PrintCtrl stayed locked; the saved server is still there after the update; 400 starts, half of them on one processor core and half of them with the app lock on. On a Fairphone 6: the update from the version before with a PIN, a wrong and the right PIN, and five locked starts. Not seen on the phone itself: the list of spools.

## v1.0.35 (2026-12-31)

**Fixed:** **Timelapses of a simple kind no longer stop at a jump.** On the Fairphone 6, in 1.0.34, the picture of a small video of the kind many chat apps make stood still for good after a jump, without a message, because the phone's video decoder can't take a jump there. The processor plays them now. If the phone's decoder fails in any other timelapse, the app goes on by itself at the same place without it, and says "Couldn't load this" when that fails too. A timelapse that arrived broken is fetched again the next time, instead of staying broken.

**Numbers in Spoolman.** When you added a filament or a spool, a weight with a typing mistake in it was left out without a word. It's marked in red now, and you can't go on until it's right or empty.

**Push through ntfy:** turning it off, or choosing another address, could leave the old connection to the ntfy server open. It's closed at once now.

Tested on a Fairphone 6 with made-up timelapses: one of this kind and a usual one, playing, a jump, the end and starting over; the fault brought about on purpose, playing and paused; a broken file; the update from 1.0.34 with a PIN, a wrong and the right PIN. On a PC with the phone's system: the numbers typed key by key, with what the server got read back, a broken timelapse opened twice, and 400 starts with and without a PIN. Not tried: a real printer's timelapse.

## v1.0.34 (2026-12-31)

**Fixed:** **The settings page shows what was read from a file.** After "Restore settings" it went on showing the choices from before until you left it; now it shows the new ones at once and stays where you were. In large text, a page that was open while the phone was on its side fits the screen again afterwards. After a window to save a file, the app could now and then close by itself; that is fixed. On the Fairphone 6, timelapses of some sizes (such as 640x352) made the whole app stand still when they started over or when you jumped in them; the processor plays them now. Tested on a PC with the phone's system and made-up data: settings saved to a file, every choice changed and the file read back, with the page compared before and after and after a restart; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.33 with a PIN, a wrong and the right PIN. A timelapse of 640x352 played to the end, over again and with a jump, and one of 1280x720 with a jump. Not tried: a real server.

## v1.0.33 (2026-12-31)

**"Forgot PIN?"** now asks this phone's keyring first. When the keyring had been locked while the PIN page was up and its question was closed or not answered, the connections with their logins and PrintCtrl's settings were deleted, and only then it turned out that the lock couldn't go. Now nothing is deleted until the keyring is open. (Found in tests on a PC with the phone's system.)

**Statistics:** the page no longer gets wider than a small phone's screen in larger text: long months and materials wrap beside their amount, and the weeks under the chart stay small enough. (Seen in a window 360 px wide; with a large amount it could have happened on a Fairphone 6 too.)

Tested on a PC with the phone's system and made-up data: "Forgot PIN?" refused at the phone's question, and with the keyring locked after the PIN page came: its question closed, not answered for two minutes, answered after 25 seconds, and a PIN typed meanwhile, with the app's files compared before and after; the PIN page; the pages in a window 360 px wide, in normal and larger text, in German and French; the first pages left alone for 30 seconds. On a Fairphone 6: the update from 1.0.32 with a PIN, a wrong and the right PIN, "Forgot PIN?" refused, five starts while locked. Not tried: the phone's own password prompt and fingerprint reader.

## v1.0.32 (2026-12-30)

**"Couldn't load this" after the keyring's password prompt was closed:** "Retry" didn't bring the prompt back, so the archive, the library, its trash, a printer's SD card and a spool stayed empty until the app was started again. "Retry" now asks for the password again, and the page loads by itself as soon as it's given. (Seen on a PC with the phone's system.)

Tested on a PC with the phone's system and made-up Bambuddy and Spoolman servers: the prompt refused, "Retry", then answered, on each of those pages; every page, light and dark, in normal and in very large text, in English, German and French, upright and on its side; the keyring shut, refused, and opened later, with and without a PIN; the PIN page with a keyboard and by touch, "Forgot PIN?" refused and agreed to; 400 starts, half of them locked. On a Fairphone 6, also with the made-up servers: the update from 1.0.31 with a PIN, a wrong and the right PIN, "Forgot PIN?" refused, five starts while locked. Not tried: a real printer, the phone's own password prompt and fingerprint reader.

## v1.0.31 (2026-12-30)

**Turning the app lock off:** a login that was renewed at that very moment could be saved in the locked form and be lost, so the app asked to sign in again. What is saved while the lock goes off now stays readable, and if the lock stays on after all, everything is locked up again. (Seen in ProxCtrl on a PC with the phone's system; PrintCtrl worked the same way, but it wasn't seen there.)

**Very large text:** the hints in empty fields get smaller letters instead of being cut off, and the long one for searching in SpoolmanDB is shorter, with its example in a line under the field. In the trash the whole line is shown, with the day the file is deleted for good.

**German:** dates are written with their dot ("29. Dez. 2026").

Tested on a PC with the phone's system and made-up Bambuddy and Spoolman servers: every page, light and dark, in normal and in very large text, in English, German and French, upright and on its side, and with very long names; a login renewed while the app lock was being turned off, and with the lock staying on; the keyring shut, refused, and opened later, with and without a PIN, and with the newer keyring service oo7, new and moved over; the PIN page with a keyboard and by touch, "Forgot PIN?" refused and agreed to; 400 starts, half of them locked. On a Fairphone 6, also with the made-up servers: the update from 1.0.30 with a PIN, a wrong and the right PIN, "Forgot PIN?" refused, five starts while locked. Not tried: a real printer, the phone's own password prompt and fingerprint reader.

## v1.0.30 (2026-12-30)

**Fixed: a keyring that answers late.** If your phone's keyring still waits for its password when you type your PIN, the lock page now says "Waiting for the keyring" and PrintCtrl opens by itself as soon as the password is given. Before, it gave up after 15 seconds and you had to type the PIN again.

**Fixed: the window that stood still.** Choosing "Instantly, through ntfy" while the keyring still waited for its password held up PrintCtrl for up to 15 seconds. You can go on now, and your last choice counts. (Found by reading, and corrected as well: other places where a keyring that doesn't answer could have held up the window.)

**A sign-in that is gone from this phone says so:** the page has a button "Sign in again" that opens the server's page with its address filled in.

**Very large text:** the name of the open tab, print jobs with their tags, projects and printers are whole instead of ending in "…". With the phone on its side, "Queue" stays whole beside the buttons for the spools in German, French and Dutch.

Tested on a Fairphone 6: updating over 1.0.29 with an app PIN, a wrong and a right PIN, five starts from the lock page, and large text. The rest was seen in the same system on a PC, with a made-up Bambuddy server; the start was repeated 200 times there. Turning the phone itself and a finger on the screen were not tried.

## v1.0.29 (2026-12-30)

**Fixed: a spool's page was wider than the screen** in French with very large text. What's left on the spool and the printer it's in go on in the next line now, headings such as "Usage history" are whole, and the icon and word of the round buttons stand in the middle.

**A picked JPEG XL picture is named as such:** for a QR code or a photo of a print, PrintCtrl says that it can't show JPEG XL pictures. Pictures with far too many pixels are refused before they're opened.

**The lock page on its side.** It starts at its top and goes back there after a wrong PIN, so "Wrong PIN" is in sight.

Tested on a PC with the phone's system and a made-up Bambuddy and Spoolman: 24 pages in German and French in very large text, the spool page with long names too; the PIN page with a keyboard and by touch, upright and on its side, "Forgot PIN?" refused and agreed to; damaged pictures from the server; 400 starts, half of them locked. On a Fairphone 6, with the same made-up servers: the update from 1.0.28 with a PIN, a wrong and the right PIN, "Forgot PIN?" refused, the spool page, five starts while locked. Not tried: a real printer or server, the phone's own password prompt and fingerprint reader.

## v1.0.28 (2026-12-30)

**Fixed: long names stay on the screen.** A long name without spaces, of a printer, a print or a spool, made some pages wider than the screen in normal or very large text. Such names now go on in the next line, and a long value stands under its name. The temperature graph waits for half a minute of values before it draws a line.

**The app lock.** With a keyboard, Enter gives your PIN also when a digit button has the focus; before, it typed that digit. After "Forgot PIN?" and Cancel you can type at once. And "Forgot PIN?" erases nothing any more if you opened the app with your finger while your phone was still asking for its password.

Tested on a PC with the phone's system and a made-up server: the pages with long names in normal and very large text, the pages in German and French in very large text, the PIN page with a keyboard, the PIN page and its questions in German and French in very large text upright and on its side, "Forgot PIN?" refused, agreed to, and agreed to after the app was opened by a made-up fingerprint. On a Fairphone 6: the update from 1.0.27 with a PIN, a wrong and the right PIN, "Forgot PIN?" refused, five starts while locked, a printer's page with its temperature graph. Not tried: a real Bambuddy server or printer, the phone's own password prompt and fingerprint reader.

## v1.0.27 (2026-12-29)

**Fixed: zooming in on the printer's camera shows the picture again.** Until now the full-screen camera showed mostly black after you zoomed in with two fingers, because the picture lay far too low. Now what is between your fingers stays there, you look around inside the picture and not in the black beside it, and turning the phone keeps the zoom and the place. Tested on a PC with the phone's system, two fingers on its screen and a made-up printer: zooming in and out, also at a corner and in very large text, looking around, turning there and back, and a camera that is set to a quarter turn. On a Fairphone 6: the update from 1.0.26 with a PIN, and opening the full-screen camera. Not tried: zooming with real fingers on the phone, and a real printer.

## v1.0.26 (2026-12-29)

**Better:** when you turn the phone while typing, or the keyboard opens, the field you type in stays in sight and you go on typing in it, also in questions such as "Your link". In long notes about a print, the page follows the line you write.

**Better:** with the phone on its side, a page without anything to show uses the height there is, and the last row of a list stops above the bar at the bottom.

Checked on a Fairphone 6 with a made-up server and a test build of the same code: update from 1.0.25 with a PIN, a wrong PIN refused, typing in "Your link", the statistics with large text. The rest was checked on a PC with the phone's system. Not tried: turning the phone itself, scrolling with a real finger, and a real Bambuddy with this version.

## v1.0.25 (2026-12-28)

**Better:** what goes wrong is now said in plain words, also when the phone's keyring doesn't answer while you connect a server or save its login: PrintCtrl says so, keeps what you typed and lets you try again.

**Fixed:** a long note about a print keeps its right height after the phone was turned; before, there could be an empty strip below it.

**Fixed:** "Forgot PIN?" only says it is done when PrintCtrl's keys are gone from the keyring too. If the keyring doesn't answer, the app lock stays on and you can try again.

**Fixed:** the app PIN and the saved logins survive a change of the phone's keyring service (from gnome-keyring to oo7). Before, a PIN changed after such a switch could end up in the keyring twice. Found by testing on a PC. Also closed: in rare cases a check at the start could keep the app from opening (seen in another Ctrl app, not in this one).

**Better:** at a large text size long answers and lines are shown whole.

Checked on a Fairphone 6 with a made-up server: update from 1.0.24 with a PIN, PIN changed, old PIN refused, the server still there. The rest was checked on a PC with the phone's system.

## v1.0.24 (2026-12-28)

The Queue no longer jumps up by itself after you tapped an arrow and scrolled down.
- **Fixed:** A page could keep old values until your next touch, when the end of a touch was missed.

## v1.0.23 (2026-12-27)

**Fixed:** The library loads the preview pictures of the files you see, and more as you scroll; before, it asked your server for all of them at once each time it opened. A tap on a greyed-out arrow in the queue no longer opens that print. Tried on a PC with the phone's system with 200 made-up files: 23 pictures were asked for on opening instead of 200, and each row that came into view got its picture, also after a search and in a folder. Tried on a Fairphone 6 as well: the update from 1.0.22 with a PIN, the library, and the arrows in the queue. Both with a stand-in server; a real Bambuddy was not tried.

## v1.0.22 (2026-12-27)

The arrows in the queue move a job up or down again; a tap on them opened the job instead. After unlocking, some lists kept showing a waiting circle; they now fill again. A sign-in your server refuses isn't sent again by the background checks, and one notification says so. A saved key or password that can't be read is never sent as an empty one; the form says so. A long press or a slow tap is kept while new data comes in. If the app locks while you change your PIN or turn the lock off, that ends and nothing is changed behind it; when you leave Settings during the question for your finger, the reader is given back. At large text titles, details, buttons, the month picker and the times under the charts fit the screen, with whole words. Messages appear on top of an open sheet instead of behind it, opening a folder in the library shows its path at once, and a refusal by Spoolman no longer speaks of Bambuddy's key. When a change of a filament or a folder is refused, the message says what the server said. A picture with too many pixels isn't opened any more; it could take all of the phone's memory. Tried on a PC with the phone's system, with made-up accounts and a stand-in server and fingerprint reader, in English, Dutch, German and French. Tried on a Fairphone 6 as well, also with made-up accounts and stand-ins: the update keeps your PIN and your fingerprint unlock, the arrows and taps in the queue, a refused sign-in at Bambuddy and at a proxy in front of Spoolman, the queue and a search after unlocking, and with very large text the month picker (in English) and the charts (in German). A real finger and real servers were not tried. The timelapse of a print was not tried.

## v1.0.21 (2026-12-26)

**Fixed:** When a change went out and no answer came, PrintCtrl no longer calls it a network error or a timeout: it says that it isn't known whether it was carried out, so check first before you do it again. A second tap could otherwise pause, move or start something twice. A web page that comes back instead of your server's answer, such as a proxy's sign-in page, no longer counts as done. When the app lock came on while "Turn off app lock" was still waiting for this phone's keyring, the lock could go off anyway; now it stays on. Checked with a stand-in server on a Fairphone 6 and on a PC with the phone's system; a real printer hasn't been tried.

## v1.0.20 (2026-12-26)

**Fixed:** Another app could bring up the page that sets a new PIN while the app lock was on; it can't any more (found by reading the code). Of the pages asked for while PrintCtrl is locked, only the last one opens after unlocking. Turning on "Unlock with fingerprint" asks for your PIN first. The PIN pages in Settings have a back button, and leaving one while the PIN is being checked no longer turns anything on or off afterwards. When something can't be saved, for example because the phone's storage is full, PrintCtrl says so. If the phone's keyring only answers while PrintCtrl is starting, the saved login is read again instead of being used empty; found by reading the code, not tried. Checked with stand-in servers and a stand-in fingerprint reader on the phone; a real Bambuddy or Spoolman and a real finger haven't been tried.

## v1.0.19 (2026-12-26)

**Fixed:** A damaged settings or server file is kept aside and reported, and the app lock stays on when its file is damaged. With the app lock on, saved logins that are locked with your PIN stay that way when the settings are damaged. While the phone's keyring doesn't answer, PrintCtrl says so instead of keeping you waiting, and saves nothing unencrypted. Switching to the second address says so when it couldn't be saved. A change that the server sends on to another address is no longer taken for done. Saving settings to a file no longer cuts an older file short when the phone is full. The PIN keys stay in place when the text above them changes. **New:** short vibrations in the same places as on Android; they follow the phone's feedback setting. Checked on a Fairphone 6 with a test server. Not tried: a real Bambuddy or Spoolman, scanning a QR code and the fingerprint; the vibrations were seen as requests to the phone, not felt.

## v1.0.18 (2026-12-24)

**Fixed:** Turning off the app lock while your phone's keyring doesn't answer now leaves the lock on and says so. Before, PrintCtrl could come back locked with no PIN that opened it, and you had to connect to your servers again. A keyring that doesn't answer no longer counts as a wrong PIN either. After wrong PINs, a wait that is over no longer starts again when you open PrintCtrl again.

## v1.0.17 (2026-12-24)

Pull down to refresh now also works when your printers fit on one screen. Panels that load something after they open now grow with it, so nothing stays hidden below the edge.

## v1.0.16 (2026-12-23)

"Forgot PIN?" now erases everything PrintCtrl keeps on this phone (servers, printer data, settings) and says exactly what goes, as on Android; cut off halfway, it finishes at the next start.

## v1.0.15 (2026-12-23)

Uses much less battery while a print is running: the printer cards change in place instead of being drawn again.

## v1.0.14 (2026-12-23)

"Forgot PIN?" erases your servers and what was kept from them before the lock comes off, and finishes at the next start if it was interrupted. Spool pages fit the screen in every language at large text, the order button says it sorts, taps during a refresh are no longer lost, and the settings say correctly how the PIN and fingerprint are protected on Linux.

## v1.0.13 (2026-12-22)

Network and system errors say what is wrong in plain words and in your language, without technical codes.

## v1.0.12 (2026-12-22)

A spool's actions now sit three to a row so none is cut off, the full-screen camera's title and buttons are readable in light mode, and the live camera keeps the app more responsive by preparing pictures in the background.

## v1.0.11 (2026-12-22)

Behind another app or with the screen off, PrintCtrl now stops its camera streams and, when notifications are off, the live printer updates too; everything is fresh again the moment it is back in front.

## v1.0.10 (2026-12-22)

Tapping the tab you are already on scrolls its list back to the top. Messages at the bottom of the screen wrap instead of being cut off. The QR code reader was updated (a security fix in one of its parts).

## v1.0.9 (2026-12-16)

App lock hardening: the lock survives a deleted lock file, "Forgot PIN?" asks for the phone password, and the app locks when the screen locks. Plain HTTP is only accepted for new servers on your own network.

## v1.0.8 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.7 (2026-12-15)

The floating tab bar sits lower: 12 px above the bottom edge instead of higher up, with lists, mini player, buttons and toasts moved along.

## v1.0.6 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.5 (2026-12-14)

Can hand its notifications to NtfyCtrl, the shared ntfy service: one small background process for all Ctrl apps instead of each app staying resident. Notifications look exactly the same. Without NtfyCtrl the app works on its own as before.

## v1.0.4 (2026-12-14)

Screens line up with the Android app: content and top bars 20 px from both edges, no doubled top bar padding.

## v1.0.3 (2026-12-14)

The Ctrl Tonal look of the Android app: colours from one tone (colour from the system accent by default), floating tab bar, progress ring hero, new cards and top bars, the Ding! easter egg, new app icon, system fonts.

## v1.0.2 (2026-12-14)

Missing icons bundled or replaced; printer page fits the screen in German; quitting no longer leaves a frozen progress notification; Source code and Report a bug link to this repo.

## v1.0.1 (2026-12-13)

The app could make two encryption keys at once and lose data sealed with the first; background checks could hang the first time they needed the keyring.

## v1.0.0 (2026-12-13)

First release.
