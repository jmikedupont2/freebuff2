#!/bin/sh
# boot-init.sh — PID 1 inside the freebuff2 distribution initramfs.
# The initramfs root IS the bootstrap rootfs (static busybox/bash, TinyCC seed,
# GNU make, /src sources, /develop tooling), so this script only brings up
# pseudo-filesystems and spawns interactive shells on VGA and serial consoles.
export PATH=/bootstrap/bin:/usr/bin:/bin
export HOME=/root
export TERM=linux
umask 022
export SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
export NIX_SSL_CERT_FILE="$SSL_CERT_FILE"
export CURL_CA_BUNDLE="$SSL_CERT_FILE"
export REQUESTS_CA_BUNDLE="$SSL_CERT_FILE"
export GIT_SSL_CAINFO="$SSL_CERT_FILE"

mount -t devtmpfs devtmpfs /dev 2>/dev/null || true
mount -t proc proc /proc 2>/dev/null || true
mount -t sysfs sysfs /sys 2>/dev/null || true
mount -t devpts devpts /dev/pts 2>/dev/null || true
mount -t tmpfs tmpfs /tmp 2>/dev/null || true
chmod 1777 /tmp 2>/dev/null || true
mkdir -p /dev/pts /dev/shm /run /run/cdrom /run/tools /usr/bin /etc/ssl/certs \
         /root /build /bootstrap/out /out /nix/var/nix/db \
         /nix/var/nix/profiles /nix/var/nix/gcroots 2>/dev/null || true
chmod 1777 /out 2>/dev/null || true

[ -e /dev/null ] || mknod /dev/null c 1 3 2>/dev/null || true
[ -e /dev/console ] || mknod /dev/console c 5 1 2>/dev/null || true
[ -e /dev/tty ] || mknod /dev/tty c 5 0 2>/dev/null || true
[ -e /dev/tty1 ] || mknod /dev/tty1 c 4 1 2>/dev/null || true
[ -e /dev/ttyS0 ] || mknod /dev/ttyS0 c 4 64 2>/dev/null || true

# Load NIC, CD-ROM, loop, and squashfs drivers (kmod is in /usr/bin from the
# initramfs) before mounting the live tools layer from the ISO.
for mod in virtio_pci virtio_net vmxnet3 e1000 e1000e igb r8169 tun vhost_net \
           af_packet ata_piix ahci sr_mod isofs loop squashfs; do
  modprobe "$mod" 2>/dev/null || true
done
sleep 1 2>/dev/null || true

# Mount the ISO and attach its live tools.squashfs at /run/tools. Tool store
# paths are linked into /nix/store so dynamic Nix binaries and shebangs resolve.
cdrom_mounted=0
for d in /dev/sr0 /dev/sr1 /dev/hdc /dev/cdrom; do
  [ -b "$d" ] || continue
  if mount -t iso9660 -o ro "$d" /run/cdrom 2>/dev/null; then
    cdrom_mounted=1
    break
  fi
done
if [ "$cdrom_mounted" = 1 ] && [ -f /run/cdrom/tools.squashfs ]; then
  if ! mount -t squashfs -o ro,loop /run/cdrom/tools.squashfs /run/tools 2>/dev/null; then
    losetup /dev/loop0 /run/cdrom/tools.squashfs 2>/dev/null \
      && mount -t squashfs -o ro /dev/loop0 /run/tools 2>/dev/null || true
  fi
fi
if [ -d /run/tools/nix/store ]; then
  for d in /run/tools/nix/store/*; do
    [ -e "$d" ] || continue
    n=${d##*/}
    [ -e "/nix/store/$n" ] || ln -s "$d" "/nix/store/$n"
  done
fi
if [ -d /run/tools/usr ]; then
  for d in bin lib share; do
    [ -d "/run/tools/usr/$d" ] || continue
    mkdir -p "/usr/$d"
    for f in "/run/tools/usr/$d"/*; do
      [ -e "$f" ] || continue
      ln -sfn "$f" "/usr/$d/${f##*/}"
    done
  done
fi

# Bring up networking and DHCP on the first non-loopback interface.
ip link set lo up 2>/dev/null || true
for netdev in /sys/class/net/*; do
  [ -e "$netdev" ] || continue
  iface=${netdev##*/}
  [ "$iface" = lo ] && continue
  ip link set "$iface" up 2>/dev/null || true
  if command -v udhcpc >/dev/null 2>&1; then
    udhcpc -i "$iface" -s /bootstrap/udhcpc.script -f -q -n -t 5 -T 2 \
      >"/tmp/udhcpc-$iface.log" 2>&1 || true
  fi
done

banner='freebuff2 bootstrap distribution disk ready.
Run: /bootstrap/verify.sh    or    /bootstrap/bootstrap.sh all
Build in distro: /bootstrap/in-distro-build.sh /develop /out
Sources: /src    Development tree: /develop
Tools: /usr/bin (nix rustc cargo lld cc make git python3 curl jq age sops wrangler cloudflared tofu ssh postgres psql ...)
Native ELF plugins: /usr/lib/libzos_*.so    wasm plugins: /usr/share/freebuff2/wasm/*.wasm
Postgres plugin: /usr/lib/libzos_pgvector.so (manifest /usr/share/zos/plugins/zos-pgvector.manifest.json)'
printf '%s\n' "$banner" > /dev/console 2>/dev/null || true
for tty in /dev/tty1 /dev/ttyS0; do
  [ -c "$tty" ] && printf '\n%s\n' "$banner" > "$tty" 2>/dev/null || true
done

while true; do
  pids=""
  for tty in /dev/tty1 /dev/ttyS0; do
    if [ -c "$tty" ]; then
      (
        exec <"$tty" >"$tty" 2>&1
        exec /bin/sh -i
      ) &
      pids="$pids $!"
    fi
  done
  [ -n "$pids" ] && wait
  sleep 1
done
