package ipc

import (
	"strings"
	"testing"
)

func TestEnginePipeACLDeniesInstanceCreationToUsers(t *testing.T) {
	const fileAppendData = 0x4 // FILE_CREATE_PIPE_INSTANCE on a pipe
	if EnginePipeClientAccess&fileAppendData != 0 {
		t.Fatal("users must not get FILE_CREATE_PIPE_INSTANCE")
	}
	for _, bad := range []string{";GW;", "GRGW", ";GA;;;AU", ";;;WD", ";;;NU", ";;;IU"} {
		if strings.Contains(EnginePipeSDDL, bad) {
			t.Fatalf("SDDL %q contains %q", EnginePipeSDDL, bad)
		}
	}
	if !strings.HasPrefix(EnginePipeSDDL, "D:P") {
		t.Fatal("DACL must be protected")
	}
	if !strings.Contains(EnginePipeSDDL, "(A;;0x12018b;;;AU)") {
		t.Fatal("authenticated users need read/write data access")
	}
}
