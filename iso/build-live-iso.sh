#!/usr/bin/env bash
# Assemble the Ferrite live installer ISO (UEFI with or without Secure Boot,
# and on x86_64 also legacy BIOS) from two container images:
#   LIVE     the live installer image (Containerfile.live): becomes the squashfs root
#   PAYLOAD  the Ferrite image to install: stored on the disc as an OCI layout
# Runs in a privileged Fedora container with the host's container storage mounted
# (see `just live-iso`).
#
# Disc layout:
#   EFI/BOOT/{BOOT<arch>.EFI (shim), grub<arch>.efi (GRUB cd build), grub.cfg}
#   boot/grub2/               the menu, its theme, and GRUB's modules for a BIOS
#   images/eltorito.img       GRUB for a BIOS (x86_64)
#   images/efiboot.img        FAT image with the same EFI files (El Torito)
#   images/{vmlinuz,initramfs.img}
#   LiveOS/squashfs.img       root filesystem, booted by dracut dmsquash-live
#   payload/                  OCI layout of PAYLOAD (/run/initramfs/live/payload)
set -euo pipefail
LIVE=$1 PAYLOAD=$2 OUT=$3
LABEL=FERRITE-LIVE

case "$(uname -m)" in
    aarch64) efi=aa64; EFI_ARCH=AA64; console=ttyAMA0 ;;
    x86_64)  efi=x64;  EFI_ARCH=X64;  console=ttyS0 ;;
    *) echo "unsupported arch" >&2; exit 1 ;;
esac

dnf -y -q install --setopt=install_weak_deps=False \
    podman skopeo grub2-tools-minimal grub2-tools squashfs-tools xorriso dosfstools mtools libselinux-utils findutils gawk >/dev/null

# /work: a host directory, so the big tree isn't written into the container layer
work=$(mktemp -d /work/ferrite-iso.XXXX)
trap 'rm -rf "$work"' EXIT
root=$work/root iso=$work/iso
mkdir -p "$root" "$iso"/{EFI/BOOT,images,LiveOS}

echo "== root filesystem from $LIVE"
ctr=$(podman create "$LIVE" /bin/true)
podman export "$ctr" | tar -C "$root" -xpf - --numeric-owner
podman rm -f "$ctr" >/dev/null
# bootc images carry their own ostree repo (hard links into /usr); a live system
# boots the tree directly and doesn't need it.
rm -rf "$root/sysroot/ostree"
# Exported layers carry no SELinux labels. Look each path up in the image's own
# file_contexts (userspace only: the build host's policy may not know newer
# types) and have mksquashfs store the labels as xattrs.
echo "== SELinux labels"
fc="$root/etc/selinux/targeted/contexts/files/file_contexts"
labels=$work/labels.pseudo
(
    cd "$root"
    for t in f:file d:dir l:lnk c:chr b:blk s:sock p:fifo; do
        find . -type "${t%%:*}" -printf '/%P\0' |
            xargs -0 -r matchpathcon -f "$fc" -m "${t#*:}"
    done
) | awk -F'\t' 'NF == 2 && $2 != "<<none>>" {
        p = $1; sub(/^\/+/, "", p); if (p == "") p = "/";
        gsub(/\\/, "\\\\", p); gsub(/"/, "\\\"", p);
        printf "\"%s\" x security.selinux=%s\n", p, $2 }' > "$labels"
echo "   $(wc -l < "$labels") labels"

kver=$(ls "$root/usr/lib/modules")
cp "$root/usr/lib/modules/$kver/vmlinuz" "$iso/images/vmlinuz"
cp "$root/usr/lib/modules/$kver/initramfs.img" "$iso/images/initramfs.img"

