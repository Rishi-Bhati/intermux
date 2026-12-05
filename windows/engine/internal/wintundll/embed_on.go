//go:build embed_wintun

package wintundll

import _ "embed"

//go:embed wintun.dll
var embedded []byte
