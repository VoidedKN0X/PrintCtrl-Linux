# PrintCtrl for Linux phones: development

Building, testing and the test hooks. What the app does and how to install it: [README.md](README.md).

Test hooks (every `*_TEST*` variable, screen hooks, test-only options, frame measurements,
`CTRL_BLUR*`) exist only in builds with the `testhooks` cargo feature, which is off by default and
never used by `scripts/build-phone.sh --release` or `scripts/make-release.sh`:
`scripts/build-phone.sh --profile phonetest --features testhooks`, `cargo test --features testhooks`.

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

`CTRL_FONT_SCALE=1.25` (testhooks) scales every text like the phone's text size setting, to check layouts.
