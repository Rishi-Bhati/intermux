//go:build !windows

package tun

func initDLLSearchPolicyPlatform() error { return nil }

func verifyWintunAuthenticodePlatform(dllPath string) error { return nil }

func openPlatform(cfg Config) (Device, error) {
	return nil, errOnlyWindows
}

func sweepStalePlatform(adapterName string) error { return nil }

func isFatalReadErrorPlatform(err error) bool { return false }

var errOnlyWindows = &platformUnsupportedError{}

type platformUnsupportedError struct{}

func (*platformUnsupportedError) Error() string { return "wintun is only supported on Windows" }
