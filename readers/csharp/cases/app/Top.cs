using Cases;

int Doubled(int x) => Calls.One() + x;
var all = new Calls();
Func<int> late = () => Doubled(Calls.One());
return late() + all.Number;
