using Xunit;

namespace Invented.Sample;

public class BellTests
{
    [Fact]
    public void Passes() => Assert.Equal(4, 2 + 2);

    [Fact]
    public void Fails() => Assert.Equal("ring", "rang");

    [Fact(Skip = "invented")]
    public void Skipped() { }
}
