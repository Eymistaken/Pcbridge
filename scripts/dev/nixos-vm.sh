#!/usr/bin/env bash
# A NixOS test VM for the NixOS work, with KDE Plasma 6 (default) or GNOME.
#
#   scripts/dev/nixos-vm.sh create     build the disk image from the host's <nixpkgs> (needs Nix and KVM)
#   scripts/dev/nixos-vm.sh start      boot headless (VNC on 127.0.0.1:5908, SSH on 127.0.0.1:2230)
#   scripts/dev/nixos-vm.sh fresh      a throwaway disk over the built image (start it with PCBRIDGE_VM_DISK)
#   scripts/dev/nixos-vm.sh put FILE.. copy files to the test user's home
#   scripts/dev/nixos-vm.sh sync       copy this checkout (tracked + untracked, not ignored) to ~/pcbridge
#   scripts/dev/nixos-vm.sh ssh [cmd]  a shell (or one command) as the test user
#   scripts/dev/nixos-vm.sh session CMD run CMD inside the graphical session's environment
#   scripts/dev/nixos-vm.sh screenshot write the VM's screen to <dir>/screen.png
#   scripts/dev/nixos-vm.sh stop       power off
#
# PCBRIDGE_VM_DESKTOP=gnome selects the GNOME image (its own disks, SSH on
# 2231, VNC on :9). PCBRIDGE_VM_NIXPKGS builds `create` from another nixpkgs
# than the host's (channel:nixos-26.11), which also becomes the VM's channel. The image is what the NixOS graphical installer
# writes for that desktop (configuration.nix in /etc/nixos, the nixos
# channel, PipeWire, NetworkManager), plus only what a test needs: SSH with
# this key, automatic login, sudo without a password and no screen lock.
# Nothing of pcbridge is in it: the curl install, the configuration.nix
# snippet and `nixos-rebuild switch` are what the tests run.
#
# Why a VM: pcbridge sends real keys and clicks. Inside the VM they go to the
# VM's own kernel, never to the desktop running the tests. Nothing is
# installed on the host; everything lives in $PCBRIDGE_DEV_DIR.
#
# Needs: nix-build with the kvm system feature, qemu-system-x86_64,
# qemu-img, ssh and /dev/kvm access (the kvm group). No sudo on the host.
set -euo pipefail

DESKTOP="${PCBRIDGE_VM_DESKTOP:-plasma}"
case "$DESKTOP" in
    plasma) DEFAULT_SSH=2230 DEFAULT_VNC=8 ;;
    gnome) DEFAULT_SSH=2231 DEFAULT_VNC=9 ;;
    *) echo "nixos-vm: PCBRIDGE_VM_DESKTOP is plasma or gnome, not $DESKTOP" >&2; exit 2 ;;
esac
DIR="${PCBRIDGE_DEV_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/pcbridge-dev}"
WORK="$DIR/nixos-$DESKTOP"
BASE="$WORK/base.qcow2"
# A throwaway overlay from `fresh` keeps the built image unchanged.
DISK="${PCBRIDGE_VM_DISK:-$WORK/disk.qcow2}"
KEY="$DIR/id_ed25519"
PIDFILE="$WORK/qemu.pid"
QMP="$WORK/qmp.sock"
SSH_PORT="${PCBRIDGE_VM_SSH_PORT:-$DEFAULT_SSH}"
VNC_DISPLAY="${PCBRIDGE_VM_VNC_DISPLAY:-$DEFAULT_VNC}"
VM_USER=tester

die() { printf 'nixos-vm: %s\n' "$*" >&2; exit 1; }

