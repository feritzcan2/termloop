# Free space of the engine's own disk in kB. The image has no `df`.
use strict;
use warnings;
use POSIX ();

# statfs(2), whose answer is the same on both.
my %call = (x86_64 => 137, aarch64 => 43);
my $number = $call{(POSIX::uname())[4]} or exit 1;
my ($folder, $answer) = ("/", "\0" x 256);
syscall($number, $folder, $answer) == 0 or exit 1;
my (undef, $block_size, undef, undef, $available) = unpack "q5", $answer;
print int($available * $block_size / 1024), "\n";
