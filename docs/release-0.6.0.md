**Ferrite 0.6.0 Home** is a stable release for x86_64 and ARM64, with new installers.

Already on Ferrite? Open **Osmium → Updates**, check for updates, download and restart. In a terminal, run `ferrite update`, save your work and run `ferrite restart`.

### The desktop

- An on-screen keyboard for touchscreens. It comes up when you tap into a text field, also on the login and lock screens, in the launcher and in apps such as Firefox. There's a button for it in the panel, and you can turn it off in Settings → Keyboard & mouse.
- Things move: windows open, close, minimize, snap and maximize smoothly, and so do workspaces, the launcher, menus, switches, pages and scrolling. Reduced motion in Settings → Accessibility turns that off.
- Osmium sets up Flathub by itself, and installing Flatpak apps no longer asks for a password.
- The Wi-Fi hotspot in Settings → Network works; a program it needs was missing.
- The login screen has the accent colour and wallpaper of the account, from the start and not only after signing out. Whoever signed in last is already selected.

### The installer

- Connect to Wi-Fi or plug in a cable, and you get the newest Ferrite right away. You can skip that.
- Install alongside Windows or another Linux. Ferrite uses free space, or makes the other system's partition smaller; you choose how much. It asks before erasing anything.
- The disk is encrypted by default, with your password and a recovery key. One switch turns that off.
- The x86_64 installer also starts on computers with a legacy BIOS. Secure Boot can stay on.
- The boot menu has Ferrite's look and lists your other systems.

### Good to know

- Have a backup before you install alongside another system. Shut Windows down completely first: hold Shift while you choose "Shut down". If Windows uses BitLocker, its partition can't be made smaller from here: make free space in Windows' own Disk Management, and have your BitLocker recovery key at hand.
- Changing your login password doesn't change the password of the disk.
- With Secure Boot on, third-party drivers such as NVIDIA's don't load.
- The screen doesn't turn by itself on tablets yet.

### Installing

Large ISOs come in parts because of GitHub's 2 GiB file limit. Join them, then check:

```sh
cat ferrite-x86_64.iso.part* > ferrite-x86_64.iso
cat ferrite-aarch64.iso.part* > ferrite-aarch64.iso
sha256sum -c SHA256SUMS --ignore-missing
```

Write the ISO to a USB stick, start the computer from it and follow the installer.
