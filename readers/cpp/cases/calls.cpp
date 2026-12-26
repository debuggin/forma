struct R { int v; R(int a) noexcept; R(R&&) noexcept; ~R(); };
struct Holder { R r; int n; };
struct Taker { R r; Taker(int a) : r(a) {} Taker(R x, int) : r(static_cast<R&&>(x)) {} };
void take(R by_value);
void look(const R& by_reference);
R direct() { return R{1}; }
R through() { return direct(); }
R either(bool b) { return b ? R{1} : direct(); }
R comma() { return (direct(), R{2}); }
int named() { R kept = direct(); return kept.v; }
int dropped() { direct(); return 0; }
int member_of() { return direct().v; }
Holder in_list() { return Holder{R{1}, 2}; }
Holder in_list_and_used() { return Holder{R{1}, direct().v}; }
R* fresh() { return new R(direct()); }
void given() { take(R{1}); }
void looked() { look(R{1}); }
void bound() { const R& r = R{1}; look(r); }
R nrvo() { R r{1}; r.v = 2; return r; }
R not_nrvo(bool b) { R r{1}; R s{2}; if (b) return r; return s; }
auto held() { return [r = R{1}] { return r.v; }; }
R moved() { return R{direct()}; }
R cast() { return static_cast<R>(direct()); }
int compute();
int other(int);
void defaulted(int a = compute(), R r = direct());
void calls_defaulted() { defaulted(); }
struct Fields { int a = compute(); R r = direct(); Fields() {} explicit Fields(int) : a(1) {} };
struct Plain { int a = compute(); int b = 0; };
int aggregate() { Plain p{}; return p.a; }
struct V { virtual ~V(); };
struct W : V { ~W() override; };
void local_virtual() { V v; }
void deletes(V* v) { delete v; }
struct Seq { R* begin(); R* end(); };
int walks(Seq& s) { int n = 0; for (R& r : s) { n += r.v; } return n; }
struct Task { Task() noexcept; ~Task(); };
struct Many { Task tasks[3]{}; Many() {} };
struct Opt { Opt(R&& r); };
struct Res { Opt o; int code; };
Res converted() { return Res{R{1}, 2}; }
R& kept_for_good() { static R r{3}; return r; }
R& kept_by_thread() { thread_local R r{4}; return r; }
int closure_here() { auto f = [r = R{5}] { return r.v; }; return f(); }
struct Pair { R two[2]; };
R make(int);
int elided_braces() { Pair p{make(1), make(2)}; return p.two[0].v; }
struct Plain2 { int a; };
template <typename T> void destroy(T* t) { t->~T(); }
void destroys(Plain2* p, R* r) { destroy(p); destroy(r); }
struct Two {
    template <typename A> Two(int, A&& a);
};
struct Many2 { Two list[1]; };
int raw_braces() { Many2 m{{{1, R{2}}}}; return sizeof(m); }
struct Light { int* held = nullptr; constexpr Light() {} constexpr ~Light() { if (held) { compute(); } } };
int nothing_to_end() { const Light light{}; return light.held ? 1 : 0; }
