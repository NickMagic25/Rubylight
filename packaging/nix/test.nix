# Start the service on NixOS: with a desktop, and before anybody signs in.
module:
{ lib, ... }:
{
  name = "rubylight";

  nodes.desktop =
    { pkgs, ... }:
    {
      imports = [ module ];
      virtualisation.memorySize = 3072;
      users.users.player = {
        isNormalUser = true;
        uid = 1000;
      };
      services.xserver.enable = true;
      services.xserver.windowManager.icewm.enable = true;
      services.displayManager = {
        defaultSession = "none+icewm";
        autoLogin = {
          enable = true;
          user = "player";
        };
      };
      services.xserver.displayManager.lightdm.enable = true;
      environment.systemPackages = [
        pkgs.curl
        pkgs.patchelf
      ];
      services.rubylight = {
        enable = true;
        openFirewall = true;
        virtualDisplays = true;
      };
    };

  nodes.headless =
    { pkgs, ... }:
    {
      imports = [ module ];
      virtualisation.memorySize = 2048;
      users.users.player = {
        isNormalUser = true;
        uid = 1000;
      };
      users.users.other = {
        isNormalUser = true;
        uid = 1001;
      };
      environment.systemPackages = [ pkgs.curl ];
      services.rubylight = {
        enable = true;
        beforeSignIn = [ "player" ];
      };
    };

  testScript = ''
    import json

    console = "curl -skf https://localhost:47990/"

    start_all()

    with subtest("the host starts with the desktop and answers"):
        desktop.wait_until_succeeds("systemctl --user -M player@ is-active rubylight.service", timeout=120)
        desktop.wait_until_succeeds(f"{console} | grep -q '<html'", timeout=60)
        desktop.succeed("rubylight --version")

    with subtest("the virtual display module is loaded, for the group and the seat only"):
        desktop.succeed("grep -q ^rubylight_vdisplay /proc/modules")
        desktop.succeed("stat -c '%G %a' /dev/rubylight-vdisplay | grep -x 'rubylight 660'")

    with subtest("the seat's user may create controllers, without the group"):
        # Nobody is in it, so the devices stay as the system has them.
        desktop.succeed("stat -c %G /dev/uinput /dev/uhid | sort -u | grep -x root")
        desktop.succeed("getent group rubylight-input | grep -x 'rubylight-input:x:[0-9]*:'")
        desktop.succeed("runuser -u player -- test -w /dev/uinput -a -w /dev/uhid")

    with subtest("a PC nobody signed in at runs the host of the chosen user only"):
        headless.wait_until_succeeds("systemctl --user -M player@ is-active rubylight.service", timeout=120)
        headless.wait_until_succeeds(f"{console} | grep -q '<html'", timeout=60)
        headless.succeed("runuser -u player -- test -w /dev/uinput -a -w /dev/uhid")
        headless.succeed("stat -c '%G %a' /dev/uinput /dev/uhid | sort -u | grep -x 'rubylight-input 660'")
        headless.fail("runuser -u other -- test -w /dev/uinput")
        # Steam and Gamescope are found the way the user's own terminal finds them.
        headless.succeed("tr '\\0' '\\n' < /proc/$(pgrep -xo butterpollo)/environ | grep ^PATH= | grep -q /run/current-system/sw/bin")
        headless.succeed("loginctl show-user player -p Linger --value | grep -x yes")
        headless.fail("loginctl show-user other")
        headless.fail("loginctl list-sessions --no-legend | grep seat0")

    def console_api(machine, path, *options):
        machine.succeed("runuser -u player -- rubylight --creds tester nixos-vm-test-1")
        return f"curl -sk -u tester:nixos-vm-test-1 {' '.join(options)} https://localhost:47990/api/{path}"

    with subtest("the console says what games before sign-in still need"):
        ready = json.loads(headless.succeed(console_api(headless, "before-sign-in", "-f")))
        assert (ready["linger"], ready["controllers"]) == (True, "ready"), ready
        off = json.loads(desktop.succeed(console_api(desktop, "before-sign-in", "-f")))
        assert (off["linger"], off["controllers"]) == (False, "group"), off
        # The system's configuration decides, for these users and any other: no switch, no commands.
        assert (ready["enabled"], off["enabled"]) == (None, None), (ready, off)
        assert json.loads(desktop.succeed(console_api(desktop, "autostart", "-f")))["enabled"] is None

    with subtest("a request to turn it off changes and stops nothing"):
        off = "-X POST -H 'Content-Type: application/json' -d '{\"enabled\":false}'"
        headless.succeed(console_api(headless, "before-sign-in", off) + " | grep 'system configuration decides'")
        headless.succeed("systemctl --user -M player@ is-active rubylight-boot.target")

    with subtest("the host logs a clean start"):
        for machine in [desktop, headless]:
            lines = machine.succeed("find /home/player/.config/rubylight -name '*.log*' -exec cat {} +")
            print(lines)
            assert "Rust host started" in lines
            assert "cannot open shared object" not in lines

    with subtest("the libraries a stream loads are found"):
        host = "$(dirname $(readlink -f $(command -v rubylight)))/butterpollo"
        for library in ["libopus.so.0", "libei.so.1", "libgbm.so.1", "libEGL.so.1", "libxkbcommon.so.0", "libSDL3.so.0", "libvulkan.so.1"]:
            desktop.succeed(f"for folder in $(patchelf --print-rpath {host} | tr : ' '); do ls $folder/{library} && exit; done 2>/dev/null; exit 1")
        # NVIDIA's libraries belong to the driver of the running system.
        for program in [host, "$(dirname $(readlink -f $(command -v rubylight)))/rubylight-encode-worker"]:
            desktop.succeed(f"patchelf --print-rpath {program} | tr : '\\n' | grep -x /run/opengl-driver/lib")
  '';
}
