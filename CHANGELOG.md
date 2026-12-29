# Changelog

## Unreleased

- Pilune has its own workspaces. The bar shows them, with the apps in each one, instead of the app icons. Alt+1…9 switches, Alt+Shift+1…9 takes the window along and Alt+D goes back. While GlazeWM runs, the bar shows its workspaces instead. Turn it on in Settings > Workspaces.
- The windows of a workspace can share the screen instead of covering each other. Each window can also float or fill the screen, and the mouse or the keys move, resize and swap tiles. The window in use can have a colored border, with its color and width in Settings > Workspaces > Window borders, and Alt+Shift+O numbers the workspaces in use from 1 again. The rules and keys follow GlazeWM. Turn it on in Settings > Workspaces > Tiling.
- Windows in the workspaces can be a little see-through, have square or round corners, or go without a title bar. The mouse pointer can go along when a key takes you to another display or window, and the keyboard can follow the mouse. All of it is off at first, in Settings > Workspaces > Tiling.
- With workspaces on the primary display only, a window that you move to another display or open there fills it once, like a single tile. After that it is yours to move.
- The border of the window in use also goes around dialogs and around Pilune's own Settings window.
- A window that you drag between displays no longer flickers. It takes its new place when you let go of it.
- Windows that do not get as small as their tiles are stacked on top of each other instead of covering each other or leaving the screen.
- Settings > Workspaces can leave the workspaces off the bars of the other displays, which then show the app icons.
- A link that opens in a browser on another workspace takes you to that workspace.
- The bar and the pill come back on top by themselves when an app window gets above them.
- A window that opens from a link or another app comes to the front at once instead of flashing behind the others.
- An icon after the workspaces shows whether new and dragged windows go side by side or below each other. A click changes it, like Alt+V, and each workspace keeps its direction until you change it.
- Workspaces can have names, stay on the bar while they are empty and open on a display of your choice. Set this in Settings > Workspaces > Single workspaces.
- Pick a widget in Settings > Bar > Widgets to see its own settings right there.
- You can set your own keys for windows and workspaces, also ones that start a program, with the commands GlazeWM uses. Settings > Workspaces > GlazeWM takes over its settings file and lists what Pilune does not have.
- An app can always float, be left alone or open in a chosen workspace. Set this in Settings > Workspaces > Rules for new windows.
- Workspaces return to a display when it is plugged in again. Alt+Shift+A, F, D and S take a workspace to the display on the left, right, above or below, and each bar can list only the workspaces of its display.
- Alt+Tab can stay within the workspace in use. Turn it on in Settings > Workspaces.
- The date stays beside the time on the bar. It no longer comes and goes with what the pill shows.
- Notifications can wait behind an icon on the bar. New ones still show on the pill for a few seconds first, or not at all if you prefer. Turn it on in Settings > Notifications.
- Settings > Bar has sliders for how round the floating clusters and the pill are, and for the gap to the left and right screen edges.
- The main panel has the buttons of the pill's right-click menu, and a right-click on the panel opens that menu.
- The workspaces are a widget of their own in Settings > Bar > Widgets, so they can go before or after any other and stand beside the app icons.
- The bar has four places for widgets: both screen edges and both sides of the pill. Drag a widget there on the bar or in Settings > Bar > Widgets, where the preview now matches the bar.
- The Win+X menu has Sleep, Hibernate, Sign out, Restart and Shut down. The last three ask once more before they close your apps.
- Plugins you installed show up in the widget gallery.
- The Settings window can be resized and maximized, and fills the place a tiling window manager gives it.
- An old reminder no longer pops up again each time Pilune starts.

## 0.1.3 (2026-12-28)

