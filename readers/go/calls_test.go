package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"testing"
)

type pair struct{ from, to string }

// read has a tree's modules read as forma does it.
func read(t *testing.T, root, built string, units ...string) ([][]string, string) {
	t.Helper()
	folder := t.TempDir()
	list, out := filepath.Join(folder, "units"), filepath.Join(folder, "told")
	if err := os.WriteFile(list, []byte(strings.Join(units, "\n")+"\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	program := filepath.Join(folder, "forma-go.exe")
	if said, err := exec.Command("go", "build", "-o", program, ".").CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, said)
	}
	said, err := exec.Command(program, "--root", root, "--built", built, "--units", list, "--out", out).CombinedOutput()
	if err != nil {
		return nil, string(said)
	}
	text, err := os.ReadFile(out)
	if err != nil {
		t.Fatal(err)
	}
	var lines [][]string
	for line := range strings.Lines(string(text)) {
		lines = append(lines, strings.Split(strings.TrimSuffix(line, "\n"), "\t"))
	}
	return lines, string(said)
}

var (
	brackets = regexp.MustCompile(`\[[^\]]*\]`)
	pointer  = regexp.MustCompile(`\(\*([^)]*)\)`)
	// What the compiler makes of a function's literals, of defer and go, and of the body of a range over a function.
	parts = regexp.MustCompile(`(\.func\d+|\.deferwrap\d+|\.gowrap\d+|-range\d+|\.\d+)+$`)
	head  = regexp.MustCompile(`^(\S+) STEXT (.*)`)
	call  = regexp.MustCompile(`\t(?:CALL|JMP|BL|B)\t(\S+)\(SB\)`)
)

func bare(symbol string) string {
	symbol = pointer.ReplaceAllString(brackets.ReplaceAllString(symbol, ""), "$1")
	return parts.ReplaceAllString(symbol[strings.LastIndex(symbol, "/")+1:], "")
}

// generated is what the compiler's own assembly calls, without inlining.
func generated(t *testing.T) (calls map[pair]bool, bodies map[string]bool) {
	t.Helper()
	build := exec.Command("go", "build", "-gcflags=all=", "-gcflags=cases/...=-S -N -l", "./...")
	build.Dir = "cases"
	text, err := build.CombinedOutput()
	if err != nil {
		t.Fatalf("%v: %s", err, text)
	}
	calls, bodies = map[pair]bool{}, map[string]bool{}
	around := ""
	for line := range strings.Lines(string(text)) {
		if found := head.FindStringSubmatch(line); found != nil {
			around = bare(found[1])
			// What the compiler adds by itself, as the pointer's method for one of the value.
			if strings.Contains(found[2], "WRAPPER") || strings.Contains(found[2], "dupok") && !strings.Contains(found[1], "[") {
				around = ""
			} else {
				bodies[around] = true
			}
		} else if found := call.FindStringSubmatch(line); found != nil && around != "" {
			calls[pair{around, bare(found[1])}] = true
		}
	}
	return calls, bodies
}

func TestEveryCallIsOneTheCompilerMakes(t *testing.T) {
	made, bodies := generated(t)
	lines, said := read(t, "cases", "cases", "go.mod")
	if lines == nil || !slices.Equal(lines[len(lines)-1], []string{"Z", "go.mod", "whole"}) {
		t.Fatalf("not whole: %s", said)
	}
	names := map[string]string{}
	for _, line := range lines {
		if line[0] == "F" {
			names[line[1]] = line[6]
		}
	}
	ours := map[string]bool{}
	for _, name := range names {
		ours[name] = true
	}
	told := map[pair]bool{}
	for _, line := range lines {
		if line[0] != "E" || line[3] != "call" {
			continue
		}
		from := names[line[1]]
		if strings.HasPrefix(line[1], "outside:") {
			from = "cases.init" // where the compiler puts the values of variables outside of functions
		}
		if bodies[from] {
			told[pair{from, names[line[2]]}] = true
		}
	}
	count := 0
	for one := range made {
		if !ours[one.to] || !ours[one.from] || one.from == one.to {
			continue
		}
		count++
		if !told[one] {
			t.Errorf("%s calls %s: not told", one.from, one.to)
		}
	}
	for one := range told {
		if !made[one] {
			t.Errorf("%s calls %s: told, and the compiler makes no such call", one.from, one.to)
		}
	}
	if count < 20 {
		t.Errorf("only %d calls of the assembly were recognised", count)
	}
}

func has(lines [][]string, fields ...string) bool {
	return slices.ContainsFunc(lines, func(line []string) bool {
		return len(line) >= len(fields) && slices.Equal(line[:len(fields)], fields)
	})
}

