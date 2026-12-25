//go:build windows

package engine

import (
	"os"
	"strings"
	"testing"

	"golang.org/x/sys/windows"
)

func TestSystemUsersKnowsTheSignedInUser(t *testing.T) {
	me, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		t.Fatal(err)
	}
	users, err := systemUsers()
	if err != nil {
		t.Fatal(err)
	}
	for _, u := range users {
		if strings.EqualFold(u.SID, me.User.Sid.String()) {
			if u.Name == "" || !strings.EqualFold(u.Profile, os.Getenv("USERPROFILE")) {
				t.Fatalf("incomplete: %+v", u)
			}
			return
		}
	}
	t.Skip("this account has no profile")
}
