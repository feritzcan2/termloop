# Closes the ranges it is given to everything that sends from this network, and
# all of IPv6. It speaks to the kernel itself, as the image has no program for
# it, and says `closed` only when every rule was taken.
#
# The first argument says whose network it is. `proxy`: that of a run's proxy,
# whose way out is closed itself and the run's own network stays open.
# `direct`: that of the run.
use strict;
my ($whose, @denied) = @ARGV;
$whose =~ /^(?:proxy|direct)$/ or die "whose network\n";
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
$own or $whose eq "direct" or die "no network of the run\n";
for (@denied) {
    my ($address, $bits) = m{^(\d+\.\d+\.\d+\.\d+)/(\d+)$} or die "no range\n";
    known(route(2, 7, pack("C4", split /\./, $address), $bits));
}
# The port of a name server that is asked from here stays open.
open my $names, "<", "/etc/resolv.conf" or die "names: $!\n";
my %servers = map { $_ => 1 } map { /^nameserver\s+(\S+)/ ? $1 : /ExtServers: \[(.*)\]/ ? grep({ !/host/ } split ' ', $1) : () } <$names>;
for my $server (grep { /^\d+\.\d+\.\d+\.\d+$/ && !/^127\./ } keys %servers) {
    my $address = part(1, pack "C4", split /\./, $server);
    must(rule(2, 10, 254, $_, $address . part(24, pack "SS", 53, 53), 32)) for 6, 17;
}
# What a route refuses gets its error at once and does not wait.
must(rule(2, 20, 101, $_)) for 6, 17;
my $error = ask(route(10, 7, "", 0));
if ($error) { $! = $error; ($error == 97 || $error == 95) or die "IPv6 was not closed: $!\n" }
else { must(rule(10, 20, 101, $_)) for 6, 17 }
# A program of a run can name the interface its packets leave by, and the kernel
# then sends them although no route allows it. So what the routes refuse is
# dropped as well. A proxy never does that.
filter() if $whose eq "direct";
print "closed\n";

sub nest { part($_[0] | 0x8000, join "", @_[1 .. $#_]) }
sub number { pack "N", $_[0] }
sub message { my ($type, $flags, $family, $body) = @_;
    pack("LSSLLCCn", 20 + length $body, $type, $flags, ++$asked, 0, $family, 0, $family ? 0 : 10) . $body }
sub step { my ($name, @settings) = @_; nest(1, part(1, "$name\0"), nest(2, @settings)) }
sub fact { step("meta", part(1, number(1)), part(2, number($_[0]))) }
sub bytes { my ($header, $from, $length) = @_;
    step("payload", part(1, number(1)), part(2, number($header)), part(3, number($from)), part(4, number($length))) }
sub masked { step("bitwise", part(1, number(1)), part(2, number(1)), part(3, number(4)), nest(4, part(1, $_[0])), nest(5, part(1, number(0)))) }
sub is { step("cmp", part(1, number(1)), part(2, number(0)), nest(3, part(1, $_[0]))) }
sub verdict { step("immediate", part(1, number(0)), nest(2, nest(2, part(1, number($_[0]))))) }
sub filter {
    my ($accept, $drop) = (verdict(1), verdict(0));
    my $is_ipv4 = fact(15) . is(pack "C", 2);
    # What stays in this network leaves by its first interface.
    my @rules = fact(5) . is(pack "L", 1) . $accept;
    for my $server (grep { /^\d+\.\d+\.\d+\.\d+$/ && !/^127\./ } keys %servers) {
        push @rules, $is_ipv4 . fact(16) . is(pack "C", $_) . bytes(1, 16, 4) . is(pack "C4", split /\./, $server) . bytes(2, 2, 2) . is(pack "n", 53) . $accept for 6, 17;
    }
    my @ranges = map { m{^(.*)/(.*)$}; [pack("C4", split /\./, $1), $2] } @denied;
    push @ranges, map { [pack("L", hex $_->[1]), unpack "%32b*", pack "L", hex $_->[7]] } grep { $_->[1] ne "00000000" } @routes;
    for (@ranges) {
        my ($address, $bits) = @$_;
        my $mask = pack "B32", "1" x $bits . "0" x (32 - $bits);
        push @rules, $is_ipv4 . bytes(1, 16, 4) . masked($mask) . is($address & $mask) . $drop;
    }
    push @rules, fact(15) . is(pack "C", 10) . $drop;
    my ($table, $chain) = ("termloop\0", "out\0");
    my @parts = (
        message(0xa00, 0x605, 1, part(1, $table)),
        message(0xa03, 0x605, 1, part(1, $table) . part(3, $chain) . nest(4, part(1, number(3)), part(2, number(0))) . part(5, number(1)) . part(7, "filter\0")),
        map { message(0xa06, 0xc05, 1, part(1, $table) . part(2, $chain) . nest(4, $_)) } @rules,
    );
    socket(my $filter, 16, 3, 12) or die "netfilter: $!\n";
    defined send($filter, join("", message(16, 1, 0, ""), @parts, message(17, 1, 0, "")), 0) or die "netfilter: $!\n";
    # One answer each; the first refusal takes all of them back.
    my $left = @parts;
    local $SIG{ALRM} = sub { die "netfilter: no answer\n" };
    alarm 5;
    while ($left > 0) {
        defined recv($filter, my $answers, 65536, 0) or die "netfilter: $!\n";
        while (length $answers >= 20) {
            my ($length, $type) = unpack "LS", $answers;
            $type == 2 or die "netfilter: another answer\n";
            if (my $error = -unpack "l", substr $answers, 16, 4) { $! = $error; die "a filter was refused: $!\n" }
            $left--;
            substr($answers, 0, ($length + 3) & ~3) = "";
        }
    }
    alarm 0;
}
