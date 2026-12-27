// Package cases has a call of each kind.
package cases

import (
	"cases/deep"
	"fmt"
	"io"
	"iter"
	"sort"
)

type runner interface{ run() int }

type fast struct{ speed int }

func (f *fast) run() int { return f.speed }

type slow struct{}

func (slow) run() int { return one() }

type holder struct {
	fast
	next *holder
}

type list []int

func (l list) Len() int           { return len(l) }
func (l list) Less(i, j int) bool { return less(l[i], l[j]) }
func (l list) Swap(i, j int)      { l[i], l[j] = l[j], l[i] }

func less(a, b int) bool { return a < b }
func one() int           { return 1 }
func two() int           { return one() + one() }

func through(r runner) int { return r.run() }

func values() int {
	f := one
	if f() > 0 {
		f = two
	}
	bound := (&fast{1}).run
	unbound := (*fast).run
	return f() + bound() + unbound(&fast{2})
}

func literals() int {
	add := func(n int) int { return n + two() }
	return add(1) + func() int { return one() }()
}

func later() {
	defer closed()
	defer func() { closed() }()
	go worker(1)
	go func() { worker(2) }()
}

func closed()      {}
func worker(n int) { _ = n }

func embedded(h *holder) int { return h.run() + h.next.fast.run() }

type number interface{ ~int | ~int64 }

func largest[T number](all ...T) T {
	var top T
	for _, one := range all {
		top = higher(top, one)
	}
	return top
}

func higher[T number](a, b T) T {
	if a > b {
		return a
	}
	return b
}

type box[T any] struct{ held T }

func (b *box[T]) get() T  { return b.held }
func (b *box[T]) put(v T) { b.held = v }

func generics() int {
	b := &box[int]{}
	b.put(largest(1, 2))
	return b.get()
}

func each() iter.Seq[int] {
	return func(yield func(int) bool) { yield(one()) }
}

func ranged() (sum int) {
	for n := range each() {
		sum += n + two()
	}
	return sum
}

func others(w io.Writer) {
	sort.Sort(list{2, 1})
	fmt.Fprintln(w, deep.Far(), through(slow{}), through(&fast{}))
}

var started = two()

func init() { closed() }
