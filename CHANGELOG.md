# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- A click on a panel copy always presses the real icon with one mouse click, for both buttons.
- If the app keeps its window open, the next click on its copy brings that window to the front instead of closing it.
- The cursor no longer visibly jumps when Nook clicks an icon for a panel copy.

### Fixed
- Clicks on panel copies are no longer lost: Nook waits until the icon can take the click.
- A window opened from a copy, like Google Drive's, stays open instead of being closed by mistake.
- A click on a panel copy opens the app once, without a second click.
- A right click on a copy works even if the button is held a little longer.
- Closing a copy's popover with a click on `<` is faster.
- A click anywhere on a panel copy works, including the transparent parts of its icon.
- Clicks on copies no longer race with a click on `<` or with each other.

## [0.5.1] - 2026-12-12

### Fixed
- A right click on a panel copy opens the icon's right-click menu.
- Clicks on panel copies open the app reliably; Ollama no longer opens only every other time.
- Closing a copy's menu with a click on `<` no longer plays the error sound.

## [0.5.0] - 2026-12-12

### Added
- macOS 27 support. Nook hides icons by telling macOS which apps may show in the menu bar, instead of moving them.
- The panel under the menu bar shows copies of hidden icons; clicking a copy opens the real one.
- Nook remembers every menu bar icon, including apps that restart, and keeps their pictures on disk, so the panel is ready right after launch.
- Settings show the release number next to the version, for example 0.5.0 (118).

### Changed
- In the editor, the main row keeps the menu bar order; a gray note explains how to reorder icons with ⌘-drag. The row you drop into is highlighted.
- A click outside Nook collapses the menu bar, in addition to the timer.

### Fixed
- A click on a panel copy right after expanding the menu bar no longer gets lost.
- Docker and Google Drive no longer disappear from the menu bar and the panel.

## [0.4.11] - 2026-10-26

### Fixed
- The automatic layout switch, clicked while Nook is moving icons, flips back to the real setting instead of showing the wrong one.
- With the settings window on an external monitor, icons dropped in the editor no longer land under the notch.

## [0.4.10] - 2026-10-26

### Fixed
- Without the Screen Recording permission, panel icons no longer show next to the notch: the panel divider stays wide, and Nook does not try to take a shroud snapshot it cannot get.

## [0.4.9] - 2026-10-26

### Fixed
- The menu bar collapses by itself after a copy's menu is closed; before, auto-collapse was lost if it fired while the menu was open.
- The saved panel is what you set in the editor. A move of Nook's own that misses no longer rewrites it: Nook retries once and keeps the saved order. Switching automatic layout off and on brings back the same panel.
- Restoring the panel after automatic layout is faster, and the mouse is taken only while an icon is actually moving.
- Editor drops work while the menu bar is collapsed: Nook expands it first, and tiles stay locked until the move is checked against the menu bar.
- With `<` out of order, the editor no longer shows `<` itself as a tile.
- A possible crash when Nook recreated its menu bar items while macOS sent a window notification.

### Changed
- Nook writes to the system log only with the `debugLog` flag; without it, nothing.
- Inside: the controller is split by job, the menu bar is read by one background thread, every timer has one owner.

## [0.4.8] - 2026-10-25

### Changed
- Nook.app is built in release mode. The debug build checked every system call signature at runtime: 14% CPU with the menu bar collapsed and 38% expanded. Now it is near 0% collapsed and about 3% expanded; the binary is 0.6 MB instead of 5.7 MB.
- The order watchdog runs only while the menu bar is expanded. An order broken while collapsed shows ⚠ after the next expand.
- While an icon's menu is open, Nook asks the system about that one window instead of listing all windows.
- One menu bar read lists windows once less, and the window list is parsed without creating strings for every window.

## [0.4.7] - 2026-10-25

### Fixed
- A menu opened from a panel icon now opens near the notch. The panel divider is narrow (12 pt), so panel icons sit at the notch under the shroud, which shows a snapshot of the empty menu bar strip. When space at the notch is tight, the divider is 500 pt.
- The shroud catches clicks, and Nook does not become the active app because of them.
- The shroud steps aside when the active app's menu reaches its strip (for example Keynote) and returns right after.
- Gray ghost: the shroud is not re-captured while an icon's menu or window is open.
- The watchdog never moves `<`. When macOS hides it for a while, Nook waits; ⚠ shows only when the order is mixed up.
- An old menu bar read no longer overwrites a fresher one.

