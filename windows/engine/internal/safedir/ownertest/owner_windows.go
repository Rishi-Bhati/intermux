//go:build windows

package ownertest

import (
	"fmt"
	"unsafe"

	"golang.org/x/sys/windows"
)

func adminsOwnNewFiles() error {
	var token windows.Token
	if err := windows.OpenProcessToken(windows.CurrentProcess(), windows.TOKEN_QUERY|windows.TOKEN_ADJUST_DEFAULT, &token); err != nil {
		return fmt.Errorf("OpenProcessToken: %w", err)
	}
	defer token.Close()
	if !token.IsElevated() {
		return nil // Windows would refuse it; the tests that need it skip themselves or fail
	}
	admins, err := windows.CreateWellKnownSid(windows.WinBuiltinAdministratorsSid)
	if err != nil {
		return err
	}
	owner := struct{ Owner *windows.SID }{admins} // TOKEN_OWNER
	if err := windows.SetTokenInformation(token, windows.TokenOwner, (*byte)(unsafe.Pointer(&owner)), uint32(unsafe.Sizeof(owner))); err != nil {
		return fmt.Errorf("SetTokenInformation: %w", err)
	}
	return nil
}
