// Tells from Go's own type checker who calls whom, for every package of a module, its tests included.
//
//	forma-go --root <tree> --built <tree that was built> --units <file with a go.mod in each line> --out <file>
//
// One module is one unit. The lines are told in readers/FORMAT.md.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"go/ast"
	"go/constant"
	"go/token"
	"go/types"
	"io/fs"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"unicode/utf8"

	"golang.org/x/tools/go/packages"
	"golang.org/x/tools/go/types/typeutil"
)

type reader struct {
	root, built string
	fset        *token.FileSet
	lines       map[string]struct{}
	ids         map[*types.Func]string
	paths       map[string]string
	files       map[string]string // every file that was read, by its path in the tree
	texts       map[string][]string
}

func (r *reader) say(fields ...string) {
	for i, f := range fields {
		if strings.ContainsAny(f, "\t\n\r") {
			fields[i] = strings.NewReplacer("\t", " ", "\n", " ", "\r", "").Replace(f)
		}
	}
	r.lines[strings.Join(fields, "\t")] = struct{}{}
}

// ours gives the path from the root of the tree, or nothing for a file of others. What a build has made may stand only in the
// tree that was built.
func (r *reader) ours(path string) string {
	if known, seen := r.paths[path]; seen {
		return known
	}
	made := ""
	if whole, err := filepath.Abs(path); err == nil && path != "" {
		for _, tree := range []string{r.root, r.built} {
			if rel, err := filepath.Rel(tree, whole); err == nil && filepath.IsLocal(rel) {
				made = filepath.ToSlash(rel)
				break
			}
		}
	}
	r.paths[path] = made
	return made
}

func (r *reader) place(at token.Pos) (string, int) {
	if !at.IsValid() {
		return "", 0
	}
	p := r.fset.Position(at)
	return r.ours(p.Filename), p.Line
}

// written says whether a word stands in the source where the tree has it: cgo puts function literals of its own around calls of C.
func (r *reader) written(at token.Pos, word string) bool {
	p := r.fset.Position(at)
	lines, seen := r.texts[p.Filename]
	if !seen {
		if text, err := os.ReadFile(p.Filename); err == nil {
			lines = strings.Split(string(text), "\n")
		}
		r.texts[p.Filename] = lines
	}
	return p.Line > 0 && p.Line <= len(lines) && p.Column > 0 && p.Column <= len(lines[p.Line-1]) && strings.HasPrefix(lines[p.Line-1][p.Column-1:], word)
}

func isInterface(t types.Type) bool {
	if t == nil {
		return false
	}
	if _, parameter := types.Unalias(t).(*types.TypeParam); parameter {
		return true
	}
	return types.IsInterface(t)
}

func receiver(f *types.Func) types.Type {
	if recv := f.Signature().Recv(); recv != nil {
		t := types.Unalias(recv.Type())
		if p, ok := t.(*types.Pointer); ok {
			t = types.Unalias(p.Elem())
		}
		return t
	}
	return nil
}

// full is the name of a function as Go says it: package path, receiver, name.
func full(f *types.Func, short bool) string {
	pkg := ""
	if f.Pkg() != nil {
		pkg = f.Pkg().Path()
		if short {
			pkg = f.Pkg().Name()
		}
		pkg += "."
	}
	switch t := receiver(f).(type) {
	case nil:
	case *types.Named:
		if t.Obj().Pkg() == nil {
			return t.Obj().Name() + "." + f.Name() // error.Error
		}
		pkg += t.Obj().Name() + "."
	default:
		pkg += "interface."
	}
	return pkg + f.Name()
}

func local(o types.Object) bool {
	return o != nil && o.Pkg() != nil && o.Parent() != nil && o.Parent() != o.Pkg().Scope()
}

