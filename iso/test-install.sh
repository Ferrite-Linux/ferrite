#!/usr/bin/env bash
# Start the finished x86_64 ISO in a virtual machine, install, and start what
# was installed. Used by CI; needs KVM, qemu, OVMF and socat:
#   iso/test-install.sh ISO MODE OUTDIR
# MODE:
#   bios         legacy BIOS, whole disk, encrypted
#   bios-beside  legacy BIOS, beside another system on an old partition table
#   uefi         UEFI, whole disk, not encrypted, the published image downloaded
#   secureboot   UEFI with Secure Boot and Microsoft's keys, beside Windows, encrypted
#
# Nothing on the ISO is made for this: systemd reads an extra unit from the
# virtual machine's SMBIOS strings.
set -euo pipefail
ISO=$1 MODE=$2 OUT=$3
mkdir -p "$OUT"
disk=$(mktemp -d)/disk.qcow2
qemu-img create -q -f qcow2 "$disk" 64G

firmware=()
case $MODE in
    uefi)       code=OVMF_CODE_4M.fd vars=OVMF_VARS_4M.fd ;;
    secureboot) code=OVMF_CODE_4M.secboot.fd vars=OVMF_VARS_4M.ms.fd ;;
    *)          code= ;;
esac
if [ -n "$code" ]; then
    cp "/usr/share/OVMF/$vars" "$OUT/vars.fd"
    firmware=(-global driver=cfi.pflash01,property=secure,value=on
        -drive "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/$code"
        -drive "if=pflash,format=raw,file=$OUT/vars.fd")
fi

# unit SCRIPT: a service that runs it, talks to the serial port and turns off
unit() {
    local script
    script=$(base64 -w0)
    base64 -w0 <<UNIT
[Unit]
Description=Ferrite install test
After=multi-user.target NetworkManager.service
[Service]
Type=oneshot
# A session like the installer's own.
User=root
PAMName=login
TTYPath=/dev/ttyS0
StandardInput=null
StandardOutput=tty
StandardError=tty
ExecStart=/usr/bin/bash -c 'echo $script | base64 -d > /run/test.sh; bash /run/test.sh; echo "TEST-EXIT \$\$?"; sync; systemctl poweroff --force'
UNIT
}

# machine NAME SECONDS UNIT [qemu arguments]: run until it turns itself off
machine() {
    local name=$1 limit=$2 service=$3 start pid shot=0
    shift 3
    rm -f "$OUT/mon"
    printf 'io.systemd.credential.binary:systemd.extra-unit.ferrite-test.service=%s' "$service" > "$OUT/smbios-$name"
    printf 'io.systemd.credential:systemd.unit-dropin.graphical.target=[Unit]\nWants=ferrite-test.service\n' > "$OUT/smbios-want"
    printf 'io.systemd.credential:cryptsetup.passphrase=hunter22' > "$OUT/smbios-pass"
    qemu-system-x86_64 -machine q35,smm=on,accel=kvm -cpu host -m 6144 -smp 4 \
        "${firmware[@]}" -drive "file=$disk,if=none,id=d,format=qcow2" \
        -device virtio-blk-pci,drive=d,bootindex=1 \
        -smbios "type=11,path=$OUT/smbios-$name" -smbios "type=11,path=$OUT/smbios-want" \
        -smbios "type=11,path=$OUT/smbios-pass" \
        -nic user,model=virtio-net-pci -vga std -display none \
        -serial "file:$OUT/$name.log" -monitor "unix:$OUT/mon,server,nowait" "$@" &
    pid=$! start=$SECONDS
    while kill -0 $pid 2>/dev/null; do
        if ((SECONDS - start > limit)); then
            echo "== $name: no end after $limit s"
            kill $pid
            break
        fi
        # Pictures of the menu and of what comes after it.
        if ((shot < 14)); then
            shot=$((shot + 1))
            echo "screendump $OUT/$name-$(printf %02d $shot).png -f png" |
                socat - "unix-connect:$OUT/mon" >/dev/null 2>&1 || true
        fi
        sleep $((shot < 10 ? 2 : 10))
    done
    wait $pid || true
    tail -n 60 "$OUT/$name.log"
    grep -q 'TEST-EXIT 0' "$OUT/$name.log"
}

