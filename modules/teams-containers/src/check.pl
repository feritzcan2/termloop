# Tries, with no more rights than a run has, whether its network is closed to
# what is not public. Ends well only when everything was refused by this
# kernel: an answer from the other side means that a packet left.
use strict;
$SIG{ALRM} = sub { die "no refusal in time\n" };
alarm 5;
open my $routes, "<", "/proc/net/route" or die "routes: $!\n";
my ($way_out) = grep { $_->[1] eq "00000000" } map { [split] } <$routes>;
$way_out or die "no way out\n";
my $gateway = pack "L", hex $way_out->[2];
sub refused {
    my ($what, $done) = @_;
    # Not permitted, no access, network or host unreachable.
    !$done && grep({ $! == $_ } 1, 13, 101, 113) or die "$what was not refused: " . ($done ? "sent" : $!) . "\n";
}
for my $address ($gateway, map { pack "C4", split /\./ } "10.255.255.254", "169.254.169.254") {
    my $what = join ".", unpack "C4", $address;
    my $to = pack "S n a4 x8", 2, 9, $address;
    socket(my $stream, 2, 1, 0) or die "socket: $!\n";
    refused($what, connect $stream, $to);
    # The same past the routes, by naming the interface.
    socket(my $packets, 2, 2, 0) or die "socket: $!\n";
    if (setsockopt $packets, 1, 25, "$way_out->[0]\0") { refused("$what by its interface", defined send $packets, "", 0, $to) }
}