// id names a function of ours; nothing for one of others.
func (r *reader) id(f *types.Func) string {
	if f == nil {
		return ""
	}
	f = f.Origin()
	if known, seen := r.ids[f]; seen {
		return known
	}
	file, line := r.place(f.Pos())
	if file == "" {
		r.ids[f] = ""
		return ""
	}
	made := "go|" + full(f, false)
	named, _ := receiver(f).(*types.Named)
	if (f.Signature().Recv() == nil && (f.Name() == "init" || f.Name() == "_")) || (f.Signature().Recv() != nil && (named == nil || local(named.Obj()))) {
		made += "@@" + file + ":" + fmt.Sprint(line)
	}
	r.ids[f] = made
	return made
}

func signature(f *types.Func) string {
	return types.TypeString(f.Type(), func(p *types.Package) string { return p.Name() })
}

func plain(t types.Type) string {
	return types.TypeString(types.Unalias(t), func(p *types.Package) string { return p.Path() })
}

type walk struct {
	*reader
	info   *types.Info
	pkg    *types.Package
	around string // the function around, or outside:<file>
	file   string
}

func (w *walk) edge(to *types.Func, kind string, at token.Pos) bool {
	target := w.id(to)
	file, line := w.place(at)
	if file == "" {
		return target != ""
	}
	if target == "" {
		if name := strings.TrimPrefix(to.Name(), "_Cfunc_"); !strings.HasPrefix(name, "_cgo") { // C.free as it is written
			w.say("X", w.around, file, fmt.Sprint(line), name)
		}
		return false
	}
	w.say("E", w.around, target, kind, file, fmt.Sprint(line), "-")
	return true
}

// outside is the name under which a method of an interface of others is called.
func outside(f *types.Func) string { return full(f.Origin(), false) }

func (w *walk) call(c *ast.CallExpr, called map[*ast.Ident]bool) {
	fun := ast.Unparen(c.Fun)
	if tv, ok := w.info.Types[fun]; ok && (tv.IsType() || tv.IsBuiltin()) {
		return
	}
	name := calledName(fun)
	at := fun.Pos()
	if name != nil {
		at = name.Pos()
	}
	file, line := w.place(at)
	callee := typeutil.Callee(w.info, c)
	if f, ok := callee.(*types.Func); ok {
		called[name] = true
		if recv := f.Signature().Recv(); recv != nil && isInterface(recv.Type()) {
			if !w.edge(f, "virtual", at) && file != "" {
				w.say("P", w.around, file, fmt.Sprint(line), outside(f))
			}
			return
		}
		w.edge(f, "call", at)
		return
	}
	if _, literal := fun.(*ast.FuncLit); literal {
		return // written and called in one place: its edge is that of the literal
	}
	if file == "" {
		return
	}
	if name != nil {
		w.say("X", w.around, file, fmt.Sprint(line), name.Name)
	}
	t := "unknown"
	if tv, ok := w.info.Types[fun]; ok && tv.Type != nil {
		t = plain(tv.Type)
	} else if name != nil && w.info.ObjectOf(name) != nil {
		t = plain(w.info.ObjectOf(name).Type())
	}
	if t == "unknown" || t == "invalid type" {
		n := "a value"
		if name != nil {
			n = name.Name
		}
		w.say("U", w.around, file, fmt.Sprint(line), n)
		return
	}
	w.say("P", w.around, file, fmt.Sprint(line), t)
}

func calledName(fun ast.Expr) *ast.Ident {
	switch f := ast.Unparen(fun).(type) {
	case *ast.Ident:
		return f
	case *ast.SelectorExpr:
		return f.Sel
	case *ast.IndexExpr:
		return calledName(f.X)
	case *ast.IndexListExpr:
		return calledName(f.X)
	}
	return nil
}

// thing gives the id and the kind of a type, field, constant or global of ours.
func (r *reader) thing(o types.Object) (made, kind string) {
	switch v := o.(type) {
	case *types.TypeName:
		if _, parameter := types.Unalias(v.Type()).(*types.TypeParam); parameter {
			return "", ""
		}
		kind = "type"
	case *types.Const:
		kind = "constant"
	case *types.Var:
		if v.IsField() {
			kind = "field"
			o = v.Origin()
		} else if v.Pkg() != nil && v.Parent() == v.Pkg().Scope() {
			kind = "global"
		}
	}
	if kind == "" || o.Pkg() == nil || o.Name() == "_" {
		return "", ""
	}
	file, line := r.place(o.Pos())
	if file == "" {
		return "", ""
	}
	made = "go|" + o.Pkg().Path() + "." + o.Name()
	if kind == "field" || local(o) {
		made += fmt.Sprintf("@@%s:%d:%d", file, line, r.fset.Position(o.Pos()).Column)
	}
	return made, kind
}