running() { [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; }

vm_ssh() {
    ssh -i "$KEY" -p "$SSH_PORT" \
        -o StrictHostKeyChecking=no -o UserKnownHostsFile="$WORK/known_hosts" \
        -o LogLevel=ERROR -o ConnectTimeout=5 \
        "$VM_USER@127.0.0.1" "$@"
}

qmp() {
    # One QMP command; qmp_capabilities must come first on every connection.
    python3 - "$QMP" "$1" <<'PY'
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
f = s.makefile("rw")
f.readline()
for cmd in ({"execute": "qmp_capabilities"}, json.loads(sys.argv[2])):
    f.write(json.dumps(cmd) + "\n"); f.flush()
    while True:
        reply = json.loads(f.readline())
        if "return" in reply or "error" in reply:
            break
if "error" in reply:
    sys.exit(reply["error"].get("desc", "qmp error"))
PY
}

desktop_config() {
    if [ "$DESKTOP" = plasma ]; then
        cat <<'EOF'
  # What the graphical installer writes for Plasma 6.
  services.xserver.enable = true;
  services.displayManager.sddm.enable = true;
  services.displayManager.sddm.wayland.enable = true;
  services.desktopManager.plasma6.enable = true;
  services.displayManager.defaultSession = "plasma";
  # Test only: no lock or blanking; the test user has no password to unlock with.
  environment.etc."xdg/kscreenlockerrc".text = ''
    [Daemon]
    Autolock=false
    LockOnResume=false
  '';
  environment.etc."xdg/powerdevilrc".text = ''
    [AC][Display]
    DimDisplayWhenIdle=false
    TurnOffDisplayWhenIdle=false
    [AC][SuspendAndShutdown]
    AutoSuspendAction=0
  '';
EOF
    else
        cat <<'EOF'
  # What the graphical installer writes for GNOME.
  services.xserver.enable = true;
  services.displayManager.gdm.enable = true;
  services.desktopManager.gnome.enable = true;
  # Automatic login on GDM needs tty1 free (the NixOS manual's workaround).
  systemd.services."getty@tty1".enable = false;
  systemd.services."autovt@tty1".enable = false;
  # Test only: no lock or blanking; the test user has no password to unlock with.
  programs.dconf.profiles.user.databases = [{
    settings."org/gnome/desktop/screensaver".lock-enabled = false;
    settings."org/gnome/desktop/session".idle-delay = lib.gvariant.mkUint32 0;
    settings."org/gnome/settings-daemon/plugins/power".sleep-inactive-ac-type = "nothing";
  }];
EOF
    fi
}

write_config() {  # FILE: /etc/nixos/configuration.nix of the image
    cat >"$1" <<EOF
# The test VM's configuration (scripts/dev/nixos-vm.sh). Edit it and run
# \`sudo nixos-rebuild switch\` as on any NixOS machine.
{ config, lib, pkgs, ... }:
{
  imports = [ <nixpkgs/nixos/modules/profiles/qemu-guest.nix> ];

  # The disk image's layout (hardware-configuration.nix on an installed machine).
  fileSystems."/" = { device = "/dev/disk/by-label/nixos"; fsType = "ext4"; autoResize = true; };
  boot.growPartition = true;
  boot.loader.grub.device = "/dev/vda";
  boot.initrd.availableKernelModules = [ "virtio_pci" "virtio_blk" "virtio_net" "ahci" "sr_mod" ];

  networking.hostName = "pcbridge-nixos";
  networking.networkmanager.enable = true;
  time.timeZone = "UTC";
  i18n.defaultLocale = "en_US.UTF-8";
  services.xserver.xkb = { layout = "us"; variant = ""; };

$(desktop_config)

  services.printing.enable = true;
  services.pulseaudio.enable = false;
  security.rtkit.enable = true;
  services.pipewire = { enable = true; alsa.enable = true; alsa.support32Bit = true; pulse.enable = true; };

  users.users.$VM_USER = {
    isNormalUser = true;
    description = "pcbridge tester";
    extraGroups = [ "networkmanager" "wheel" ];
    openssh.authorizedKeys.keys = [ "$(cat "$KEY.pub")" ];
  };
  services.displayManager.autoLogin = { enable = true; user = "$VM_USER"; };

  # Test only: SSH in, and sudo without a password for nixos-rebuild.
  services.openssh.enable = true;
  security.sudo.wheelNeedsPassword = false;

  programs.firefox.enable = true;
  system.stateVersion = "26.05";
}
EOF
}

cmd_create() {
    command -v nix-build >/dev/null || die "nix-build is missing"
    running && die "stop the VM first"
    mkdir -p "$WORK"
    [ -f "$KEY" ] || ssh-keygen -q -t ed25519 -N '' -C pcbridge-dev -f "$KEY"
    write_config "$WORK/configuration.nix"
    cat >"$WORK/image.nix" <<'EOF'
# The disk image: <nixpkgs>'s make-disk-image with the configuration above
# copied to /etc/nixos and <nixpkgs> installed as the nixos channel.
let
  nixpkgs = <nixpkgs>;
  pkgs = import nixpkgs { };
  nixos = import (nixpkgs + "/nixos") { configuration = ./configuration.nix; };
in
import (nixpkgs + "/nixos/lib/make-disk-image.nix") {
  inherit pkgs;
  inherit (pkgs) lib;
  inherit (nixos) config;
  diskSize = "auto";
  additionalSpace = "2G";
  format = "qcow2";
  partitionTableType = "legacy";
  configFile = ./configuration.nix;
  copyChannel = true;
}
EOF
    nix-build ${PCBRIDGE_VM_NIXPKGS:+-I "nixpkgs=$PCBRIDGE_VM_NIXPKGS"} "$WORK/image.nix" -o "$WORK/image"
    rm -f "$BASE" "$WORK/disk.qcow2" "$WORK/known_hosts"
    install -m 0644 "$WORK/image/nixos.qcow2" "$BASE"
    # Room for the pcbridge closure and a rebuild; the root partition grows at boot.
    qemu-img resize -q "$BASE" 40G
    chmod a-w "$BASE"
    qemu-img create -q -f qcow2 -b "$BASE" -F qcow2 "$WORK/disk.qcow2"
    echo "created $WORK/disk.qcow2 (NixOS with $DESKTOP)"
}

cmd_start() {
    [ -f "$DISK" ] || die "no disk; run: $0 create"
    running && { echo "already running"; return; }
    qemu-system-x86_64 \
        -name "pcbridge-nixos-$DESKTOP" -enable-kvm -cpu host -smp 4 -m 8G \
        -drive file="$DISK",if=virtio,discard=unmap \
        -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:"$SSH_PORT"-:22 \
        -device virtio-gpu-pci,max_outputs=2 \
        -device qemu-xhci -device usb-tablet \
        -vnc 127.0.0.1:"$VNC_DISPLAY" \
        -qmp unix:"$QMP",server=on,wait=off \
        -pidfile "$PIDFILE" -daemonize -display none
    for _ in $(seq 1 90); do
        vm_ssh true 2>/dev/null && { echo "up (ssh port $SSH_PORT)"; return; }
        sleep 2
    done
    die "no SSH after 180 s"
}

cmd_fresh() {
    running && die "stop the VM first"
    [ -f "$BASE" ] || die "no image; run: $0 create"
    rm -f "$WORK/known_hosts"
    qemu-img create -q -f qcow2 -b "$BASE" -F qcow2 "$WORK/test.qcow2"
    echo "fresh $WORK/test.qcow2; start it with: PCBRIDGE_VM_DISK=$WORK/test.qcow2 $0 start"
}

cmd_put() {
    [ "$#" -gt 0 ] || die "put FILE..."
    scp -i "$KEY" -P "$SSH_PORT" -o StrictHostKeyChecking=no \
        -o UserKnownHostsFile="$WORK/known_hosts" -o LogLevel=ERROR \
        "$@" "$VM_USER@127.0.0.1:"
}

cmd_sync() {
    local root
    root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
    (cd "$root" && git ls-files -z -co --exclude-standard | tar --null -T - -czf -) \
        | vm_ssh 'rm -rf ~/pcbridge.new && mkdir ~/pcbridge.new && tar -xzf - -C ~/pcbridge.new \
                  && rm -rf ~/pcbridge.src && { [ ! -d ~/pcbridge ] || mv ~/pcbridge ~/pcbridge.src; } \
                  && mv ~/pcbridge.new ~/pcbridge && { [ ! -d ~/pcbridge.src/.venv ] || mv ~/pcbridge.src/.venv ~/pcbridge/; } \
                  && { [ ! -d ~/pcbridge.src/rust/target ] || mv ~/pcbridge.src/rust/target ~/pcbridge/rust/; } \
                  && { [ ! -d ~/pcbridge.src/pcbridge/_native ] || mv ~/pcbridge.src/pcbridge/_native ~/pcbridge/pcbridge/; } \
                  && rm -rf ~/pcbridge.src'
    echo "synced to ~/pcbridge"
}

# The environment of the logged-in session, for commands started over SSH:
# the session bus, the Wayland socket, the desktop name.
SESSION_ENV='export XDG_RUNTIME_DIR=/run/user/$(id -u) DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u)/bus; eval "$(systemctl --user show-environment | grep -E "^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP|XDG_SESSION_TYPE|XDG_SESSION_DESKTOP|DISPLAY|QT_QPA_PLATFORM|XDG_DATA_DIRS|PATH)=" | sed "s/^/export /")"'

cmd_screenshot() {
    running || die "not running"
    local out="${1:-$WORK/screen.png}"
    qmp "{\"execute\": \"screendump\", \"arguments\": {\"filename\": \"$out\", \"format\": \"png\"}}"
    echo "$out"
}

cmd_stop() {
    running || { echo "not running"; return; }
    vm_ssh 'sudo systemctl poweroff' 2>/dev/null || qmp '{"execute": "system_powerdown"}'
    for _ in $(seq 1 30); do running || { echo "stopped"; return; }; sleep 2; done
    qmp '{"execute": "quit"}' || true
}

case "${1:-}" in
    create) cmd_create ;;
    start) cmd_start ;;
    fresh) cmd_fresh ;;
    put) shift; cmd_put "$@" ;;
    sync) cmd_sync ;;
    ssh) shift; vm_ssh "$@" ;;
    session) shift; vm_ssh "$SESSION_ENV; $*" ;;
    screenshot) shift; cmd_screenshot "$@" ;;
    stop) cmd_stop ;;
    *) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
