# A VM test: the agent module starts the agent, which then listens on its address.
{ pkgs, module }:
pkgs.testers.runNixOSTest {
  name = "aegis-agent";
  # The module adds the flake overlay, so the nodes build their own package set.
  node.pkgsReadOnly = false;
  nodes.machine = { pkgs, ... }: {
    imports = [ module ];
    services.aegis-agent = {
      enable = true;
      settings = {
        listen = "127.0.0.1:7480";
        host = "machine";
        controller = "http://127.0.0.1:7481";
      };
    };
    # The agent needs a clone to start in: an empty repository with an `origin` remote is enough.
    systemd.services.aegis-test-checkout = {
      wantedBy = [ "aegis-agent.service" ];
      before = [ "aegis-agent.service" ];
      path = [ pkgs.git ];
      serviceConfig.Type = "oneshot";
      script = ''
        mkdir -p /var/lib/aegis/repo
        git -C /var/lib/aegis/repo init --quiet --initial-branch main
        git -C /var/lib/aegis/repo remote add origin https://example.invalid/infra.git
        chown -R aegis:aegis /var/lib/aegis
      '';
    };
  };
  testScript = ''
    machine.wait_for_unit("aegis-agent.service")
    machine.wait_for_open_port(7480)
    machine.succeed("systemctl show -p User aegis-agent | grep -x User=aegis")
  '';
}
