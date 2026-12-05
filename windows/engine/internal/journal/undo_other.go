//go:build !windows

package journal

type noopUndoer struct{}

func newPlatformUndoer() Undoer { return noopUndoer{} }

func (noopUndoer) DeleteRoute(map[string]string) error     { return nil }
func (noopUndoer) DeleteVPNRoute(map[string]string) error  { return nil }
func (noopUndoer) DeleteWFPFilter(map[string]string) error { return nil }
func (noopUndoer) DeleteAdapter(map[string]string) error   { return nil }