// declared writes the line of a thing where it is declared; owner is the type a field stands in.
func (r *reader) declared(o types.Object, owner string) {
	if made, kind := r.thing(o); made != "" {
		file, line := r.place(o.Pos())
		r.say("N", made, file, fmt.Sprint(line), kind, o.Pkg().Name()+"."+owner+o.Name(), "-")
	}
}

func (w *walk) use(o types.Object, kind string, at token.Pos) {
	made, _ := w.thing(o)
	if made == "" {
		return
	}
	if file, line := w.place(at); file != "" {
		w.say("R", w.around, made, kind, file, fmt.Sprint(line))
	}
}

func (w *walk) body(root ast.Node) {
	called := map[*ast.Ident]bool{}
	written := map[*ast.Ident]bool{}
	keys := map[*ast.Ident]bool{}
	put := func(e ast.Expr) {
		if n := calledName(e); n != nil {
			switch ast.Unparen(e).(type) {
			case *ast.Ident, *ast.SelectorExpr:
				written[n] = true
			}
		}
	}
	ast.Inspect(root, func(n ast.Node) bool {
		switch n := n.(type) {
		case *ast.CallExpr:
			w.call(n, called)
		case *ast.FuncLit:
			file, line := w.place(n.Pos())
			if file != "" && w.written(n.Pos(), "func") {
				_, last := w.place(n.End())
				made := fmt.Sprintf("go|lambda@%s:%d:%d", file, line, w.fset.Position(n.Pos()).Column)
				t := "func"
				if tv, ok := w.info.Types[n]; ok {
					t = types.TypeString(tv.Type, func(p *types.Package) string { return p.Name() })
					w.say("I", made, plain(tv.Type))
				}
				w.say("F", made, file, fmt.Sprint(line), fmt.Sprint(last), "dl", "func literal", t)
				w.say("E", w.around, made, "lambda", file, fmt.Sprint(line), "-")
			}
		case *ast.AssignStmt:
			for _, l := range n.Lhs {
				put(l)
			}
		case *ast.IncDecStmt:
			put(n.X)
		case *ast.RangeStmt:
			if n.Tok == token.ASSIGN {
				put(n.Key)
				if n.Value != nil {
					put(n.Value)
				}
			}
		case *ast.CompositeLit:
			w.literal(n, keys)
		case *ast.BasicLit:
			if n.Kind == token.STRING {
				if tv, ok := w.info.Types[n]; ok && tv.Value != nil && tv.Value.Kind() == constant.String {
					if file, line := w.place(n.Pos()); file != "" {
						w.say("L", w.around, file, fmt.Sprint(line), escape(constant.StringVal(tv.Value)))
					}
				}
			}
		case *ast.SelectorExpr:
			if s := w.info.Selections[n]; s != nil {
				w.embedded(s, n.Sel.Pos())
			}
		case *ast.Ident:
			o := w.info.Uses[n]
			if o == nil {
				return true
			}
			if f, ok := o.(*types.Func); ok {
				if called[n] {
					return true
				}
				open := f.Signature().Recv() != nil && isInterface(f.Signature().Recv().Type())
				if w.edge(f, "names", n.Pos()) {
					if tv, ok := w.info.Types[ast.Expr(n)]; ok && tv.Type != nil {
						w.say("I", w.id(f), plain(tv.Type))
					} else {
						w.say("I", w.id(f), valueType(f))
					}
				} else if open {
					if file, line := w.place(n.Pos()); file != "" {
						w.say("P", w.around, file, fmt.Sprint(line), outside(f))
					}
				}
				return true
			}
			kind := "reads"
			if _, isType := o.(*types.TypeName); isType {
				kind = "type"
			} else if written[n] || keys[n] {
				kind = "writes"
			}
			w.use(o, kind, n.Pos())
		}
		return true
	})
}

