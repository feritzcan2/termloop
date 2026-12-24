//! What a run that may use the internet is refused: everything that is not a
//! public address. The run itself has no route anywhere; its proxy has, and
//! the kernel refuses these there. So it is the address really connected to
//! that counts, whatever a name resolved to, however a number was written,
//! and wherever a redirect points.

use super::RunContainerRequest;
use super::arguments::labels;
use super::proxy::proxy_name;

/// IPv4 ranges that are not public, from IANA's special-purpose registry:
/// private and carrier networks, loopback, link-local with the metadata
/// services of clouds, multicast, and what is reserved.
pub(super) const NOT_PUBLIC_IPV4: [&str; 15] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
];

/// Public addresses that belong to a cloud's own metadata or platform.
pub(super) const CLOUD_ADDRESSES: [&str; 1] = ["168.63.129.16/32"];

/// The same for IPv6, for the proxy to refuse by itself. The kernel refuses
/// all of IPv6 there. An IPv4 address written as one of IPv6 counts as IPv4.
pub(super) const NOT_PUBLIC_IPV6: [&str; 14] = [
    "::/128",
    "::1/128",
    "64:ff9b::/96",
    "64:ff9b:1::/48",
    "100::/64",
    "2001::/23",
    "2001:db8::/32",
    "2002::/16",
    "3fff::/20",
    "5f00::/16",
    "fc00::/7",
    "fe80::/10",
    "fec0::/10",
    "ff00::/8",
];

/// Closes the ranges it is given to everything that sends from the proxy's
/// network, all of IPv6, and the network the proxy leaves by, on which the
/// server and other containers are. The run's own network stays open, and so
/// does the port of a name server that is asked from here. It speaks to the
/// kernel itself, as the image has no program for it, and says `closed` only
/// when every rule was taken.
const CLOSE: &str = r#"use strict;
my @denied = @ARGV;
@denied or die "no range\n";
socket(my $kernel, 16, 3, 0) or die "netlink: $!\n";
my $asked = 0;
sub part { my $length = 4 + length $_[1]; pack("SSa*", $length, @_) . "\0" x (-$length % 4) }
sub ask {
    my ($type, $body) = @_;
    defined send($kernel, pack("LSSLL", 16 + length $body, $type, 0x605, ++$asked, 0) . $body, 0) or die "netlink: $!\n";
    defined recv($kernel, my $answer, 8192, 0) or die "netlink: $!\n";
    -unpack("l", substr $answer, 16, 4);
}
sub must { my $error = ask(@_); if ($error) { $! = $error; die "a rule was refused: $!\n" } }
sub known { my $error = ask(@_); if ($error && $error != 17) { $! = $error; die "a range was refused: $!\n" } }
sub route { my ($family, $kind, $address, $bits) = @_;
    (24, pack("C8L", $family, $bits, 0, 0, 101, 4, 0, $kind, 0) . ($bits ? part(1, $address) : "")) }
sub rule { my ($family, $order, $table, $protocol, $more, $bits) = @_;
    (32, pack("C8L", $family, $bits || 0, 0, 0, $table, 0, 0, 1, 0) . part(3, "lo\0") . part(6, pack "L", $order) . part(22, pack "C", $protocol) . ($more || "")) }
open my $routes, "<", "/proc/net/route" or die "routes: $!\n";
my @routes = map { [split] } grep { !/^Iface/ } <$routes>;
my ($way_out) = map { $_->[0] } grep { $_->[1] eq "00000000" } @routes or die "no way out\n";
my $own = 0;
for (@routes) {
    next if $_->[1] eq "00000000";
    my $kind = $_->[0] eq $way_out ? 7 : 9;
    known(route(2, $kind, pack("L", hex $_->[1]), unpack "%32b*", pack "L", hex $_->[7]));
    $own++ if $kind == 9;
}
$own or die "no network of the run\n";
for (@denied) {
    my ($address, $bits) = m{^(\d+\.\d+\.\d+\.\d+)/(\d+)$} or die "no range\n";
    known(route(2, 7, pack("C4", split /\./, $address), $bits));
}
open my $names, "<", "/etc/resolv.conf" or die "names: $!\n";
my %servers = map { $_ => 1 } map { /^nameserver\s+(\S+)/ ? $1 : /ExtServers: \[(.*)\]/ ? grep({ !/host/ } split ' ', $1) : () } <$names>;
for my $server (grep { /^\d+\.\d+\.\d+\.\d+$/ && !/^127\./ } keys %servers) {
    my $address = part(1, pack "C4", split /\./, $server);
    must(rule(2, 10, 254, $_, $address . part(24, pack "SS", 53, 53), 32)) for 6, 17;
}
must(rule(2, 20, 101, $_)) for 6, 17;
my $error = ask(route(10, 7, "", 0));
if ($error) { $! = $error; ($error == 97 || $error == 95) or die "IPv6 was not closed: $!\n" }
else { must(rule(10, 20, 101, $_)) for 6, 17 }
print "closed\n";
"#;
pub(super) const CLOSED: &[u8] = b"closed";

pub(super) fn guard_name(name: &str) -> String {
    format!("{name}-guard")
}

/// Every range the kernel is told to refuse, the server's own addresses
/// included: one of them may be public. `None` when those are not known.
pub(super) fn refused_ranges() -> Option<Vec<String>> {
    let own = termloop_platform::host_ipv4_addresses()?;
    Some(
        NOT_PUBLIC_IPV4
            .iter()
            .chain(&CLOUD_ADDRESSES)
            .map(|range| (*range).to_owned())
            .chain(own.iter().map(|address| format!("{address}/32")))
            .collect(),
    )
}

/// The short container that closes them, in the network of the run's proxy
/// and with nothing else. Only it has the right to change that network; the
/// proxy and the run do not.
pub(super) fn guard_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    image: &str,
    ranges: &[String],
) -> Vec<String> {
    let mut arguments = ["run", "--rm", "--pull=never", "--name", &guard_name(name)]
        .map(str::to_owned)
        .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(
        [
            "--network",
            &format!("container:{}", proxy_name(name)),
            "--user",
            "0:0",
            "--cap-drop=ALL",
            "--cap-add=NET_ADMIN",
            "--security-opt=no-new-privileges",
            "--pids-limit",
            "16",
            "--memory",
            "64m",
            "--memory-swap",
            "64m",
            "--read-only",
            "--no-healthcheck",
            "--entrypoint",
            "perl",
            "--",
            image,
            "-e",
            CLOSE,
            "--",
        ]
        .map(str::to_owned),
    );
    arguments.extend(ranges.iter().cloned());
    arguments
}
