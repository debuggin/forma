package server

type Library struct{}

func (l *Library) Symbol(name string) uintptr { return 0 }

func open(l *Library, part string) {
	l.Symbol("till_open_drawer")
	l.Symbol("till_" + part)
}