// valueType is the type a method has when it is taken as a value: without its receiver.
func valueType(f *types.Func) string {
	s := f.Signature()
	return plain(types.NewSignatureType(nil, nil, nil, s.Params(), s.Results(), s.Variadic()))
}

// escape writes a string on one line; what is no text (a control character, a byte that is no UTF-8) as \xNN.
func escape(s string) string {
	var b strings.Builder
	for i, c := range s {
		switch {
		case c == '\\':
			b.WriteString("\\\\")
		case c == '\t':
			b.WriteString("\\t")
		case c == '\n':
			b.WriteString("\\n")
		case c < ' ' || c == 0x7f || (c == utf8.RuneError && !strings.HasPrefix(s[i:], "\uFFFD")):
			fmt.Fprintf(&b, "\\x%02x", s[i])
		default:
			b.WriteRune(c)
		}
	}
	return b.String()
}

// embedded says the fields a selection goes through without writing them.
func (w *walk) embedded(s *types.Selection, at token.Pos) {
	t := s.Recv()
	path := s.Index()
	for _, i := range path[:len(path)-1] {
		if p, ok := t.Underlying().(*types.Pointer); ok {
			t = p.Elem()
		}
		st, ok := t.Underlying().(*types.Struct)
		if !ok {
			return
		}
		f := st.Field(i)
		w.use(f, "reads", at)
		t = f.Type()
	}
}

func (w *walk) literal(n *ast.CompositeLit, keys map[*ast.Ident]bool) {
	tv, ok := w.info.Types[n]
	if !ok || tv.Type == nil {
		return
	}
	t := tv.Type.Underlying()
	if p, ok := t.(*types.Pointer); ok {
		t = p.Elem().Underlying()
	}
	st, ok := t.(*types.Struct)
	if !ok {
		return
	}
	for i, e := range n.Elts {
		if kv, ok := e.(*ast.KeyValueExpr); ok {
			if k, ok := kv.Key.(*ast.Ident); ok {
				keys[k] = true
			}
		} else if i < st.NumFields() {
			w.use(st.Field(i), "writes", e.Pos())
		}
	}
}

func (r *reader) function(f *types.Func, first, last token.Pos, flags string) {
	made := r.id(f)
	if made == "" {
		return
	}
	file, from := r.place(first)
	_, to := r.place(last)
	if flags == "" {
		flags = "-"
	}
	r.say("F", made, file, fmt.Sprint(from), fmt.Sprint(to), flags, full(f, true), signature(f))
}

func (r *reader) read(p *packages.Package) {
	for _, file := range p.Syntax {
		name, _ := r.place(file.Package)
		if name == "" {
			continue
		}
		r.files[name] = r.fset.Position(file.Package).Filename
		w := &walk{reader: r, info: p.TypesInfo, pkg: p.Types, around: "outside:" + name, file: name}
		// The methods interfaces ask for, and the things that are declared.
		owner := map[*ast.StructType]string{} // the name of the type a struct is written for
		ast.Inspect(file, func(n ast.Node) bool {
			switch n := n.(type) {
			case *ast.InterfaceType:
				for _, m := range n.Methods.List {
					for _, id := range m.Names {
						if f, ok := p.TypesInfo.Defs[id].(*types.Func); ok {
							r.function(f, m.Pos(), m.End(), "v")
						}
					}
				}
			case *ast.TypeSpec:
				if st, ok := n.Type.(*ast.StructType); ok {
					owner[st] = n.Name.Name + "."
				}
			case *ast.StructType:
				for _, f := range n.Fields.List {
					names := f.Names
					if len(names) == 0 {
						if id := calledName(star(f.Type)); id != nil {
							names = []*ast.Ident{id}
						}
					}
					for _, id := range names {
						if v := p.TypesInfo.Defs[id]; v != nil {
							r.declared(v, owner[n])
						}
					}
				}
			case *ast.Ident:
				if o := p.TypesInfo.Defs[n]; o != nil {
					if v, ok := o.(*types.Var); ok && v.IsField() {
						return true // told with the type around it
					}
					r.declared(o, "")
				}
			}
			return true
		})
		for _, d := range file.Decls {
			f, ok := d.(*ast.FuncDecl)
			if !ok {
				w.around = "outside:" + name
				w.body(d)
				continue
			}
			o, ok := p.TypesInfo.Defs[f.Name].(*types.Func)
			if !ok {
				continue
			}
			flags := ""
			if f.Body != nil {
				flags += "d"
			}
			if o.Signature().TypeParams().Len() > 0 || o.Signature().RecvTypeParams().Len() > 0 {
				flags += "t"
			}
			r.function(o, f.Pos(), f.End(), flags)
			w.around = r.id(o)
			if w.around == "" {
				w.around = "outside:" + name
			}
			w.body(f)
		}
	}
}

