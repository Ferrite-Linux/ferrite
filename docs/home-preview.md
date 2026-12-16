# Ferrite 0.5 Home preview

The development branch starts at v0.4.2 and keeps that version number until release preparation. The 0.4.2 installers do not contain the preview.

## Try it

| Where | Action | Expected result |
| --- | --- | --- |
| Launcher or Settings | Search for “make computer faster” and press Enter | Power mode opens. The current profile stays selected. Available choices depend on hardware. |
| Launcher | Try “make text larger”, “dim screen”, a recent filename or “12 * 8” | A matching setting, file or calculation appears. Exact application names come first. |
| Osmium | Search for “Photoshop”, “Microsoft Office” or “Premiere Pro” | The local catalogue suggests compatible alternatives if available. |
| Settings → Welcome | Choose a desktop, review shortcuts and set default applications | Open this page again at any time from Settings. |
| Settings → Appearance | Switch between Ferrite, Classic and Dock | The panel changes. Daylight rotates wallpapers at 06, 10, 17 and 20 local time. |
| Files | Ctrl+T, Ctrl+Tab, Ctrl+Shift+Tab and Ctrl+W | Open, cycle and close tabs. Each tab keeps its folder and history. |
| Files | Ctrl+D or Ctrl+Z | Toggle a folder bookmark or undo the last move to Trash in that window. |
| Files | Ctrl+F or Ctrl+Shift+F | Filter this folder or search by name in subfolders. Press Enter to run a recursive search and click a match to reveal it. |
| Files | Space on a selected file | Preview a picture, first PDF page, text excerpt, video still or cover. Space or Escape closes it. |
| Media | Play a song and open Quick Settings | Previous, play/pause and next control the registered Ferrite player on the session bus. |
| Osmium → Updates | Look for the previous system image | Rollback requires an eligible previous deployment, confirmation and authentication. Restart separately. |

## Boundaries

Search runs locally using cosine similarity over sparse English concept vectors and curated examples. It has no model download or cloud dependency. The launcher checks recent files only. Recursive search in Files skips symlink traversal, respects the hidden-files preference and stops at 200 matches or 100,000 entries.

Welcome copies ordinary files into a new numbered folder on an already mounted destination. Keep Settings open until completion. Use a separate drive and verify the copy. A failed transfer can leave a partial folder. The copy skips links and special files and does not preserve ownership, modes or timestamps. Restoring this way creates a separate copy.

## Before publishing 0.5

- Test on a disposable installed VM with multiple system images. Verify authentication cancellation, a pending update, a rollback, a reboot and a return to the newer image.
- Test on hardware with and without power profiles, small displays and different scale factors. Check media control handoff with multiple players.
- Try a disconnected backup drive, a full destination and a large file tree. Test restoring independently before relying on backups.
- Keep scheduled versioned backups, browser bookmark migration, network share discovery, system sounds, workspace transitions and boot menu styling on the roadmap.
- Develop side-by-side installation and disk encryption separately. Validate partition preservation, recovery and booting both operating systems using disposable disks before enabling either option.
