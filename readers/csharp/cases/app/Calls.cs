using System.Collections;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Shapes;

namespace Cases;

class Square(int side) : Shape
{
    public override int Area() => side * side;
    public override int Twice() => base.Twice();
}

class Base
{
    public Base() { }
    public Base(int x) => Kept = x;
    public int Kept { get; set; }
    public virtual int Go() => 1;
}

class Kid(int y) : Base(y)
{
    public override int Go() => base.Go() + 1;
}

class Quiet : Base;

class Said : Base
{
    public Said() { }
}

struct Money
{
    public static Money operator +(Money a, Money b) => a;
    public static Money operator ++(Money a) => a;
    public static Money operator -(Money a) => a;
    public static implicit operator int(Money m) => 1;
    public readonly void Deconstruct(out int a, out int b) => a = b = 0;
}

class Bag : IEnumerable<int>, IDisposable
{
    public void Add(int i) { }
    public IEnumerator<int> GetEnumerator() { yield return Calls.One(); }
    IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    public void Dispose() { }
    public int this[int i] { get => i; set { } }
}

class Runner : ISized
{
    public int Size { get; set; }
    public void Grow() { }
    public event Action? Done;
    public event Action Kept { add => Grow(); remove { } }
    public void Fire() => Done?.Invoke();
    public void Hold(Action a) { Kept += a; Kept -= a; }
}

class Waiter
{
    public TaskAwaiter GetAwaiter() => Task.CompletedTask.GetAwaiter();
}

class Box<T>(T held)
{
    public T Held() => held;
    public static Box<T> Of(T one) => new(one);
}

record Pair(int Left, int Right)
{
    public int Sum() => Left + Right + Calls.One();
}

[AttributeUsage(AttributeTargets.All)]
sealed class MarkAttribute : Attribute
{
    public MarkAttribute(int i) { }
}

class Calls
{
    readonly int _field = One().Half();
    static readonly int Shared = One();

    public static int One() => 1;
    public int Number => One() + _field + Shared;
    static void Hear() { }

    [DllImport("elsewhere", EntryPoint = "far_away")]
    static extern int Far(int x);

    static int Leaves() => Far(1);

    [Mark(1)]
    void Operators()
    {
        var m = new Money() + new Money();
        int i = m;
        m++;
        m = -m;
        var (p, q) = m;
        if (m is (1, 2)) i = p + q;
        Console.WriteLine(i);
    }

    static void Loops()
    {
        using var bag = new Bag { 1, 2 };
        foreach (var x in bag) Console.WriteLine(x);
        bag[1] += 2;
        using (new Bag()) One();
    }

    static int Open(ISized sized, Shape shape, Base some)
    {
        sized.Grow();
        some.Go();
        return sized.Size + shape.Twice() + new Kid(1).Go() + new Square(2).Area() + new Quiet().Kept + new Said().Kept;
    }

    static async Task<int> Later()
    {
        await new Waiter();
        await Task.Run(async () => { await new Waiter(); One(); });
        return One();
    }

    static void Values()
    {
        var run = new Runner();
        run.Done += Hear;
        run.Size = 4;
        run.Hold(static () => Hear());
        Func<int, int> half = More.Half;
        half(2);
        More.Grown(run);
        int Inner(int z) => z.Half();
        Inner(2);
        unsafe
        {
            delegate*<void> pointer = &Hear;
            pointer();
        }
        Console.WriteLine(nameof(Hear));
        Box<int>.Of(3).Held();
        new Pair(1, 2).Sum();
        var label = new Label("a", new Frame(3).Width);
        Console.WriteLine(label.Name.Length + label.Width);
    }

    static void Unknown(dynamic what) => what.Whatever();
}
