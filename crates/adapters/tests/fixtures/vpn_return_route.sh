# Runs inside a privileged alpine container (the test starts it). It builds the namespace of a
# kernel-mode `via` exit node behind gluetun out of three network namespaces and checks that a
# tailnet client reaches an address behind the VPN through it.
#
#   client --(tsc <-> tailscale0)-- gw --(tun0 <-> vpn0)-- vpn
#
# `gw` is the shared namespace: gluetun's policy routing (unmarked traffic uses table 51820, whose
# default route is `tun0`, ahead of tailscale's table 52), and the forwarding and masquerade rules
# `tailscaled` sets in nftables mode (a `DROP` forward policy that `ts-forward` accepts through).
# With RETURN_RULE=1 the recipe of docs/exposure.md is applied: replies to the tailnet use table 52.
# RETURN_RULE=2 applies it twice, as a rerun of the companion service does in a namespace that
# already holds the rules; it must not fail.
set -eu
apk add -q iproute2 nftables >/dev/null 2>&1
ip netns add gw
ip netns add client
ip netns add vpn
ip link add tsc netns client type veth peer name tailscale0 netns gw
ip link add tun0 netns gw type veth peer name vpn0 netns vpn
inside() { ns=$1; shift; nsenter --net=/var/run/netns/"$ns" "$@"; }
inside client sh -c 'ip link set lo up; ip addr add 100.64.0.2/32 dev tsc; ip link set tsc up
  ip route add 100.64.0.1 dev tsc; ip route add default via 100.64.0.1 dev tsc onlink'
inside vpn sh -c 'ip link set lo up; ip addr add 10.2.0.1/24 dev vpn0; ip link set vpn0 up
  ip addr add 203.0.113.9/32 dev lo'
inside gw sh -c '
  ip link set lo up
  ip addr add 100.64.0.1/32 dev tailscale0; ip link set tailscale0 up
  ip addr add 10.2.0.2/24 dev tun0; ip link set tun0 up
  sysctl -qw net.ipv4.ip_forward=1 net.ipv4.conf.all.rp_filter=0
  ip route add default dev tun0 table 51820
  ip rule add not fwmark 0xca6c lookup 51820 pref 101
  ip route add 100.64.0.2 dev tailscale0 table 52
  ip rule add lookup 52 pref 5270
  nft -f - <<RULES
table ip filter {
  chain FORWARD { type filter hook forward priority filter; policy drop; jump ts-forward; }
  chain ts-forward {
    iifname "tailscale0*" meta mark set meta mark & 0xff04ffff | 0x00040000
    meta mark & 0x00ff0000 == 0x00040000 accept
    oifname "tailscale0*" ip saddr 100.64.0.0/10 drop
    oifname "tailscale0*" accept
  }
}
table ip nat {
  chain POSTROUTING { type nat hook postrouting priority srcnat; policy accept; jump ts-postrouting; }
  chain ts-postrouting { meta mark & 0x00ff0000 == 0x00040000 masquerade; }
}
RULES
'
recipe() {
  inside gw sh -c '
    ip rule del to 100.64.0.0/10 lookup 52 pref 90 2>/dev/null
    ip rule add to 100.64.0.0/10 lookup 52 pref 90 || exit 1
    ip -6 rule del to fd7a:115c:a1e0::/48 lookup 52 pref 90 2>/dev/null
    ip -6 rule add to fd7a:115c:a1e0::/48 lookup 52 pref 90 || exit 1'
}
if [ "${RETURN_RULE:-0}" -ge 1 ]; then recipe; fi
if [ "${RETURN_RULE:-0}" -ge 2 ]; then recipe; fi
if inside client ping -c1 -W2 203.0.113.9 >/dev/null 2>&1; then echo reachable; else echo unreachable; fi
