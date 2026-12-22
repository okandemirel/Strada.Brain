# Runs a command whose standard output is a pipe that is full and does not block, and starts
# reading it only after some seconds: `perl full-pipe.pl <seconds> <command>...`. It passes on
# what the command wrote to that pipe and leaves as the command left.
use strict;
use warnings;
use Fcntl;

my $seconds = shift;
pipe(my $reader, my $writer) or die "pipe: $!";
my $flags = fcntl($writer, F_GETFL, 0) or die "fcntl: $!";
fcntl($writer, F_SETFL, $flags | O_NONBLOCK) or die "fcntl: $!";
my $filled = 0;
for my $size (4096, 512, 64, 1) {
    while (defined(my $n = syswrite($writer, "." x $size))) { $filled += $n; }
}
my $child = fork() // die "fork: $!";
if (!$child) {
    close $reader;
    open(STDOUT, ">&", $writer) or die "dup: $!";
    close $writer;
    exec @ARGV or die "exec: $!";
}
close $writer;
sleep $seconds;
my $all = "";
while (1) {
    my $n = sysread($reader, $all, 65536, length $all) // die "read: $!";
    last if !$n;
}
waitpid($child, 0);
my $status = $?;
syswrite(STDOUT, substr($all, $filled)) if length($all) > $filled;
kill($status & 127, $$) if $status & 127;
exit($status >> 8);