## [0.4.6] - 2026-10-15

### Fixed
- After a reboot `<` could end up far left, off screen, and stop responding to clicks. Nook no longer loses the place of its own items when it recreates them, and on a first launch puts `<` at the right end of the menu bar.

### Changed
- Strict watchdog: if `<` is off screen, under the notch or out of order with `|`, Nook expands the menu bar, refuses to hide anything and shows ⚠. A `<` that left the visible area is put back at the right end once per launch.

## [0.4.5] - 2026-10-05

### Changed
- While the menu bar is expanded, Nook reads it once a second instead of every two seconds, with every check in one pass: an icon of a closed app leaves the panel within a second. A collapsed menu bar still costs nothing.
- Panel snapshots reuse the list of windows from ScreenCaptureKit until an icon is missing from it, so each read is cheaper.

## [0.4.4] - 2026-10-05

### Changed
- Layout follows one documented logic (ADR 022): the menu bar is read in one place, one model decides which icons are in the panel, and the panel and the editor only show that model.
- Icons in the panel are never visible in the menu bar: the panel divider stays wide in manual layout and is resized after every read.
- A click on a panel image presses the real icon where it is hidden; its menu opens at the left edge of the screen.
- In automatic layout the panel divider leaves the menu bar, so there is no gap between icons. Turning automatic layout off restores the saved manual layout.
- The panel changes only on real events: a drop in the editor, a Cmd+drag, an app adding or removing an icon. Width changes and the notch no longer move icons between rows.
- The panel keeps an icon's last image when a new one can't be taken, instead of dropping the icon.
- The saved panel order keeps closed apps, so their icons return to their place.

### Removed
- Narrow mode and the menu bar shroud.

## [0.4.3] - 2026-10-04

### Changed
- Logging goes to the macOS unified log (subsystem `com.hypnosis.nook`): failures and key events always, details only after `defaults write com.hypnosis.nook debugLog -bool YES`. The file log in `/tmp` and the `debug-log` build feature are gone.
- Behaviour tuning values (menu bar widths, timings, tolerances) are kept in one place.

### Removed
- `scripts/test-stand.sh`, the placement test stand that relied on the file log.

## [0.4.2] - 2026-10-04

### Changed
- README and project overview rewritten in English.
- Minimum macOS version lowered to 15 Sequoia; tested on 26 Tahoe only.
- `scripts/install-local.sh` picks the signing identity from `.private/signing.env`; `--adhoc` signs like a release build, `--reset-permissions` resets Nook's permissions.

### Removed
- Temporary menu bar probe from the debug log.

## [0.4.1] - 2026-10-04

### Fixed
- The panel order survives a Nook restart: it is saved by app name and restored once the panel icons are recognised.

## [0.4.0] - 2026-10-04

### Changed
- No more Apply: dropping a tile in the layout editor moves that one icon in the menu bar right away. See ADR 020.
- The editor mirrors the menu bar: the main row follows the real order, including icons hidden behind the notch; a drop that lands elsewhere shows where the icon really went.

### Fixed
- A second drop no longer fails while the layout editor is open: the divider no longer narrows under it.
- With the camera indicator on, hidden icons no longer scramble the editor order.
- Drops next to the notch no longer release under the notch.
- Nook no longer crashes if a background thread fails while holding a shared lock.

## [0.3.2] - 2026-10-04

### Fixed
- One icon that refuses a targeted move no longer switches all later moves to visible dragging until Nook restarts.
- If a stuck Apply is cancelled, the divider widens again and panel icons stay hidden.
- Turning off automatic layout no longer triggers an unexpected Apply later when the divider is disabled.
- No more false "some icons are too close to the edge" warning after turning off automatic layout.

## [0.3.1] - 2026-10-04

### Added
- Settings → Permissions: a button that resets Nook's permissions, and a hint when the granted permissions no longer apply.
- Turning off automatic layout puts the manual order back into the menu bar right away.

### Changed
- Apply is much faster and invisible: icons are moved by events addressed to their windows, like Ice on Tahoe, and the cursor stays hidden. A run takes a fraction of a second instead of several seconds. Dragging is used only as a fallback. See ADR 019.
- The panel and the layout editor refresh right after Apply.
- "Not everything landed" now checks the whole menu bar: the main row order and which side of the divider each icon is on.

