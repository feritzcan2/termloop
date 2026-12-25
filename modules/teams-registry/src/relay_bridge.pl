use strict;
# Carries connections of a container's own network over this program's standard
# input and output. It knows nothing of what they say and reaches nothing.
# A frame: kind, connection, length, content. Kinds: 1 opened (which port),
# 2 content, 3 over, 4 taken (how much), 5 gone.
my ($window, $most) = (262144, 256);
$SIG{PIPE} = 'IGNORE';
binmode STDIN;
binmode STDOUT;
my (@doors, %open, $last, $in);
$in = '';
for (@ARGV) {
    my ($address, $port) = /^(\d+\.\d+\.\d+\.\d+):(\d+)$/ or die "address\n";
    socket(my $door, 2, 1, 0) or die "socket: $!\n";
    setsockopt($door, 1, 2, pack 'l', 1);
    bind($door, pack('S n C4 x8', 2, $port, split /\./, $address)) or die "bind: $!\n";
    listen($door, 128) or die "listen: $!\n";
    push @doors, $door;
}
sub say_frame {
    my ($kind, $id, $content) = @_;
    my $frame = pack('C N N', $kind, $id, length $content) . $content;
    while (length $frame) {
        my $sent = syswrite STDOUT, $frame;
        defined $sent or exit 0;
        substr($frame, 0, $sent, '');
    }
}
sub gone { my ($id) = @_; close $open{$id}{socket}; delete $open{$id}; say_frame(5, $id, '') }
say_frame(1, 0, '');
while (1) {
    my ($read, $write) = ('', '');
    vec($read, fileno(STDIN), 1) = 1;
    if (keys %open < $most) { vec($read, fileno($_), 1) = 1 for @doors }
    for my $one (values %open) {
        vec($read, fileno($one->{socket}), 1) = 1 if !$one->{heard} && $one->{up} < $window;
        vec($write, fileno($one->{socket}), 1) = 1 if length $one->{out};
    }
    select($read, $write, undef, undef) > 0 or next;
    if (vec $read, fileno(STDIN), 1) {
        sysread(STDIN, $in, 262144, length $in) or exit 0;
        while (length $in >= 9) {
            my ($kind, $id, $length) = unpack 'C N N', $in;
            last if length $in < 9 + $length;
            my $content = substr $in, 9, $length;
            substr($in, 0, 9 + $length, '');
            my $one = $open{$id} or next;
            if ($kind == 2) { $one->{out} .= $content }
            elsif ($kind == 3) { $one->{over} = 1 }
            elsif ($kind == 4) { $one->{up} -= unpack 'N', $content }
        }
    }
    for my $id (keys %open) {
        my $one = $open{$id};
        my $socket = $one->{socket};
        if (length $one->{out}) {
            my $sent = syswrite $socket, $one->{out}, 65536;
            if ($sent) { substr($one->{out}, 0, $sent, ''); say_frame(4, $id, pack 'N', $sent) }
            elsif (!$!{EAGAIN} && !$!{EINTR}) { gone($id); next }
        }
        if ($one->{over} && !length $one->{out}) { close $socket; delete $open{$id}; next }
        next if $one->{heard} || !vec $read, fileno($socket), 1;
        my $got = sysread $socket, my $content, 65536;
        if ($got) { $one->{up} += $got; say_frame(2, $id, $content) }
        elsif (defined $got) { $one->{heard} = 1; say_frame(3, $id, '') }
        elsif (!$!{EAGAIN} && !$!{EINTR}) { gone($id) }
    }
    for my $at (0 .. $#doors) {
        next unless vec $read, fileno($doors[$at]), 1;
        accept(my $socket, $doors[$at]) or next;
        fcntl($socket, 4, 2048);
        setsockopt($socket, 6, 1, pack 'l', 1);
        $open{++$last} = { socket => $socket, out => '', up => 0 };
        say_frame(1, $last, pack 'C', $at);
    }
}
