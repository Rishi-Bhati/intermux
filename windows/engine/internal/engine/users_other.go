//go:build !windows

package engine

// systemUsers has nobody to tell apart: one engine serves several users on Windows only.
func systemUsers() ([]LocalUser, error) { return nil, nil }