### Fixed
- Apply no longer needs a second press to get the order right: the divider is not recreated when it is already in place.
- Panel icons no longer show up in the menu bar after Apply while screen recording is active: the system recording indicator is no longer treated as an icon.
- Moving the mouse during Apply no longer breaks the layout: an icon whose snapshot failed keeps its place in the editor.
- Apply no longer drags Nook's own divider or pushes icons under the notch when everything fits.

## [0.3.0] - 2026-10-03

### Added
- Panel for icons hidden under the notch: a strip under the menu bar shows snapshots of the icons the notch hides. Clicking a snapshot presses the real icon, and its menu opens next to the panel. See ADR 012, 016, 017.
- The panel follows the macOS light/dark theme and refreshes its icons every 2 s while open.
- Settings window with General, Layout and Permissions sections. The layout editor arranges icons between the main row and the panel and moves the real menu bar icons on Apply; icons that refuse to move stay put. See ADR 013.
- Automatic layout option in Settings → Layout: the panel shows every icon that doesn't fit in the menu bar, with no manual arrangement. See ADR 018.
- Permissions window on launch: explains both permissions and opens the matching System Settings pane.
- Dock icon while a Nook window is open.

### Changed
- The panel needs two macOS permissions: Screen Recording (snapshots of the menu bar only) and Accessibility (pressing the real icons). Hiding icons works without them.
- The first panel open is instant: icons and their Accessibility items are captured at startup.
- Builds are ad-hoc signed, so permissions must be granted again after each update. If Nook is already switched on in System Settings but still asks, remove it with − and grant again (ADR 011).

## [0.2.1] - 2026-07-12

### Added
- Blocked-state anchor icon: when hiding is blocked (spacer not left of the anchor, wrong order), the anchor now shows a composite `‹ ⚠` icon — a chevron with an overlapping warning triangle — instead of a bare `⚠`. Built from two real SF Symbols as a template image, so it follows the menu bar theme. Pipeline in `assets/blocked-icon/`.

## [0.2.0] - 2026-07-11

### Changed
- Minimum supported macOS lowered from 26 (Tahoe) to **13 (Ventura)**. The app
  now runs on macOS 13 and later. `LSMinimumSystemVersion` and the linker
  deployment target are set to 13.0; all APIs used (NSStatusItem, SF Symbols,
  `SMAppService.mainApp`) exist since macOS 13 or earlier.

## [0.1.2] - 2026-06-08

### Added
- "Open at Login" toggle in the context menu — registers/unregisters the app as a login item via the native `SMAppService.mainApp` API (no login helpers, no LaunchAgent plists). The checkmark reflects the current state. See ADR 009.

### Changed
- The context menu now shows the version (`Nook X.Y.Z`) as the top item, replacing the old "About" entry.
- Removed the `⌘Q` shortcut from the Quit item — just "Quit" now.

### Fixed
- Context menu no longer overlaps the menu bar on first open (no more scroll-arrow `^` hiding the first item). The menu is anchored to the button's bottom edge so it drops downward. See ADR 010.

## [0.1.1] - 2026-06-05

### Fixed
- App name is now capitalized as **Nook** (`CFBundleName` / `CFBundleDisplayName`), per Apple's Human Interface Guidelines — the bundle and Finder name were lowercase `nook` in 0.1.0. The binary, bundle id and download file names stay lowercase.

## [0.1.0] - 2026-06-05

First release. Hiding extra menu bar icons — the foundation is in place and
verified live on Tahoe.

### Added
- Icon hiding via a spacer: two status items — a visible anchor `<` (click to hide/show icons) and a spacer-cutter `|` that expands to roughly the screen width and pushes the icons left of it off the edge.
- Order guard: the spacer only expands when it is actually left of the anchor (X-coordinate check). Otherwise hiding is blocked and the anchor shows `⚠` with a hint to fix the order via Cmd+drag. Prevents the "`<` flew off the edge" bug.
- Auto-hide: 1 second after launch and after 3 seconds of inactivity (once the mouse leaves the menu bar).
- Right-click context menu on the anchor: About and Quit.
- Item positions are remembered via `setAutosaveName` (persist across restarts).
- Agent app with no Dock icon (`LSUIElement`); builds `.app` + `.dmg` through `make-dmg.sh` (ad-hoc signed).

### Changed
- Sprints `01_CORE_status-item-ffi` and `02_CORE_hide-show` completed and moved to `sprints/archive/`.
