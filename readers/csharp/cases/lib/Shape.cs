namespace Shapes;

public abstract class Shape
{
    public abstract int Area();
    public virtual int Twice() => Area() * 2;
}

public interface ISized
{
    int Size { get; }
    void Grow();
}

public static class More
{
    public static int Half(this int whole) => whole / 2;
    public static T Grown<T>(T thing) where T : ISized { thing.Grow(); return thing; }
}

public interface INamed
{
    string Name { get; }
}

public record Label(string Name, int Width) : INamed;

public class Frame(int width)
{
    public int Width => width;
}
