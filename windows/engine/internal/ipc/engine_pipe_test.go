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
	if !strings.HasPrefix(EnginePipeSDDL, "O:BAD:P(") {
		t.Fatal("the owner must be Administrators and the DACL protected")
	}
	if !strings.HasPrefix(EnginePipeName, `\\.\pipe\ProtectedPrefix\Administrators\`) {
		t.Fatal("the name must be under the protected prefix")
	}
	if !strings.Contains(EnginePipeSDDL, "(A;;0x12018b;;;AU)") {
		t.Fatal("authenticated users need read/write data access")
	}
}
