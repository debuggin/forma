package cases

import "testing"

func TestTwo(t *testing.T) {
	if two() != 2 {
		t.Fatal()
	}
}