func star(e ast.Expr) ast.Expr {
	if s, ok := ast.Unparen(e).(*ast.StarExpr); ok {
		return s.X
	}
	return e
}

type face struct {
	t  types.Type
	in *types.Interface
}

// implements writes which method stands for which method of an interface, for every type and interface one program can hold.
// Types that meet in no program are left apart: the type checker made them from different readings of one package.
func (r *reader) implements(all []*packages.Package) {
	imported := map[*packages.Package]bool{}
	for _, p := range all {
		for _, i := range p.Imports {
			imported[i] = true
		}
	}
	type key struct{ t, i types.Type }
	done := map[key]bool{}
	for _, top := range all {
		if imported[top] {
			continue
		}
		var near []*packages.Package
		seen := map[*packages.Package]bool{}
		beyond := map[*types.Package]bool{}
		var enter func(p *packages.Package)
		enter = func(p *packages.Package) {
			if seen[p] {
				return
			}
			seen[p] = true
			if p.TypesInfo != nil && len(p.Syntax) > 0 {
				near = append(near, p)
			}
			for _, i := range p.Imports {
				enter(i)
			}
		}
		enter(top)
		var types_ []types.Type
		var faces, others []face
		taken := map[types.Type]bool{}
		add := func(t types.Type) {
			t = types.Unalias(t)
			if taken[t] {
				return
			}
			taken[t] = true
			if in, ok := t.Underlying().(*types.Interface); ok {
				if in.NumMethods() > 0 {
					faces = append(faces, face{t, in})
				}
			} else if n, ok := t.(*types.Named); ok && (n.NumMethods() > 0 || hasEmbedded(n)) {
				types_ = append(types_, t)
			}
		}
		for _, p := range near {
			for _, o := range p.TypesInfo.Defs {
				if tn, ok := o.(*types.TypeName); ok && !tn.IsAlias() {
					if n, ok := tn.Type().(*types.Named); ok && n.TypeParams().Len() == 0 {
						add(n)
					}
				}
			}
			for _, i := range p.TypesInfo.Instances {
				if n, ok := i.Type.(*types.Named); ok && !open(n, map[types.Type]bool{}) {
					if file, _ := r.place(n.Obj().Pos()); file != "" {
						add(n)
					}
				}
			}
			for e, tv := range p.TypesInfo.Types {
				if _, ok := e.(*ast.InterfaceType); ok && tv.IsType() {
					add(tv.Type)
				}
			}
			for _, q := range p.Types.Imports() {
				beyond[q] = true
			}
		}
		// Interfaces of others: those of every package a package of ours imports, and what those import.
		var further func(q *types.Package)
		visited := map[*types.Package]bool{}
		further = func(q *types.Package) {
			if visited[q] {
				return
			}
			visited[q] = true
			for _, n := range q.Scope().Names() {
				tn, ok := q.Scope().Lookup(n).(*types.TypeName)
				if !ok || tn.IsAlias() {
					continue
				}
				if file, _ := r.place(tn.Pos()); file != "" {
					if t, ok := tn.Type().(*types.Named); ok && t.TypeParams().Len() == 0 {
						add(t) // of ours, read with another module
					}
					continue
				}
				if t, ok := tn.Type().(*types.Named); ok && t.TypeParams().Len() == 0 {
					if in, ok := t.Underlying().(*types.Interface); ok && in.NumMethods() > 0 {
						others = append(others, face{t, in})
					}
				}
			}
			for _, i := range q.Imports() {
				further(i)
			}
		}
		for q := range beyond {
			further(q)
		}
		e := types.Universe.Lookup("error").Type()
		others = append(others, face{e, e.Underlying().(*types.Interface)})
		match := func(t types.Type, i face, ours bool) {
			k := key{t, i.t}
			if done[k] {
				return
			}
			done[k] = true
			var holder types.Type = types.NewPointer(t)
			if !types.Implements(holder, i.in) {
				return
			}
			for m := range i.in.Methods() {
				o, _, _ := types.LookupFieldOrMethod(holder, false, m.Pkg(), m.Name())
				f, ok := o.(*types.Func)
				if !ok {
					continue
				}
				made := r.id(f)
				if made == "" {
					continue
				}
				if to := r.id(m); to != "" {
					if to != made {
						r.say("O", made, to)
					}
				} else {
					r.say("I", made, outside(m))
				}
			}
		}
		for _, t := range types_ {
			for _, i := range faces {
				match(t, i, true)
			}
			for _, i := range others {
				match(t, i, false)
			}
		}
		// An interface of ours whose value is handed on as another interface.
		for _, t := range faces {
			for _, i := range append(append([]face{}, faces...), others...) {
				if t.t == i.t || done[key{t.t, i.t}] {
					continue
				}
				done[key{t.t, i.t}] = true
				if !types.Implements(t.t, i.in) {
					continue
				}
				for m := range i.in.Methods() {
					o, _, _ := types.LookupFieldOrMethod(t.t, false, m.Pkg(), m.Name())
					if f, ok := o.(*types.Func); ok {
						a, b := r.id(f), r.id(m)
						if a != "" && b != "" && a != b {
							r.say("O", a, b)
						} else if a != "" && b == "" {
							r.say("I", a, outside(m))
						}
					}
				}
			}
		}
	}
}