- The scrollbar of a long card, such as Messages, no longer runs over the text.
- Clicks in empty space around the bar and pill now reach the app underneath, including after the bar hides.
- New notifications expand the pill to two lines and leave an unread dot until you view them.
- Browser music now retries late artwork and uses a music note instead of a browser logo or the previous song’s cover.
- Arrange tiles keeps the last rows visible when a scrolled list gets shorter.
- Dragging a tile during rearrangement now picks up the tile under the pointer at mouse-down.
- The Outside pill scrollbar no longer covers the right edge of draggable tiles.
- Overview and About now show the current version, automatic update status, last check and update action.
- Update checks remember GitHub responses and rate-limit waits across restarts.
- A failed download no longer discards an earlier verified installer.
- Pilune now hides the Windows taskbar on secondary displays too when Windows places it at the top.
- Bar widgets appear only once, even when the right-hand list repeats the default apps widget.
- Widgets that switch sides no longer slide through the center pill.

## 0.1.2 (2026-12-28)

- The bar starts simple: Start, your apps and the status icons. Projects, PC usage, AI usage, GitHub and the wallpaper button are still in Settings > Bar > Widgets. If you never changed the old layout, you get the simple one too.
- The main panel starts with everyday tiles only. The coding ones are in Settings > Pill and notch.
- Clicking the input language on the bar switches it in every app, including Japanese and other input methods, and the label no longer lags one language behind.
- Moving the bar to the bottom gives the space at the top back even when something else still sits at the bottom, and space left behind by a bar that is gone is cleaned up.
- Settings opens on an Overview page: click a part of the miniature screen, or pick what you want to change, to go straight to its settings.
- Everything about the bar is on one page, split into Style and Widgets. Theme and text keeps only colors, text size, language and motion.
- Every settings page says in one line what it covers.

## 0.1.1 (2026-12-28)

- Settings has a Pill and notch page with the shape, position and hiding options first. Open it from the side list, by right-clicking the pill, by clicking the pill in the bar layout, or by searching for "notch".
- Bar position and language are no longer hidden under Advanced.
- Start shows the login name for accounts without a display name, and right-clicking the Windows button opens Pilune settings.
- The bar survives a moment without any display, such as locking a remote session.
- Startup apps on blocked or unreachable paths are no longer called missing, and missing air quality is no longer shown as good.
- Wi-Fi now explains blocked location access and links to Windows settings.
- Settings > About can copy system details and recent error codes for a bug report without sending anything.
- Game controllers show their battery: Xbox (four levels, or a percentage over Bluetooth), DualSense, DualShock 4, Switch Pro and Joy-Con.
- Device batteries can read standard HID reports and more Logitech peripherals, distinguish full from charging, and copy HID details for troubleshooting.
- The space of a bar or pill moved to the other edge is released again.
- The Sleep button works on PCs with Modern Standby, and the power buttons stay in place while asking to confirm.
- A bolt marks mice, keyboards and headphones that are charging.
- Vietnamese typing apps keep their own tray icon, and a newly installed one appears on the bar by itself.

## 0.1.0 (2026-12-28)

First version.

- Bar with app icons, window previews, its own system tray and 48 widgets, on every monitor. Drag items to reorder them, and right-click empty space for the quick menu.
- Pill with clock, music, timers, downloads, agents and the main panel. Scroll or drag between pages, and build your own.
- Windows notifications on the pill, with replies and app actions.
- Lyrics that light up word by word, and optional animated covers.
- Start with search, calculator and commands, Alt+Tab, window layouts and Control Center with Wi-Fi, Bluetooth, sound, displays and batteries.
- Clipboard history, screenshots with text recognition, a file shelf, file sorting and downloads.
- Focus sessions, calendar with meeting links, mail, subscriptions and a teleprompter.
- Task manager and cleanup tools.
- Coding agents, AI usage limits, dev ports, Docker, Git, GitHub, a drop-down terminal and AI chat.
- 29 plugins, 1,276 gallery themes and wallpapers for each display.
- English and Vietnamese.
- An installer that needs no administrator rights, updates from GitHub Releases checked by SHA-256, and an optional administrator helper.
