//go:build windows

package engine

import (
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

const profileList = `SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList`

// systemUsers lists the accounts with a profile on this computer.
func systemUsers() ([]LocalUser, error) {
	list, err := registry.OpenKey(registry.LOCAL_MACHINE, profileList, registry.ENUMERATE_SUB_KEYS)
	if err != nil {
		return nil, err
	}
	defer list.Close()
	sids, err := list.ReadSubKeyNames(-1)
	if err != nil {
		return nil, err
	}
	var users []LocalUser
	for _, text := range sids {
		if !userSIDRe.MatchString(text) {
			continue // SYSTEM and the service accounts
		}
		u := LocalUser{SID: text}
		if key, err := registry.OpenKey(registry.LOCAL_MACHINE, profileList+`\`+text, registry.QUERY_VALUE); err == nil {
			u.Profile, _, _ = key.GetStringValue("ProfileImagePath")
			key.Close()
		}
		// An account that was deleted has no name any more, but its folder still says it.
		if sid, err := windows.StringToSid(text); err == nil {
			u.Name, _, _, _ = sid.LookupAccount("")
		}
		users = append(users, u)
	}
	return users, nil
}
