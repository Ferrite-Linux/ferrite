# Ferrite 0.5 Home preview

Use a disposable UEFI VM with a dedicated blank virtual disk. This build follows the preview channel. Keep stable installations on 0.4.2.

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

## New in preview 1

- In Welcome, select a source and destination and choose **Back up daily**. A user timer runs at midnight or catches up at sign-in. Each version is a complete copy. Keep the destination connected, monitor free space and remove unneeded copies manually. Stop the schedule before changing drives. A missing marker stops the job. Copies remain unencrypted unless the destination itself is encrypted.
- Export bookmarks as HTML in your old browser. Import the file in Welcome. The local collection opens in Firefox. Use its HTML import command to add the saved links to your profile. The collection keeps the first title for each HTTP or HTTPS address and flattens folders.
- Files → Network discovers local SMB servers via DNS-SD. Select a share or enter its address. Guest access is required. Password-protected shares are outside this preview.
- Settings → Sound enables notification chimes. Do Not Disturb silences them. Workspace changes animate incoming windows together unless reduced motion is enabled.
- The UEFI installer has a revised boot menu. Protection defaults on and checks for existing partitions, filesystem signatures and mounts. Dual boot uses two drives with separate EFI partitions and the firmware boot picker. There is no partition resizing or shared EFI setup.
- The LUKS2 experiment requires a disposable blank disk and the boot argument `ferrite.test_luks=1`. The initial password unlocks root. Changing your login password leaves the original disk passphrase unchanged. Boot and EFI remain unencrypted. No separate recovery key is generated. Do not use for real data.

## Before publishing stable 0.5

- Test on a disposable installed VM with multiple system images. Verify authentication cancellation, a pending update, a rollback, a reboot and a return to the newer image.
- Test on hardware with and without power profiles, small displays and different scale factors. Check media control handoff with multiple players.
- Try a disconnected backup drive, a full destination and a large file tree. Test restoring independently before relying on backups.
- Verify guest networking, import into a real browser profile, multi-day backup scheduling and low-space behavior.
- Validate disk preservation and encrypted boot in disposable machines. Keep same-disk dual boot and encryption recovery work separate until tested.
