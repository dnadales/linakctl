# A throwaway GNOME session for the panel extension.
#
# The host cannot restart its own shell on Wayland, and the shell imports extension.js
# once per process, so every change to the extension needs a new shell. This VM gives one
# that costs a guest reboot and not a logout of the real session.
# See gnome-shell-panel.md, "The development loop".
#
# It pins GNOME 49.4 through nixpkgs 25.11, because the
# extension metadata names one shell version and the shell refuses any other.
{ pkgs, ... }:

{
  system.stateVersion = "25.11";
  networking.hostName = "deskvm";

  # GNOME on Wayland, with no login prompt, because the guest holds nothing.
  services.xserver.enable = true;
  services.displayManager.gdm.enable = true;
  services.desktopManager.gnome.enable = true;
  services.displayManager.autoLogin = {
    enable = true;
    user = "desk";
  };
  services.gnome.gnome-initial-setup.enable = false;

  users.users.desk = {
    isNormalUser = true;
    password = "desk";
    extraGroups = [ "wheel" ];
  };

  environment.systemPackages = [ pkgs.gnome-console ];

  # The extension directory of the working tree, and not a store copy, so an edit on the
  # host reaches the guest with no rebuild. $LINAKCTL_EXTENSION names it, and the run
  # script expands the variable.
  virtualisation = {
    memorySize = 4096;
    cores = 4;
    diskSize = 4096;
    resolution = {
      x = 1280;
      y = 800;
    };
    qemu.options = [ "-vga virtio" ];

    sharedDirectories.extension = {
      source = "$LINAKCTL_EXTENSION";
      target = "/mnt/extension";
    };

    # ssh on the loopback address only, so `systemctl restart display-manager` over ssh
    # reloads the extension without a click inside the guest.
    forwardPorts = [{
      from = "host";
      host = {
        address = "127.0.0.1";
        port = 2222;
      };
      guest.port = 22;
    }];
  };

  # Every directory in the chain names the owner. systemd-tmpfiles refuses to walk a path
  # whose parent belongs to root and whose child belongs to the user, and it then leaves
  # the symlink out with "Detected unsafe path transition".
  systemd.tmpfiles.rules = [
    "d /home/desk/.local 0755 desk users -"
    "d /home/desk/.local/share 0755 desk users -"
    "d /home/desk/.local/share/gnome-shell 0755 desk users -"
    "d /home/desk/.local/share/gnome-shell/extensions 0755 desk users -"
    "L+ /home/desk/.local/share/gnome-shell/extensions/linakctl@dnadales - desk users - /mnt/extension"
  ];

  programs.dconf.profiles.user.databases = [{
    settings."org/gnome/shell".enabled-extensions = [ "linakctl@dnadales" ];
  }];

  # The click log, on screen from the first second of the session.
  environment.etc."xdg/autostart/linakctl-log.desktop".text = ''
    [Desktop Entry]
    Type=Application
    Name=linakctl log
    Exec=kgx -- journalctl --user -f -o cat --grep=linakctl
  '';

  # The guest holds nothing, and a reload of the extension restarts the display manager,
  # which needs root. So sudo asks for no password.
  security.sudo.wheelNeedsPassword = false;

  services.openssh = {
    enable = true;
    settings = {
      PasswordAuthentication = true;
      PermitRootLogin = "no";
    };
  };
}
