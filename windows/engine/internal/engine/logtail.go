package engine

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/safedir"
)

// MaxLogTail is the most of a log that LogTail returns.
const MaxLogTail = 512 << 10

// LocalUser is an account that has a profile on this computer.
type LocalUser struct {
	SID     string
	Name    string // account name
	Profile string // profile folder
}

const (
	otherSID  = "SID-OF-ANOTHER-USER"
	otherPath = "PATH-OF-ANOTHER-USER"
	otherName = "ANOTHER-USER"
	otherApp  = "APP-OF-ANOTHER-USER"
)

var (
	userSIDRe = regexp.MustCompile(`(?i)S-1-(?:5-21|12-1)(?:-[0-9]+)+`)
	// A path may have spaces, so it goes on to the next character that no path has. Backslashes
	// may be doubled, as in a quoted text.
	profilePathRe = regexp.MustCompile(`(?i)(?:[A-Z]:)?[\\/]+(?:Users|Documents and Settings)[\\/]+([^\\/:*?"<>|\r\n]+)[^:*?"<>|\r\n]*`)
)

// LogTail returns the end of one of the engine's own logs ("engine" or "setup"), as whole lines.
// The logs are for administrators only, and this is what a report of c may have of them: the SIDs,
// names, folders and apps of other users are taken out first, for an administrator too.
func (e *Engine) LogTail(which string, c Caller) (map[string]any, error) {
	files := map[string]string{
		"engine": filepath.Join("logs", "engine.log"),
		"setup":  "setup.log",
	}
	name, known := files[which]
	if !known {
		return nil, errors.New("invalid_request: log must be engine or setup")
	}
	if e.logDir == "" {
		return nil, errors.New("not_found: this engine writes no log")
	}
	text, cut, err := readTail(filepath.Join(e.logDir, name), MaxLogTail)
	if errors.Is(err, os.ErrNotExist) {
		return nil, errors.New("not_found: nothing has been written to this log yet")
	}
	if err != nil {
		return nil, fmt.Errorf("the engine could not read the log: %w", err)
	}
	users, err := e.localUsers()
	if err != nil {
		// Without the list, another user's name could stay in.
		return nil, fmt.Errorf("the engine could not tell which names belong to other users: %w", err)
	}
	return map[string]any{"text": e.hideOthers(text, users, c), "cut": cut}, nil
}

// readTail reads the last max bytes of a file without a half first line. It reads what it has
// checked: never through a link, never a file that somebody else made.
func readTail(path string, max int64) (text string, cut bool, err error) {
	f, err := safedir.Open(path)
	if err != nil {
		return "", false, err
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return "", false, err
	}
	cut = fi.Size() > max
	if cut {
		if _, err := f.Seek(fi.Size()-max, io.SeekStart); err != nil {
			return "", false, err
		}
	}
	data, err := io.ReadAll(io.LimitReader(f, max))
	if err != nil {
		return "", false, err
	}
	if cut {
		data = data[bytes.IndexByte(data, '\n')+1:]
	}
	return strings.ToValidUTF8(string(data), "?"), cut, nil
}

// hideOthers takes everything out of text that belongs to a user other than c.
func (e *Engine) hideOthers(text string, users []LocalUser, c Caller) string {
	mine := func(sid string) bool { return c.SID != "" && strings.EqualFold(sid, c.SID) }
	var names, myNames, myFolders []string
	for _, u := range users {
		folder := baseName(u.Profile)
		if mine(u.SID) {
			myNames = append(myNames, u.Name, folder)
			myFolders = append(myFolders, folder)
		} else {
			names = append(names, u.Name, folder)
		}
	}

	text = hideProfiles(text, append(myFolders, "Public", "Default", "All Users"))
	var apps, myApps []string
	e.mu.RLock()
	e.eachAppLocked(func(app, name, owner string) {
		if owner != "" && !mine(owner) {
			apps = append(apps, app, baseName(app), name)
		} else {
			myApps = append(myApps, app, baseName(app), name)
		}
	})
	e.mu.RUnlock()
	text = replaceNames(text, apps, myApps, otherApp)
	text = userSIDRe.ReplaceAllStringFunc(text, func(sid string) string {
		if mine(sid) {
			return sid
		}
		return otherSID
	})
	return replaceNames(text, names, myNames, otherName)
}