case $MODE in
    bios)        layout=            options="--encrypt hunter22" ;;
    uefi)        layout=            options="--online" ;;
    bios-beside) layout=dos         options="--alongside" ;;
    secureboot)  layout=gpt         options="--alongside --encrypt hunter22" ;;
esac

echo "== $MODE: install"
machine install 1500 "$(unit <<SCRIPT
set -e
D=/dev/vda
layout='$layout'
mkdir -p /run/t
if [ "\$layout" = dos ]; then
    printf 'label: dos\nstart=2048, type=83, bootable\n' | sfdisk -q \$D
    udevadm settle; mkfs.ext4 -qF \${D}1; mount \${D}1 /run/t
    mkdir -p /run/t/etc /run/t/boot/grub
    echo 'PRETTY_NAME="Old Linux"' > /run/t/etc/os-release
    echo "menuentry old { true }" > /run/t/boot/grub/grub.cfg
    dd if=/dev/urandom of=/run/t/big bs=1M count=300 status=none
    (cd /run/t; sha256sum big) > /run/sum; cp /run/sum /run/t/sum
    umount /run/t
elif [ "\$layout" = gpt ]; then
    printf 'label: gpt\nsize=100M, type=U\ntype=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\n' | sfdisk -q \$D
    udevadm settle; mkfs.fat -F32 \${D}1 >/dev/null; mkfs.ntfs -q -Q -L Windows \${D}2
    mount \${D}1 /run/t; mkdir -p /run/t/EFI/Microsoft/Boot
    echo x > /run/t/EFI/Microsoft/Boot/bootmgfw.efi; umount /run/t
    mount -t ntfs3 \${D}2 /run/t
    dd if=/dev/urandom of=/run/t/big bs=1M count=300 status=none
    (cd /run/t; sha256sum big > sum); umount /run/t
fi
ferrite-installer --headless-install \$D $options > /run/install.log 2>&1 || { cat /run/install.log; exit 1; }
cat /run/install.log
key=\$(sed -n "s/^recovery key: //p" /run/install.log)
if [ -n "\$key" ]; then
    luks=\$(lsblk -nrpo NAME,FSTYPE \$D | sed -n "s/ crypto_LUKS//p")
    printf %s "\$key" | cryptsetup open --test-passphrase --key-file - \$luks && echo "recovery key opens \$luks"
fi
sfdisk -l \$D
if [ "\$layout" = gpt ]; then mount -t ntfs3 -o ro \${D}2 /run/t; (cd /run/t; sha256sum -c sum); umount /run/t; fi
if [ "\$layout" = dos ]; then mount -o ro \${D}1 /run/t; (cd /run/t; sha256sum -c sum); umount /run/t; fi
SCRIPT
)" -drive "file=$ISO,if=none,id=u,format=raw,readonly=on" -device qemu-xhci \
    -device usb-storage,drive=u,bootindex=0

echo "== $MODE: first start"
machine start 600 "$(unit <<SCRIPT
set -e
cat /proc/cmdline
findmnt /; findmnt /boot; findmnt /boot/efi || true
id ferrite
for i in \$(seq 60); do systemctl is-active -q greetd && break; sleep 2; done
systemctl is-active greetd
systemctl --failed --no-legend
bootupctl status
cat /boot/grub2/ferrite-others.cfg 2>/dev/null || true
if [ $MODE = secureboot ]; then
    test "\$(od -An -tu1 -j4 -N1 /sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c | tr -d ' ')" = 1
    cat /sys/kernel/security/lockdown
fi
case $MODE in
    bios*) test ! -d /sys/firmware/efi ;;
    *)     test -d /sys/firmware/efi; efibootmgr; mountpoint /boot/efi ;;
esac
case "$options" in *--encrypt*) test -e /dev/mapper/ferrite ;; esac
sleep 8
SCRIPT
)"
echo "== $MODE works"
