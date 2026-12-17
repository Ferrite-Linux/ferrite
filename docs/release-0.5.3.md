**Ferrite 0.5.3 Home** is a stable update for x86_64 and ARM64.

Open **Osmium → Updates**, check for updates, download and restart. In a terminal, run `ferrite update`, save your work and run `ferrite restart`.

### What's changed

- The pointer now shows what it does: a text cursor over text, arrows on window edges and corners and while resizing, a hand over links and while moving a window. Every shape uses your accent colour, in the dark and light styles, and older X11 apps use them too.
- Daily backups and folder copies no longer stop at a file that can't be read. They copy the rest and say how many items were left out, and an interrupted backup no longer leaves a partial copy behind each time.
- The installer says on the disk page when a disk isn't blank, and can be tried again after a failed installation.
- Typing the start of an app's name in the launcher finds the app before settings: "di" opens Disks.
- In Files, shares picked from a server's list open. Bookmark import and network shares are now part of the Rust apps instead of Python scripts.
- The lock screen is readable in the light style.

This release has no new ISO. For a fresh installation use the [0.5.1 installer](https://github.com/Ferrite-Linux/ferrite/releases/tag/v0.5.1), then update normally.