// hideProfiles takes out every path in a profile folder that is not in keep.
func hideProfiles(text string, keep []string) string {
	var out strings.Builder
	for {
		m := profilePathRe.FindStringSubmatchIndex(text)
		if m == nil {
			out.WriteString(text)
			return out.String()
		}
		start, end, from, to := m[0], m[1], m[2], m[3]
		folder := text[from:to]
		kept := ""
		for _, k := range keep {
			// Without a slash after it, the name and the rest of the sentence look the same.
			alone := to == len(text) || (text[to] != '\\' && text[to] != '/')
			if strings.EqualFold(folder, k) || (alone && len(folder) > len(k) && strings.EqualFold(folder[:len(k)], k) && folder[len(k)] == ' ') {
				kept = folder[:len(k)]
			}
		}
		if kept != "" {
			// Only the folder: the same line may go on with somebody else's path.
			out.WriteString(text[:from+len(kept)])
			text = text[from+len(kept):]
			continue
		}
		out.WriteString(text[:start])
		out.WriteString(otherPath)
		text = text[end:]
	}
}

// eachAppLocked calls f for the app of every record. Caller holds e.mu.
func (e *Engine) eachAppLocked(f func(app, name, owner string)) {
	for _, b := range e.bindings {
		f(b.App, b.AppName, b.OwnerSID)
	}
	for _, a := range e.adoptions {
		f(a.App, a.AppName, a.OwnerSID)
	}
	for _, p := range e.pins {
		f(p.App, p.AppName, p.OwnerSID)
	}
}

// replaceNames puts with in the place of every name that is a word of its own in text, in any
// case, the longest first. Names in keep stay.
func replaceNames(text string, names, keep []string, with string) string {
	kept := make(map[string]bool, len(keep))
	for _, k := range keep {
		kept[fold(k)] = true
	}
	// Not one regular expression: with many long names it would be too large to compile.
	byStart := make(map[rune][]string)
	for _, n := range names {
		n = fold(n)
		if utf8.RuneCountInString(n) < 2 || kept[n] {
			continue
		}
		kept[n] = true // once is enough
		first, _ := utf8.DecodeRuneInString(n)
		byStart[first] = append(byStart[first], n)
	}
	for _, list := range byStart {
		slices.SortFunc(list, func(a, b string) int { return len(b) - len(a) })
	}
	var out strings.Builder
	done, at := 0, 0
next:
	for at < len(text) {
		r, size := utf8.DecodeRuneInString(text[at:])
		if list := byStart[foldRune(r)]; len(list) > 0 && !partOfWord(text, at) {
			for _, n := range list {
				if l := nameLength(text[at:], n); l > 0 && !partOfWord(text, at+l) {
					out.WriteString(text[done:at])
					out.WriteString(with)
					at += l
					done = at
					continue next
				}
			}
		}
		at += size
	}
	out.WriteString(text[done:])
	return out.String()
}

// nameLength is how much of the beginning of text is the folded name, or 0. In a quoted text the
// backslashes of a path are doubled.
func nameLength(text, name string) int {
	at := 0
	for i := 0; i < len(name); {
		if name[i] == '\\' {
			want, have := 0, 0
			for ; i < len(name) && name[i] == '\\'; i++ {
				want++
			}
			for ; have < 2*want && at < len(text) && text[at] == '\\'; at++ {
				have++
			}
			if have < want {
				return 0
			}
			continue
		}
		n, nSize := utf8.DecodeRuneInString(name[i:])
		t, tSize := utf8.DecodeRuneInString(text[at:])
		if tSize == 0 || foldRune(t) != n {
			return 0
		}
		i, at = i+nSize, at+tSize
	}
	return at
}

func fold(s string) string { return strings.Map(foldRune, s) }

// foldRune is the same for all forms of a letter.
func foldRune(r rune) rune {
	if r < utf8.RuneSelf {
		if 'a' <= r && r <= 'z' {
			r -= 'a' - 'A'
		}
		return r
	}
	first := r
	for f := unicode.SimpleFold(r); f != r; f = unicode.SimpleFold(f) {
		first = min(first, f)
	}
	return first
}

// partOfWord reports whether a letter or digit is on both sides of text[i:].
func partOfWord(text string, i int) bool {
	word := func(r rune) bool { return unicode.IsLetter(r) || unicode.IsDigit(r) }
	before, _ := utf8.DecodeLastRuneInString(text[:i])
	after, _ := utf8.DecodeRuneInString(text[i:])
	return i > 0 && i < len(text) && word(before) && word(after)
}

func baseName(path string) string {
	return path[strings.LastIndexAny(path, `\/`)+1:]
}
