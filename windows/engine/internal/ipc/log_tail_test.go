package ipc

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
)

const madeUpLog = `engine ready
open C:\Users\anna\AppData\x.exe: access denied
open "C:\\Users\\Ben Muster\\AppData\\y.exe": access denied
open c:\users\ben muster\Desktop\my notes.txt: not found
started D:\Games\ben-game.exe for S-1-5-21-1-1002, D:\\Games\\ben-game.exe too
started D:\Shared\both.exe for S-1-5-21-1-1001 and S-1-5-21-1-1003
bmuster signed out, BMUSTER again, anna stays, submuster too, S-1-5-18
open C:\Users\Public\z.exe C:\Users\gone\old.exe
C:\Users\anna could not open C:\Users\gone\old.exe
C:\Users\gone could not open C:\Users\gone too\old.exe
move C:\Users\anna gone\old.exe
`

func loggingPC(t *testing.T, users func() ([]engine.LocalUser, error)) (*Handler, string) {
	t.Helper()
	dir := t.TempDir()
	if err := os.MkdirAll(filepath.Join(dir, "logs"), 0o755); err != nil {
		t.Fatal(err)
	}
	if users == nil {
		users = func() ([]engine.LocalUser, error) {
			return []engine.LocalUser{
				{SID: anna.SID, Name: "anna", Profile: `C:\Users\anna`},
				{SID: ben.SID, Name: "bmuster", Profile: `C:\Users\Ben Muster`},
			}, nil
		}
	}
	eng := engine.New(engine.Config{Mode: "wintun", EnforceSID: true, NICProvider: twoAdapters{}, PIDLookup: stubResolver{}, LogDir: dir, Users: users})
	t.Cleanup(func() { _ = eng.Close() })
	h := NewServiceHandler(eng, `C:\Program Files\InterMux\intermux-net.exe`)
	send(t, h, ben, "pin_exe", `{"iface":"Wi-Fi","app":"D:\\Games\\ben-game.exe"}`)
	send(t, h, ben, "pin_exe", `{"iface":"Wi-Fi","app":"D:\\Shared\\both.exe"}`)
	send(t, h, anna, "pin_exe", `{"iface":"Wi-Fi","app":"D:\\Shared\\both.exe"}`)
	return h, dir
}

func writeLog(t *testing.T, dir, name, text string) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(dir, name), []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
}

// The log is for administrators only. Over the pipe everyone gets it, without the other users.
func TestLogTailHidesOtherUsers(t *testing.T) {
	h, dir := loggingPC(t, nil)
	writeLog(t, dir, "logs/engine.log", madeUpLog)
	writeLog(t, dir, "setup.log", "setup by "+ben.SID+"\n")

	want := `engine ready
open C:\Users\anna\AppData\x.exe: access denied
open "PATH-OF-ANOTHER-USER": access denied
open PATH-OF-ANOTHER-USER: not found
started APP-OF-ANOTHER-USER for SID-OF-ANOTHER-USER, APP-OF-ANOTHER-USER too
started D:\Shared\both.exe for S-1-5-21-1-1001 and SID-OF-ANOTHER-USER
ANOTHER-USER signed out, ANOTHER-USER again, anna stays, submuster too, S-1-5-18
open C:\Users\Public\z.exe PATH-OF-ANOTHER-USER
C:\Users\anna could not open PATH-OF-ANOTHER-USER
PATH-OF-ANOTHER-USER:PATH-OF-ANOTHER-USER
move PATH-OF-ANOTHER-USER
`
	for _, c := range []engine.Caller{anna, annaAdmin} {
		got := send(t, h, c, "log_tail", `{"log":"engine"}`)
		text := got["text"].(string)
		if got["cut"] != false || text != want {
			t.Errorf("%+v reads\n%s\nwant\n%s", c, text, want)
		}
		for _, secret := range []string{"ben", "muster signed", ben.SID, "1003", "gone"} {
			if strings.Contains(strings.ToLower(strings.ReplaceAll(text, "submuster", "")), strings.ToLower(secret)) {
				t.Errorf("%q is still in\n%s", secret, text)
			}
		}
	}
	bens := send(t, h, ben, "log_tail", `{"log":"engine"}`)["text"].(string)
	if !strings.Contains(bens, `D:\Games\ben-game.exe for `+ben.SID) || strings.Contains(strings.ToLower(bens), "anna") {
		t.Errorf("Ben reads\n%s", bens)
	}
	if got := send(t, h, anna, "log_tail", `{"log":"setup"}`)["text"]; got != "setup by SID-OF-ANOTHER-USER\n" {
		t.Errorf("setup log: %q", got)
	}
}

