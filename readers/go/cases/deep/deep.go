// Package deep is another package.
package deep

// Far is called from elsewhere.
func Far() int { return near() }

func near() int { return 1 }
