**Ferrite 0.5.1 Home** is available through the normal stable update channel.

Already using Ferrite? Open **Osmium → Updates**, check for updates, download the update and restart. No reinstall is necessary. For terminal users, run `ferrite update`, save your work and use `ferrite restart` when ready.

## Faster queues in Osmium

The first install starts immediately. Keep choosing apps while it runs. Osmium groups waiting apps into transactions of up to 16 per source. Fedora and Flathub can install in parallel. Updates, removals and driver changes still run separately. A missing catalogue entry no longer has to block the rest of a batch. Download time depends on network speed and the runtimes your apps need.

## Also included in Home

- Type **make computer faster** in the launcher or Settings to find Power mode.
- Explore Welcome for desktop layouts, defaults, bookmark imports and daily folder backups.
- Try tabs, bookmarks, recursive search, Space previews, guest SMB shares and Trash undo in Files.
- Control playback from Quick Settings, try notification sounds and switch workspaces with reduced motion on or off.

## Before installing

Back up your data. Use a dedicated blank disk for a second OS. Ferrite does not resize partitions. Disabling disk protection erases the selected drive. The experimental encryption path stays hidden and is for disposable VM tests only. Network shares currently require guest access. Scheduled backups are full copies and need free space.

## Download

For Intel and AMD choose x86_64. For ARM64 choose aarch64. Download every numbered part for your architecture plus SHA256SUMS into a fresh folder. On Mac or Linux run the following, substituting aarch64 throughout for ARM.

```sh
cat ferrite-x86_64.iso.part* > ferrite-x86_64.iso
grep '  ferrite-x86_64.iso$' SHA256SUMS | shasum -a 256 -c -
```

On Windows use Command Prompt to join the three parts, then compare the reported hash with SHA256SUMS.

```bat
copy /b ferrite-x86_64.iso.part0+ferrite-x86_64.iso.part1+ferrite-x86_64.iso.part2 ferrite-x86_64.iso
certutil -hashfile ferrite-x86_64.iso SHA256
```

Boot the verified ISO with UEFI enabled. Stable installations follow `ghcr.io/ferrite-linux/ferrite:latest`.