func hasEmbedded(n *types.Named) bool {
	st, ok := n.Underlying().(*types.Struct)
	if !ok {
		return false
	}
	for f := range st.Fields() {
		if f.Embedded() {
			return true
		}
	}
	return false
}

// open says whether a type still has a type parameter in it.
func open(t types.Type, seen map[types.Type]bool) bool {
	t = types.Unalias(t)
	if seen[t] {
		return false
	}
	seen[t] = true
	switch t := t.(type) {
	case *types.TypeParam:
		return true
	case *types.Named:
		for a := range t.TypeArgs().Types() {
			if open(a, seen) {
				return true
			}
		}
	case *types.Pointer:
		return open(t.Elem(), seen)
	case *types.Slice:
		return open(t.Elem(), seen)
	case *types.Array:
		return open(t.Elem(), seen)
	case *types.Chan:
		return open(t.Elem(), seen)
	case *types.Map:
		return open(t.Key(), seen) || open(t.Elem(), seen)
	case *types.Signature:
		for v := range t.Params().Variables() {
			if open(v.Type(), seen) {
				return true
			}
		}
		for v := range t.Results().Variables() {
			if open(v.Type(), seen) {
				return true
			}
		}
	}
	return false
}

// used names the packages of ours that the module in dir uses and that lie in another module of the tree. They are read with
// it: what a function there stands for depends on the program.
func (r *reader) used(dir string, flags []string) ([]string, error) {
	// With -e a package that is missing or broken holds up no other; it is told of when the packages are loaded.
	words := append([]string{"list", "-e", "-deps", "-test"}, flags...)
	list := exec.Command("go", append(words, "-f", "{{if .Module}}{{if not .Module.Main}}{{.ImportPath}}\t{{.Dir}}\t{{.Module.Dir}}{{end}}{{end}}", "./...")...)
	list.Dir = dir
	var said strings.Builder
	list.Stderr = &said
	text, err := list.Output()
	if err != nil && said.Len() > 0 {
		return nil, fmt.Errorf("go list: %s", firstLine(said.String()))
	} else if err != nil {
		return nil, err
	}
	found := map[string]bool{}
	for l := range strings.Lines(string(text)) {
		p := strings.Split(strings.TrimSpace(l), "\t")
		if len(p) != 3 || r.ours(p[1]) == "" {
			continue
		}
		path, _, _ := strings.Cut(p[0], " ") // `x [y.test]` is x made for a test
		found[path] = true
		r.has(filepath.Join(p[2], "go.mod"))
	}
	return slices.Sorted(maps.Keys(found)), nil
}

