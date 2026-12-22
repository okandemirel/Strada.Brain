# Runs a command with one of its output streams on a pipe that is already full, and starts
# reading that pipe only when the command has left or some seconds have passed:
#   perl full-pipe.pl <seconds> <1 or 2> <blocking or nonblocking> <command>...
# It passes on what the command wrote to that pipe and leaves as the command left. A command
# that leaves without waiting for room is seen to have left, however long it took to start, as
# long as that was within the seconds.
use strict;
use warnings;
use Fcntl;
use POSIX qw(WNOHANG);

my ($seconds, $fd, $mode) = splice(@ARGV, 0, 3);
pipe(my $reader, my $writer) or die "pipe: $!";
my $flags = fcntl($writer, F_GETFL, 0) or die "fcntl: $!";
fcntl($writer, F_SETFL, $flags | O_NONBLOCK) or die "fcntl: $!";
my $filled = 0;
for my $size (4096, 512, 64, 1) {
    while (defined(my $n = syswrite($writer, "." x $size))) { $filled += $n; }
}
if ($mode eq "blocking") { fcntl($writer, F_SETFL, $flags + 0) or die "fcntl: $!"; }
my $stream = $fd == 2 ? \*STDERR : \*STDOUT;
my $child = fork() // die "fork: $!";
if (!$child) {
    close $reader;
    open($stream, ">&", $writer) or die "dup: $!";
    close $writer;
    exec @ARGV or die "exec: $!";
}
close $writer;
my $status;
for (1 .. $seconds * 20) {
    if (waitpid($child, WNOHANG) == $child) { $status = $?; last; }
    select(undef, undef, undef, 0.05);
}
my $all = "";
while (1) {
    my $n = sysread($reader, $all, 65536, length $all) // die "read: $!";
    last if !$n;
}
if (!defined $status) { waitpid($child, 0); $status = $?; }
syswrite($stream, substr($all, $filled)) if length($all) > $filled;
kill($status & 127, $$) if $status & 127;
exit($status >> 8);
