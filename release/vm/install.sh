#!/usr/bin/env bash
set -euo pipefail
# Disposable QEMU disks only. No device argument and no host block passthrough.
[[ "$(systemd-detect-virt)" == kvm && "$(< /sys/block/vda/serial)" == KANSOQA ]]
[[ -d /run/archiso/airootfs && -d /sys/firmware/efi ]]
sgdisk -n 1:0:+2G -t 1:ef00 -n 2:0:0 /dev/vda
partprobe /dev/vda
udevadm settle
mkfs.fat -F32 /dev/vda1
root=/dev/vda2
extra=""
if [[ "$1" == luks2 ]]; then
    head -c 64 /dev/urandom >/run/test-key
    cryptsetup luksFormat --type luks2 --batch-mode --key-file /run/test-key "$root"
    cryptsetup open --key-file /run/test-key "$root" testroot
    extra="rd.luks.name=$(cryptsetup luksUUID "$root")=testroot rd.luks.key=/test-key"
    root=/dev/mapper/testroot
fi
mkfs.btrfs "$root"
mount "$root" /mnt
for sub in @ @home @log @pkg @.snapshots; do btrfs subvolume create "/mnt/$sub"; done
umount /mnt
mount -o subvol=@ "$root" /mnt
for entry in home:home log:var/log pkg:var/cache/pacman/pkg .snapshots:.snapshots; do
    mount --mkdir -o "subvol=@${entry%:*}" "$root" "/mnt/${entry#*:}"
done
mount --mkdir /dev/vda1 /mnt/boot
cp -a /run/archiso/airootfs/. /mnt/
genfstab -U /mnt >/mnt/etc/fstab
jobs=/usr/local/lib/kanso-calamares
arch-chroot /mnt "$jobs/pre-cleanup.sh"
if [[ "$1" == luks2 ]]; then
    install -m600 /run/test-key /mnt/test-key
    sed -i 's/^FILES=.*/FILES=(\/test-key)/;s/block filesystems/block sd-encrypt filesystems/' /mnt/etc/mkinitcpio.conf
fi
mkdir -p /mnt/etc/kernel
echo "root=UUID=$(blkid -s UUID -o value "$root") rootflags=subvol=@ rw $extra" >/mnt/etc/kernel/cmdline
arch-chroot /mnt userdel kanso
arch-chroot /mnt useradd -m -G wheel -s /bin/bash tester
echo tester:kansovm | arch-chroot /mnt chpasswd
arch-chroot /mnt "$jobs/greetd-target.sh"
arch-chroot /mnt "$jobs/gpu-detect.sh"
bootctl --root=/mnt --no-variables install
for job in boot-entries cleanup-live snapper-init; do arch-chroot /mnt "$jobs/$job.sh"; done
systemctl --root=/mnt enable greetd NetworkManager systemd-timesyncd
grep -q kanso-wayfire-greeter /mnt/etc/greetd/config.toml
install -m644 /media/kanso-qa/payload/login.py /mnt/usr/local/lib/test-login.py
sed -i 's|^command = .*|command = "/usr/bin/python3 /usr/local/lib/test-login.py"|' /mnt/etc/greetd/config.toml
umount -R /mnt