func TestWhatAnInterfaceLeadsTo(t *testing.T) {
	lines, _ := read(t, "cases", "cases", "go.mod")
	for _, fields := range [][]string{
		{"E", "go|cases.through", "go|cases.interface.run@@calls.go:12", "virtual"},
		{"E", "go|cases.through", "go|cases.runner.run", "virtual"},
	} {
		if has(lines, fields...) != (fields[2] == "go|cases.runner.run") {
			t.Errorf("%q", fields)
		}
	}
	for _, line := range [][]string{
		{"O", "go|cases.fast.run", "go|cases.runner.run"},
		{"O", "go|cases.slow.run", "go|cases.runner.run"},
		{"I", "go|cases.list.Less", "sort.Interface.Less"},
		{"S", "calls_plan9.go", "1", "3"},
		{"E", "go|cases.TestTwo", "go|cases.two", "call", "calls_test.go", "6"},
	} {
		if !has(lines, line...) {
			t.Errorf("not told: %q", line)
		}
	}
	if !has(lines, "H", "calls_plan9.go") || !has(lines, "H", "deep/deep.go") {
		t.Error("a file that was looked at has no H line")
	}
}

func TestWhatABuildMadeStandsInTheOtherTree(t *testing.T) {
	folder := t.TempDir()
	put := func(path, text string) {
		path = filepath.Join(folder, filepath.FromSlash(path))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	version := strings.TrimPrefix(runtime.Version(), "go")
	module := "module app\n\ngo " + version + "\n\nrequire (\n\tmade v0.0.0\n\tnear v0.0.0\n)\n\nreplace (\n\tmade => ../out/made\n\tnear => ../near\n)\n"
	for _, tree := range []string{"built", "other"} {
		put(tree+"/app/go.mod", module)
		put(tree+"/app/main.go", "package main\n\nimport (\n\t\"made\"\n\t\"near\"\n)\n\nfunc main() { made.Work(near.One) }\n")
		put(tree+"/near/go.mod", "module near\n\ngo "+version+"\n")
		put(tree+"/near/near.go", "package near\n\nconst One = 1\n")
	}
	if said, err := exec.Command("git", "init", "-q", filepath.Join(folder, "built")).CombinedOutput(); err != nil {
		t.Fatalf("git init: %s", said)
	}
	put("built/.gitignore", "out/\n")
	put("built/out/made/go.mod", "module made\n\ngo "+version+"\n")
	put("built/out/made/made.go", "package made\n\nfunc Work(n int) {}\n")
	lines, said := read(t, filepath.Join(folder, "other"), filepath.Join(folder, "built"), "app/go.mod")
	if !has(lines, "E", "go|app.main", "go|made.Work", "call", "app/main.go", "8") || !has(lines, "H", "out/made/made.go") {
		t.Errorf("not told: %s %q", said, lines)
	}
	put("built/.gitignore", "")
	if lines, said := read(t, filepath.Join(folder, "other"), filepath.Join(folder, "built"), "app/go.mod"); lines != nil ||
		!strings.Contains(said, "app/go.mod names ../out/made, which is not there") {
		t.Errorf("a folder that git keeps has been deleted: %s", said)
	}
	if err := os.Remove(filepath.Join(folder, "built", "out", "made", "go.mod")); err != nil {
		t.Fatal(err)
	}
	if err := os.RemoveAll(filepath.Join(folder, "built", "out")); err != nil {
		t.Fatal(err)
	}
	if lines, said := read(t, filepath.Join(folder, "other"), filepath.Join(folder, "built"), "app/go.mod"); lines != nil ||
		!strings.Contains(said, "app/go.mod names ../out/made, which is in neither tree") {
		t.Errorf("a missing folder is a failure with its name: %s", said)
	}
}

// A package that a build has not made yet takes only those with it that need it.
func TestAMissingPackageHoldsUpNoOther(t *testing.T) {
	root := t.TempDir()
	version := strings.TrimPrefix(runtime.Version(), "go")
	for path, text := range map[string]string{
		"go.mod":          "module app\n\ngo " + version + "\n\nrequire made v0.0.0\n\nreplace made => ./out\n",
		"out/go.mod":      "module made\n\ngo " + version + "\n",
		"out/one/one.go":  "package one\n",
		"sound/sound.go":  "package sound\n\nfunc One() { two() }\n\nfunc two() {}\n",
		"needs/needs.go":  "package needs\n\nimport \"made/absent\"\n\nfunc One() { two(); absent.Three() }\n\nfunc two() {}\n",
		"above/above.go":  "package above\n\nimport \"app/needs\"\n\nfunc Four() { needs.One() }\n",
		"sound/s_test.go": "package sound\n\nimport \"testing\"\n\nfunc TestOne(t *testing.T) { One() }\n",
	} {
		path = filepath.Join(root, filepath.FromSlash(path))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	lines, said := read(t, root, root, "go.mod")
	for _, want := range [][]string{
		{"E", "go|app/sound.One", "go|app/sound.two", "call", "sound/sound.go", "3"},
		{"E", "go|app/needs.One", "go|app/needs.two", "call", "needs/needs.go", "5"},
		{"E", "go|app/above.Four", "go|app/needs.One", "call", "above/above.go", "5"},
		{"Z", "go.mod", "errors"},
	} {
		if !has(lines, want...) {
			t.Errorf("not told: %v; %s", want, said)
		}
	}
	if !strings.Contains(said, "made/absent") {
		t.Errorf("the missing package is not named: %s", said)
	}
}