echo "== EFI boot files"
shim=$(ls "$root"/usr/lib/efi/shim/*/EFI/fedora/shim$efi.efi)
mm=$(ls "$root"/usr/lib/efi/shim/*/EFI/fedora/mm$efi.efi)
gcd=$(ls "$root"/usr/lib/efi/grub2/*/EFI/fedora/gcd$efi.efi)
cp "$shim" "$iso/EFI/BOOT/BOOT$EFI_ARCH.EFI"
cp "$mm"   "$iso/EFI/BOOT/mm$efi.efi"
cp "$gcd"  "$iso/EFI/BOOT/grub$efi.efi"
args="root=live:CDLABEL=$LABEL rd.live.image rd.live.overlay.overlayfs=1"
grub=$iso/boot/grub2
mkdir -p "$grub/themes"
cp -r "$root/usr/share/ferrite/grub" "$grub/themes/ferrite"
cat > "$grub/grub.cfg" <<GRUB
set default=0
set timeout=8
insmod all_video
set gfxpayload=keep
search --no-floppy --set=root -l '$LABEL'

# With Secure Boot GRUB only takes the font it has built in. Without any font
# the menu stays plain text.
set theme_dir=(\$root)/boot/grub2/themes/ferrite
set ferrite_font=
if loadfont \$theme_dir/inter-18.pf2; then
    loadfont \$theme_dir/inter-14.pf2
    set ferrite_font=1
elif loadfont (memdisk)/fonts/unicode.pf2; then
    set ferrite_font=1
elif loadfont unicode; then
    set ferrite_font=1
fi
if [ "\$ferrite_font" = 1 ]; then
    insmod gfxterm
    insmod gfxmenu
    insmod png
    set gfxmode=auto
    if terminal_output gfxterm; then
        set theme=\$theme_dir/theme.txt
        export theme
    fi
fi

menuentry 'Install Ferrite' {
    # Serial console left out: with one, plymouth shows text instead of the splash.
    linux /images/vmlinuz $args rhgb quiet plymouth.ignore-serial-consoles
    initrd /images/initramfs.img
}
menuentry 'Install Ferrite (show boot messages)' {
    linux /images/vmlinuz $args console=$console console=tty0
    initrd /images/initramfs.img
}
menuentry 'Text console' {
    linux /images/vmlinuz $args console=$console console=tty0 systemd.unit=multi-user.target
    initrd /images/initramfs.img
}
GRUB
# Same menu whichever way the computer starts.
cp "$grub/grub.cfg" "$iso/EFI/BOOT/grub.cfg"
mkdir -p "$iso/EFI/fedora" && cp "$grub/grub.cfg" "$iso/EFI/fedora/grub.cfg"

efiboot=$iso/images/efiboot.img
mkfs.vfat -C -n EFIBOOT "$efiboot" 16384 >/dev/null
mmd -i "$efiboot" ::/EFI ::/EFI/BOOT ::/EFI/fedora
mcopy -i "$efiboot" "$iso/EFI/BOOT/"* ::/EFI/BOOT/
mcopy -i "$efiboot" "$iso/EFI/BOOT/grub.cfg" ::/EFI/fedora/

echo "== payload $PAYLOAD"
skopeo copy -q --dest-compress --dest-compress-format gzip \
    "containers-storage:$PAYLOAD" "oci:$iso/payload:ferrite"

echo "== squashfs"
mksquashfs "$root" "$iso/LiveOS/squashfs.img" -comp zstd -Xcompression-level 15 \
    -xattrs -xattrs-exclude "^security.selinux$" -pf "$labels" -noappend -quiet -no-progress

bios=()
if [ "$efi" = x64 ]; then
    echo "== BIOS boot files"
    mods=$root/usr/lib/grub/i386-pc
    cp -r "$mods" "$grub/i386-pc"
    rm -f "$grub"/i386-pc/*.{img,image,module,exec}
    grub2-mkimage -O i386-pc-eltorito -d "$mods" -o "$iso/images/eltorito.img" \
        -p /boot/grub2 iso9660 biosdisk
    # The first sector starts GRUB from a USB stick, the El Torito one from a DVD.
    bios=(--grub2-mbr "$mods/boot_hybrid.img" -partition_offset 16
        -b images/eltorito.img -no-emul-boot -boot-load-size 4
        -boot-info-table --grub2-boot-info -eltorito-alt-boot)
fi

echo "== ISO"
xorriso -as mkisofs -quiet -o "$OUT.tmp" -V "$LABEL" -R -J -joliet-long \
    "${bios[@]}" \
    -e --interval:appended_partition_2:all:: -no-emul-boot \
    -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B "$efiboot" -appended_part_as_gpt \
    "$iso"
mv "$OUT.tmp" "$OUT"
ls -la "$OUT"