func TestLogTailIsShortAndReadsNothingElse(t *testing.T) {
	h, dir := loggingPC(t, nil)
	fail := func(c engine.Caller, params, code string) string {
		t.Helper()
		r := h.Handle(request("log_tail", params), c)
		if r.OK || r.Error.Code != code {
			t.Fatalf("log_tail %s: want %s, got %+v", params, code, r)
		}
		return r.Error.Message
	}
	fail(anna, `{"log":"engine"}`, "not_found")
	writeLog(t, dir, "secret.txt", "secret")
	for _, params := range []string{`{}`, `{"log":"../secret.txt"}`, `{"log":"secret.txt"}`, `{"path":"secret.txt"}`} {
		fail(anna, params, "invalid_request")
	}
	fail(engine.Caller{}, `{"log":"engine"}`, "permission_denied")

	line := "192.0.2.10 \" <&> " + strings.Repeat("x", 80) + "\n"
	writeLog(t, dir, "logs/engine.log", strings.Repeat(line, 2*engine.MaxLogTail/len(line)))
	got := send(t, h, anna, "log_tail", `{"log":"engine"}`)
	text := got["text"].(string)
	if got["cut"] != true || len(text) > engine.MaxLogTail || !strings.HasPrefix(text, "192.0.2.10 ") {
		t.Fatalf("cut %v, %d bytes, starts %q", got["cut"], len(text), text[:20])
	}
	if raw, _ := json.Marshal(h.Handle(request("log_tail", `{"log":"engine"}`), anna)); len(raw) > 8<<20 {
		t.Fatalf("the window reads at most 8 MB of a reply, this is %d", len(raw))
	}
}

func TestLogTailGivesNothingWhenItCannotTellTheUsersApart(t *testing.T) {
	h, dir := loggingPC(t, func() ([]engine.LocalUser, error) { return nil, errors.New("no list") })
	writeLog(t, dir, "logs/engine.log", madeUpLog)
	if r := h.Handle(request("log_tail", `{"log":"engine"}`), anna); r.OK || !strings.Contains(r.Error.Message, "other users") {
		t.Fatalf("%+v", r)
	}
}

// The logs are not read through links.
func TestLogTailFollowsNoLinks(t *testing.T) {
	h, dir := loggingPC(t, nil)
	secret := filepath.Join(t.TempDir(), "secret.txt")
	if err := os.WriteFile(secret, []byte("secret\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(secret, filepath.Join(dir, "logs", "engine.log")); err != nil {
		t.Skipf("no symbolic links here: %v", err)
	}
	if err := os.Link(secret, filepath.Join(dir, "setup.log")); err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"engine", "setup"} {
		if r := h.Handle(request("log_tail", `{"log":"`+name+`"}`), annaAdmin); r.OK || !strings.Contains(r.Error.Message, "could not read") {
			t.Errorf("%s: %+v", name, r)
		}
	}
}

// Users choose the names that are taken out of the log. However many and however odd they are, the
// log comes, and without them.
func TestLogTailTakesAnyNames(t *testing.T) {
	for _, filler := range []string{`\\`, "a", "[", "ſ", `a\\`, "*+?"} {
		h, dir := loggingPC(t, nil)
		var last string
		for i := 0; i < engine.MaxBindingsPerUser; i++ {
			last = strings.Repeat(filler, 3000/len(filler)) + fmt.Sprintf("-%03d", i)
			raw, _ := json.Marshal(map[string]any{"iface": "Wi-Fi", "app": last, "pids": []int{1002}})
			send(t, h, ben, "bind_register", string(raw))
		}
		writeLog(t, dir, "logs/engine.log", "started "+last+" twice, "+strings.ToUpper(last)+"\n"+madeUpLog)
		start := time.Now()
		text := send(t, h, anna, "log_tail", `{"log":"engine"}`)["text"].(string)
		if !strings.HasPrefix(text, "started APP-OF-ANOTHER-USER twice, APP-OF-ANOTHER-USER\n") || !strings.Contains(text, "anna stays") {
			t.Errorf("%q: %.200q", filler, text)
		}
		if took := time.Since(start); took > 10*time.Second {
			t.Errorf("%q took %v", filler, took)
		}
	}
}

func TestLogTailFindsNamesInEveryForm(t *testing.T) {
	h, dir := loggingPC(t, nil)
	for _, app := range []string{`D:\\Fun\\straſe.exe`, `D:\\Fun\\kelvin.exe`, `D:\\Fun\\kelvin.exe.bak`, `\\\\server\\share\\net.exe`, `D:\\Mine\\both.exe`} {
		send(t, h, ben, "pin_exe", `{"iface":"Wi-Fi","app":"`+app+`"}`)
	}
	send(t, h, anna, "pin_exe", `{"iface":"Wi-Fi","app":"E:\\both.exe"}`)
	for line, want := range map[string]string{
		`d:\fun\STRASE.EXE`:                     otherApp,
		`"D:\\Fun\\straſe.exe"`:                 `"` + otherApp + `"`,
		"kelvin.exe":                            otherApp, // K is the sign for kelvin
		"kelvin.exe.bak, kelvin.exe":            otherApp + ", " + otherApp,
		"kelvin.exes, akelvin.exe, kelvin.exe.": "kelvin.exes, akelvin.exe, " + otherApp + ".",
		`\\server\share\net.exe`:                otherApp,
		`\\\\server\\share\\net.exe`:            otherApp,
		`\server\share\net.exe`:                 `\server\share\` + otherApp,
		`D:\Mine\both.exe and both.exe`:         otherApp + " and both.exe",
		`D:\Fun\kelvin.ex`:                      `D:\Fun\kelvin.ex`,
	} {
		writeLog(t, dir, "logs/engine.log", line+"\n")
		if got := send(t, h, anna, "log_tail", `{"log":"engine"}`)["text"]; got != want+"\n" {
			t.Errorf("%q became %q, want %q", line, got, want)
		}
	}
}

const otherApp = "APP-OF-ANOTHER-USER"
