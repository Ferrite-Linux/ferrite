Ferrite Home is a development preview for disposable UEFI virtual machines. The stable channel remains on 0.4.2.

- Type **make computer faster** in the launcher or Settings to find Power mode.
- Explore Welcome for desktop layouts, defaults, bookmark imports and daily folder backups.
- Try tabs, bookmarks, recursive search, Space previews, guest SMB shares and Trash undo in Files.
- Control playback from Quick Settings, try notification sounds and switch workspaces with reduced motion on or off.

**Installer limits** — Use an empty virtual drive. Protected mode needs a dedicated blank disk and never resizes an existing partition. Turning protection off erases the entire selected disk. The experimental encrypted root option is hidden by default. Boot recovery, hardware compatibility, rollback and dual boot still need validation. Keep important files and real disks out of the VM.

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

Boot the verified ISO with UEFI enabled. Preview installations track the preview channel.