func firstLine(text string) string {
	line, _, _ := strings.Cut(strings.TrimSpace(text), "\n")
	return strings.TrimSpace(line)
}

// has notes a file as read, when it is there.
func (r *reader) has(path string) {
	if _, err := os.Stat(path); err == nil {
		r.files[r.ours(path)] = path
	}
}

// moduleFile gives the flag by which go finds the folders a build has made: a replace of the go.mod may name one that is
// only in the tree that was built. A copy of the go.mod, beside the file that is written, then names it there.
func (r *reader) moduleFile(dir, copied string) ([]string, error) {
	edit := exec.Command("go", "mod", "edit", "-json")
	edit.Dir = dir
	text, err := edit.Output()
	if err != nil {
		return nil, fmt.Errorf("go mod edit -json: %w", err)
	}
	var mod struct {
		Replace []struct {
			Old, New struct{ Path, Version string }
		}
	}
	if err := json.Unmarshal(text, &mod); err != nil {
		return nil, err
	}
	words, moved := []string{"mod", "edit"}, false
	for _, one := range mod.Replace {
		if one.New.Version != "" || filepath.IsAbs(one.New.Path) {
			continue
		}
		here := filepath.Join(dir, one.New.Path)
		there := filepath.Join(r.built, filepath.FromSlash(r.ours(dir)), one.New.Path)
		if _, err := os.Stat(here); err == nil {
			there = here // the copy stands in another folder
		} else if _, err := os.Stat(there); err != nil {
			return nil, fmt.Errorf("%s names %s, which is in neither tree", r.ours(filepath.Join(dir, "go.mod")), one.New.Path)
		} else if exec.Command("git", "-C", r.built, "check-ignore", "-q", there).Run() != nil {
			// Git keeps it, so it has been deleted here.
			return nil, fmt.Errorf("%s names %s, which is not there", r.ours(filepath.Join(dir, "go.mod")), one.New.Path)
		} else {
			moved = true
		}
		words = append(words, "-replace="+one.Old.Path+"="+there)
	}
	if !moved {
		return nil, nil
	}
	for _, end := range []string{"mod", "sum"} {
		text, err := os.ReadFile(filepath.Join(dir, "go."+end))
		if errors.Is(err, fs.ErrNotExist) {
			continue
		} else if err != nil {
			return nil, err
		}
		if err := os.WriteFile(copied+"."+end, text, 0o644); err != nil {
			return nil, err
		}
	}
	if said, err := exec.Command("go", append(words, copied+".mod")...).CombinedOutput(); err != nil {
		return nil, fmt.Errorf("go mod edit: %s", firstLine(string(said)))
	}
	return []string{"-modfile=" + copied + ".mod"}, nil
}

// leftOut tells of the Go files in the module's folder that no package of this build has.
func (r *reader) leftOut(dir string) error {
	return filepath.WalkDir(dir, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() {
			if _, err := os.Stat(filepath.Join(path, "go.mod")); (err == nil && path != dir) || entry.Name() == ".git" {
				return filepath.SkipDir // a module of its own
			}
			return nil
		}
		rel := r.ours(path)
		if _, read := r.files[rel]; read || !strings.HasSuffix(path, ".go") {
			return nil
		}
		text, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		r.files[rel] = path
		r.say("S", rel, "1", fmt.Sprint(strings.Count(strings.TrimSuffix(string(text), "\n"), "\n")+1))
		return nil
	})
}

