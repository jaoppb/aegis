# A VM test: the agent module starts the agent, which then serves TLS on its address. The VM joins no
# tailnet, so a fake `tailscaled` gives the agent its name and a certificate made for the test.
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
    # The agent does not start without a certificate, which it asks `tailscaled` for. The socket unit
    # listens before any service starts, so the agent never finds it missing.
    systemd.sockets.fake-tailscaled = {
      wantedBy = [ "sockets.target" ];
      socketConfig = {
        ListenStream = "/var/run/tailscale/tailscaled.sock";
        SocketMode = "0666";
      };
    };
    systemd.services.fake-tailscaled = {
      path = [ pkgs.openssl ];
      serviceConfig.RuntimeDirectory = "fake-tailscale";
      preStart = ''
        cd /run/fake-tailscale
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
          -subj /CN=test-ca -keyout ca.key -out ca.pem
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
          -CA ca.pem -CAkey ca.key -subj /CN=machine.tail1.ts.net \
          -addext subjectAltName=DNS:machine.tail1.ts.net -addext basicConstraints=CA:FALSE \
          -keyout node.key -out node.pem
      '';
      script = ''
        exec ${pkgs.python3}/bin/python3 ${./test-fake-tailscaled.py} \
          /run/fake-tailscale/node.key /run/fake-tailscale/node.pem
      '';
    };
    # The agent needs a clone to start in: an empty repository with an `origin` remote is enough.
    systemd.services.aegis-test-checkout = {
      wantedBy = [ "aegis-agent.service" ];
      before = [ "aegis-agent.service" ];
      path = [ pkgs.git ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      # Run again, it leaves the clone alone: git refuses it to root once `aegis` owns it.
      script = ''
        if [ ! -e /var/lib/aegis/repo/.git ]; then
          mkdir -p /var/lib/aegis/repo
          git -C /var/lib/aegis/repo init --quiet --initial-branch main
          git -C /var/lib/aegis/repo remote add origin https://example.invalid/infra.git
          chown -R aegis:aegis /var/lib/aegis
        fi
      '';
    };
  };
  testScript = ''
    machine.wait_for_unit("aegis-agent.service")
    # The port opens before the certificate is fetched, so only a verified answer shows the agent
    # serves. The guard refuses the peer, which the fake `tailscaled` does not know.
    machine.wait_until_succeeds(
        "curl --silent --cacert /run/fake-tailscale/ca.pem"
        " --resolve machine.tail1.ts.net:7480:127.0.0.1"
        " --output /dev/null --write-out '%{http_code}'"
        " https://machine.tail1.ts.net:7480/v1/health | grep -x 403",
        timeout=120,
    )
    machine.succeed("systemctl show -p NRestarts aegis-agent | grep -x NRestarts=0")
    machine.succeed("systemctl show -p User aegis-agent | grep -x User=aegis")
    machine.succeed("systemctl restart aegis-test-checkout.service")
  '';
}
