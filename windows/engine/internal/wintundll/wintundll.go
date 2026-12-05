// Package wintundll carries the signed wintun.dll inside intermux-net.exe so
// the release is a single file. Release builds fetch the DLL with
// scripts/fetch-wintun.ps1 into this directory and build with -tags
// embed_wintun. Development builds without the tag have no DLL.
package wintundll

// Version of Wintun that release builds embed.
const Version = "0.14.1"

// Bytes returns the embedded amd64 wintun.dll, or nil when built without
// the embed_wintun tag.
func Bytes() []byte { return embedded }
