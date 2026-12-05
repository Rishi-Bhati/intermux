// Package service runs the engine under the Windows Service Control Manager.
// Installing, configuring and removing the service is done by InterMux.exe
// (--setup / --uninstall); this package only covers `service run`.
package service

import "context"

// Name is the SCM name of the engine service.
const Name = "InterMuxEngine"

// RunFunc runs the engine until ctx ends.
type RunFunc func(ctx context.Context) error
