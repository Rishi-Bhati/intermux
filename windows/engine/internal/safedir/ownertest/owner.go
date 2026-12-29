// Package ownertest is for tests only. The engine uses no file that belongs to a user, and which
// owner Windows gives to a new file depends on a setting of the computer. A test that makes files
// must not depend on that.
package ownertest

import (
	"fmt"
	"os"
	"testing"
)

// Main is a TestMain: what the tests make from now on belongs to the administrators.
func Main(m *testing.M) {
	if err := adminsOwnNewFiles(); err != nil {
		fmt.Fprintln(os.Stderr, "the owner of new files stays as it is:", err)
	}
	os.Exit(m.Run())
}
