//go:build tools

package mobile

// gomobile bind needs golang.org/x/mobile/bind in this module; this keeps it in go.mod.
import _ "golang.org/x/mobile/bind"