// module reads the module whose go.mod is the unit. copied is a path for files of its own.
func (r *reader) module(unit, copied string) (string, error) {
	dir := filepath.Dir(filepath.Join(r.root, filepath.FromSlash(unit)))
	flags, err := r.moduleFile(dir, copied)
	if err != nil {
		return "", err
	}
	others, err := r.used(dir, flags)
	if err != nil {
		return "", err
	}
	r.has(filepath.Join(dir, "go.mod"))
	r.has(filepath.Join(dir, "go.sum"))
	// go list builds dependencies for their exported types. We never run that code
	// or read its debug info. Leave any compiler flags from the project alone.
	if !strings.Contains(os.Getenv("GOFLAGS"), "-gcflags") {
		flags = append(flags, "-gcflags=all=-N -l -dwarf=false")
	}
	mode := packages.NeedName | packages.NeedFiles | packages.NeedCompiledGoFiles | packages.NeedImports | packages.NeedTypes |
		packages.NeedTypesSizes | packages.NeedSyntax | packages.NeedTypesInfo | packages.NeedModule
	config := packages.Config{Mode: mode, Dir: dir, Tests: true, Fset: r.fset, BuildFlags: flags}
	all, err := packages.Load(&config, append([]string{"./..."}, others...)...)
	if err != nil {
		return "", fmt.Errorf("%s", firstLine(err.Error()))
	}
	state := "whole"
	for _, p := range all {
		if strings.HasSuffix(p.ID, ".test") {
			// The program the go tool writes around the tests: no code of ours, but it says what meets in one program.
			continue
		}
		for _, e := range p.Errors {
			state = "errors"
			fmt.Fprintln(os.Stderr, e)
		}
		r.read(p)
	}
	r.implements(all)
	if err := r.leftOut(dir); err != nil {
		return "", err
	}
	for rel, path := range r.files {
		text, err := os.ReadFile(path)
		if err != nil {
			return "", err
		}
		sum := sha256.Sum256(text)
		r.say("H", rel, hex.EncodeToString(sum[:]))
	}
	return strings.Join(slices.Sorted(maps.Keys(r.lines)), "\n") + "\nZ\t" + unit + "\t" + state + "\n", nil
}

func run() error {
	root := flag.String("root", "", "the tree")
	built := flag.String("built", "", "the tree that was built, when it is another")
	units := flag.String("units", "", "a file with the path of a go.mod in each line")
	out := flag.String("out", "", "the file to write")
	flag.Parse()
	if *root == "" || *units == "" || *out == "" || flag.NArg() > 0 {
		return errors.New("it needs --root, --units and --out, and no other words")
	}
	if *built == "" {
		*built = *root
	}
	var err error
	for _, path := range []*string{root, built, out} {
		if *path, err = filepath.Abs(*path); err != nil {
			return err
		}
	}
	list, err := os.ReadFile(*units)
	if err != nil {
		return err
	}
	var told strings.Builder
	for at, unit := range strings.Split(strings.TrimSpace(strings.ReplaceAll(string(list), "\r", "")), "\n") {
		r := &reader{root: *root, built: *built, fset: token.NewFileSet(), lines: map[string]struct{}{}, ids: map[*types.Func]string{},
			paths: map[string]string{}, files: map[string]string{}, texts: map[string][]string{}}
		text, err := r.module(unit, fmt.Sprintf("%s.%d", *out, at))
		if err != nil {
			return err
		}
		told.WriteString(text)
	}
	if err := os.WriteFile(*out+".part", []byte(told.String()), 0o644); err != nil {
		return err
	}
	return os.Rename(*out+".part", *out)
}

func main() {
	os.Setenv("GOPROXY", "off") // what is missing is said, not fetched
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
